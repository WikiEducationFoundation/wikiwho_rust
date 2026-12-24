#!/usr/bin/env python3
"""Make up page histories and let the Python WikiWho reference analyse them.

Usage: reference_fuzz.py --wikiwho CHECKOUT [--real HISTORY_DIR] [--seed N]
                         (--seconds S | --pages N) OUT.jsonl

`wikiwho-parity random OUT.jsonl` then checks that the Rust analyzer agrees. The
edits are much wilder than real ones (moves, copies, reverts, vandalism, changes
of spacing, broken markup), so this finds in a minute what articles would hardly
ever show. With --real, parts of real wikitext are mixed in.

Each line of the output is a page:

    {"id": ..., "revisions": [[start, end, middle, exempt], ...],
     "expected": [digest or null, ...], "tokens": digest}

`start` and `end` are the numbers of characters the text shares with the previous
revision at either end, and `exempt` says that the edit is minor and has a
comment. There is a digest of the token ids of each revision (null: rejected as
vandalism) and one of everything known about all tokens.
"""
import argparse, glob, hashlib, json, os, random, struct, sys, time

WORDS = ("the of and a in to is was by for on it film town 1999 2024 – ’ e.g. river lake school old "
         "new St. Foo ΑΣ É İ 東京 हिन्दी 한국 “quoted” mid-day").split()
MARKUP = ["[[", "]]", "{{", "}}", "[", "]", "{", "}", "|", "=", "==", "''", "'''", "<ref>", "</ref>",
          "<ref name=x/>", "<!--", "-->", "\n", "\n\n", "\n\n\n", "{|", "|}", "|}}", "|-", "* ", "# ",
          ": ", "; ", ". ", "? ", "! ", "\t", "<br />", "http://x.org/a ", "http", "://", "@", "@@@@",
          "ææææ", "\r\n", "\r", "<table>", "</TABLE>", "<tr>", "</tr>", "<Tr", "&nbsp;", "\u00a0",
          "\u200b", "\u3000", "\u2028", "\x1c", "\x85", "—", "€", "×", "\ufeff", "\U0001f389"]


