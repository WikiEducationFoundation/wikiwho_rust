#!/usr/bin/env python3
"""Reduce a random page history on which Rust and Python differ to its essence.

Usage: reference_shrink.py --wikiwho CHECKOUT [--resume] [--seconds S] FILE.jsonl ID

FILE comes from reference_fuzz.py and ID was reported by `wikiwho-parity random`.
Prints each remaining revision with the token ids found by either side. Needs
target/release/wikiwho-parity.
"""
import argparse, json, os, subprocess, sys, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import reference_fuzz

PARITY = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "target", "release", "wikiwho-parity")


def split(text, separator):
    if not separator:
        return list(text)
    *parts, last = text.split(separator)
    return [part + separator for part in parts] + [last]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--wikiwho", required=True)
    parser.add_argument("--resume", action="store_true", help="store the page between revisions")
    parser.add_argument("--seconds", type=float, default=40)
    parser.add_argument("file")
    parser.add_argument("id")
    args = parser.parse_args()
    sys.path.insert(0, args.wikiwho)
    from WikiWho.utils import iter_rev_tokens
    from WikiWho.wikiwho import Wikiwho
    deadline = time.time() + args.seconds
    rust = subprocess.Popen([PARITY, "ids"] + ["--resume"] * args.resume,
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def python_ids(history):
        page = reference_fuzz.analyse(Wikiwho, *zip(*history))
        rejected = set(page.spam_ids)
        return page, [None if i in rejected else [w.token_id for w in iter_rev_tokens(page.revisions[i])]
                      for i in range(1, len(history) + 1)]

    def rust_ids(history):
        rust.stdin.write(json.dumps(history) + "\n")
        rust.stdin.flush()
        return json.loads(rust.stdout.readline())

    def differs(history):
        """Number of revisions up to the first difference, or zero."""
        pairs = zip(python_ids(history)[1], rust_ids(history))
        return next((i for i, (a, b) in enumerate(pairs, 1) if a != b), 0)

    with open(args.file, encoding="utf-8") as f:
        page = next((p for p in map(json.loads, f) if p["id"] == args.id), None)
    if page is None:
        sys.exit("there is no page %s" % args.id)
    history, text = [], ""
    for start, end, middle, exempt in page["revisions"]:
        text = text[:start] + middle + text[len(text) - end:]
        history.append([text, exempt])
    end = differs(history)
    if not end:
        sys.exit("no difference in %s" % args.id)
    history = history[:end]

    i = len(history) - 2
    while i >= 0:  # leave out revisions
        shorter = history[:i] + history[i + 1:]
        if end := differs(shorter):
            history = shorter[:end]
        i = min(i, len(history) - 1) - 1

    def attempts(separator):
        """Leave out parts of a text, everywhere or in one revision."""
        for i in range(len(history) - 1, -1, -1):
            parts = split(history[i][0], separator)
            size = max(1, len(parts) // 2)
            while size:
                for j in range(0, len(parts), size):
                    part = "".join(parts[j:j + size])
                    if part:
                        yield [[text.replace(part, "", 1), e] for text, e in history]
                        yield [[text if k != i else "".join(parts[:j] + parts[j + size:]), e]
                               for k, (text, e) in enumerate(history)]
                size //= 2

    shrunk = True
    while shrunk and time.time() < deadline:
        shrunk = False
        for separator in ["\n\n", "\n", ". ", " ", ""]:
            again = True
            while again and time.time() < deadline:
                again = False
                for shorter in attempts(separator):
                    if time.time() > deadline:
                        break
                    if end := differs(shorter):
                        history, shrunk, again = shorter[:end], True, True
                        break

    page, theirs = python_ids(history)
    print("%s: %d revisions left" % (args.id, len(history)))
    for (text, exempt), a, b in zip(history, theirs, rust_ids(history)):
        print(json.dumps(text, ensure_ascii=False), "(exempt)" if exempt else "")
        print("    python", a)
        if a != b:
            print("    rust  ", b)
    print("tokens", [w.value for w in page.tokens])


if __name__ == "__main__":
    main()