class Author:
    """Writes and edits wikitext at random."""

    def __init__(self, rnd, real):
        self.rnd, self.real = rnd, real

    def words(self, n):
        rnd = self.rnd
        return "".join(rnd.choice(WORDS) + rnd.choice([" "] * 5 + [". ", ", ", "; "]) for _ in range(n))

    def junk(self, n):
        rnd = self.rnd
        markup = rnd.sample(MARKUP, rnd.randint(1, 8)) if rnd.random() < .7 else MARKUP
        return "".join(rnd.choice([rnd.choice(WORDS) + " ", rnd.choice(markup)]) for _ in range(n))

    def template(self):
        rnd = self.rnd
        before, equals = rnd.choice(["", " "]), rnd.choice(["=", " = ", " =", "= "])
        after = rnd.choice(["", "\n", " "])
        fields = ""
        for _ in range(rnd.randint(1, 5)):
            value = rnd.choice(["http://www.example.org/%d" % rnd.randint(1, 30),
                                self.words(rnd.randint(1, 4)).strip(), str(rnd.randint(1990, 2025))])
            name = rnd.choice(["url", "title", "date", "name", "last", "first"])
            fields += "|" + before + name + equals + value + after
        name = rnd.choice(["cite web", "Infobox town", "Convert", "cite_web"])
        return "{{" + name + after + fields + "}}"

    def link(self):
        rnd = self.rnd
        target = self.words(rnd.randint(1, 3)).strip(" .,;")
        return rnd.choice(["[[%s]]" % target,
                           "[[%s|%s]]" % (target, self.words(rnd.randint(1, 2)).strip()),
                           "[[%s (film)|%s]]" % (target, target)])

    def excerpt(self, length):
        if not self.real:
            return self.words(length // 6)
        text = self.rnd.choice(self.real)
        start = self.rnd.randrange(max(1, len(text) - length // 2))
        return text[start:start + length]

    def piece(self):
        rnd, kind = self.rnd, self.rnd.random()
        if kind < .35:
            return self.words(rnd.randint(1, 30))
        if kind < .50:
            return self.template()
        if kind < .65:
            return self.link()
        if kind < .75:
            return "<ref>" + self.template() + "</ref>"
        if kind < .85:
            return self.junk(rnd.randint(1, 12))
        if kind < .92:
            return "\n\n" + self.words(rnd.randint(5, 40)) + "\n\n"
        return self.excerpt(rnd.randint(5, 400))

    def page(self):
        rnd, kind = self.rnd, self.rnd.random()
        if kind < .45:
            return self.excerpt(rnd.choice([300, 1500, 1500, 4000]))
        if kind < .75:
            return "".join(self.piece() + rnd.choice(["", " ", "\n", "\n\n"]) for _ in range(rnd.randint(2, 25)))
        if kind < .82:
            return self.junk(rnd.randint(1, 150))
        return "\n\n".join(self.words(rnd.randint(1, 30)) for _ in range(rnd.randint(1, 25)))

    def span(self, text):
        """A random range, often aligned to paragraphs, lines, sentences or words."""
        rnd = self.rnd
        if not text:
            return 0, 0
        start = rnd.randrange(len(text))
        end = min(len(text), start + int(rnd.expovariate(1 / rnd.choice([10, 60, 300]))))
        separator = rnd.choices(["\n\n", "\n", ". ", " ", None], [25, 15, 15, 35, 10])[0]
        if separator:
            start = text.rfind(separator, 0, start)
            start = 0 if start < 0 else start + len(separator)
            end = text.find(separator, max(start, end))
            end = len(text) if end < 0 else end + (len(separator) if rnd.random() < .5 else 0)
        return start, max(start, end)

    def edit(self, text, old):
        """Change `text`, given all `old` versions."""
        rnd, kind = self.rnd, self.rnd.random()
        i, j = self.span(text)
        before, inside, after = text[:i], text[i:j], text[j:]
        if kind < .16:
            return before + self.piece() + inside + after
        if kind < .28:
            return before + after
        if kind < .38:
            return before + self.piece() + after
        if kind < .47:  # move
            rest = before + after
            to = self.span(rest)[0]
            return rest[:to] + inside + rest[to:]
        if kind < .53:  # copy
            to = self.span(text)[0]
            return text[:to] + inside + text[to:]
        if kind < .60:  # revert
            return rnd.choice(old)
        if kind < .66:  # bring back a part of an old revision
            source = rnd.choice(old)
            start, end = self.span(source)
            return before + source[start:end] + rnd.choice([inside, ""]) + after
        if kind < .71:  # change single words
            words = inside.split(" ")
            for _ in range(rnd.randint(1, 4)):
                words[rnd.randrange(len(words))] = rnd.choice(WORDS)
            return before + " ".join(words) + after
        if kind < .76:
            return before + inside.replace(" = ", "=").replace("| ", "|") + after
        if kind < .80:
            return before + inside.replace("=", " = ").replace("|", " | ") + after
        if kind < .84:
            return before + inside.replace("\n", rnd.choice(["\n\n", " ", ""])) + after
        if kind < .87:
            return before + inside.swapcase() + after
        if kind < .89:  # repetitive vandalism
            return before + (rnd.choice(WORDS) + " ") * rnd.randint(1, 60) + inside + after
        if kind < .905:  # blanking
            return self.words(rnd.randint(0, 30))
        if kind < .92:
            return text[:len(text) // rnd.randint(2, 6)]
        if kind < .93:
            return text.replace("\n", "\r\n") if rnd.random() < .5 else text.replace("\r", "")
        if kind < .95:
            return text + rnd.choice(["\n", "\n\n", " ", "\n\n\n"]) if rnd.random() < .5 else text.strip()
        paragraphs = text.split("\n\n")
        i, j = rnd.randrange(len(paragraphs)), rnd.randrange(len(paragraphs))
        paragraphs[i], paragraphs[j] = paragraphs[j], paragraphs[i]
        return "\n\n".join(paragraphs)

    def history(self):
        rnd = self.rnd
        text = self.page()
        texts, exempt = [text], [False]
        for _ in range(rnd.choice([3, 8, 25, 60])):
            for _ in range(rnd.choice([1, 1, 1, 2, 3, 6])):
                text = self.edit(text, texts)
            text = text[:9000]
            texts.append(text)
            exempt.append(rnd.random() < .15)
        return texts, exempt


def analyse(Wikiwho, texts, exempt):
    page = Wikiwho("random")
    page.analyse_article([
        dict({"revid": i + 1, "parentid": i, "timestamp": "2020-01-01T00:00:00Z", "user": "u", "userid": 1,
              "comment": "c", "*": text}, **({"minor": ""} if e else {}))
        for i, (text, e) in enumerate(zip(texts, exempt))])
    return page


def digests(page, iter_rev_tokens, count):
    rejected, revisions = set(page.spam_ids), []
    for i in range(1, count + 1):
        if i in rejected:
            revisions.append(None)
        else:
            ids = [w.token_id for w in iter_rev_tokens(page.revisions[i])]
            revisions.append(hashlib.md5(struct.pack("<%dI" % len(ids), *ids)).hexdigest())
    tokens = hashlib.md5()
    for w in page.tokens:
        description = [w.token_id, w.origin_rev_id, list(w.inbound), list(w.outbound), w.value]
        tokens.update(json.dumps(description, ensure_ascii=False, separators=(",", ":")).encode() + b"\n")
    return revisions, tokens.hexdigest()


def compact(texts, exempt):
    revisions, previous = [], ""
    for text, e in zip(texts, exempt):
        start = len(os.path.commonprefix([previous, text]))
        end = len(os.path.commonprefix([previous[start:][::-1], text[start:][::-1]]))
        revisions.append([start, end, text[start:len(text) - end], int(e)])
        previous = text
    return revisions


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--wikiwho", required=True, help="checkout of github.com/wikimedia/WikiWho")
    parser.add_argument("--real", help="directory of real histories, such as tests/fixtures in there")
    parser.add_argument("--seed", type=int, default=0)
    parser.add_argument("--seconds", type=float, default=float("inf"))
    parser.add_argument("--pages", type=int, default=sys.maxsize)
    parser.add_argument("out")
    args = parser.parse_args()
    if args.seconds == float("inf") and args.pages == sys.maxsize:
        parser.error("give --seconds or --pages")
    sys.path.insert(0, args.wikiwho)
    from WikiWho.utils import iter_rev_tokens
    from WikiWho.wikiwho import Wikiwho

    real = []
    for path in sorted(glob.glob(os.path.join(args.real, "*_revisions.json"))) if args.real else []:
        with open(path, encoding="utf-8") as f:
            page = json.load(f)
        revisions = page["revisions"] if isinstance(page, dict) else page
        real += [r.get("*", "") for r in (revisions[len(revisions) // 2], revisions[-1])]
    author = Author(random.Random(args.seed), real)
    deadline, pages, count = time.time() + args.seconds, 0, 0
    with open(args.out, "w", encoding="utf-8", newline="\n") as f:
        while time.time() < deadline and pages < args.pages:
            texts, exempt = author.history()
            revisions, tokens = digests(analyse(Wikiwho, texts, exempt), iter_rev_tokens, len(texts))
            f.write(json.dumps({"id": "%d/%d" % (args.seed, pages), "revisions": compact(texts, exempt),
                                "expected": revisions, "tokens": tokens}, ensure_ascii=False) + "\n")
            pages, count = pages + 1, count + len(texts)
    print("seed %d: %d pages, %d revisions" % (args.seed, pages, count))


if __name__ == "__main__":
    main()
