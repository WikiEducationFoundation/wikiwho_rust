#!/usr/bin/env python3
"""Ask two servers about the same pages, and compare the answers and the time they
take. Meant for this server and the original one:

    compare_servers.py http://127.0.0.1:8088 https://wikiwho-api.wmcloud.org en 'Jesse Owens' Paris

Usage: compare_servers.py [--user-agent NAME] [--patience SECONDS] URL URL WIKI TITLE...

Times are in seconds, for coloring the page. The first one includes asking again
until the page is ready, the second one is for doing it once more.

"same origin" says for how many tokens both name the same revision, "same" for how
many everything is the same. Do not expect 100 %: the original has analysed most
pages with an older version of the algorithm, and some of the revisions may have
been hidden since.

"colored" counts the tokens that are visible in the HTML of each server. "found" says
how many of those that the second server colors are the same words in the first one's
HTML. That should be close to 100 %.
"""
import argparse
import difflib
import html
import json
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

EVERYTHING = '?o_rev_id=true&editor=true&token_id=false&in=true&out=true'


class Server:
    def __init__(self, url, wiki, a):
        self.url, self.patience, self.headers = f'{url.rstrip("/")}/{wiki}/', a.patience, {'User-Agent': a.user_agent}

    def ask(self, path):
        """The answer, and how long it took to get it. Asks until there is one."""
        start = time.perf_counter()
        while True:
            try:
                with urllib.request.urlopen(urllib.request.Request(self.url + path, headers=self.headers),
                                            timeout=self.patience) as response:
                    answer = json.load(response)
            except urllib.error.HTTPError as error:
                body = error.read().decode(errors='replace')
                answer = f'{error.code} {body[:200]}'
                if error.code not in (408, 429, 503):
                    raise ValueError(answer) from error
            else:
                if answer.get('success'):
                    return answer, time.perf_counter() - start
                answer = answer.get('info') or answer
                if 'vandalism' in str(answer):
                    raise ValueError(answer)
            if time.perf_counter() - start > self.patience:
                raise ValueError(f'gave up waiting: {answer}')
            time.sleep(1)


MARK = re.compile(r'<span class="editor-token[^"]*" id="token-(\d+)">')


def colored(answer):
    """The words that are visible of each token."""
    words = {}
    pieces = MARK.split(answer['extended_html'])
    for number, text in zip(pieces[1::2], pieces[2::2]):
        depth = 1
        for tag in re.finditer(r'<(/?)span\b[^>]*>', text):
            depth += -1 if tag[1] else 1
            if depth == 0:
                text = text[:tag.start()]
                break
        words.setdefault(int(number), []).extend(html.unescape(re.sub(r'<[^>]*>', '', text)).split())
    return {number: found for number, found in words.items() if found}


def pairs(a, b):
    """The positions of tokens that belong together. For the same revision, these are
    all of them, unless one side splits text differently."""
    if a == b:
        return [(i, i) for i in range(len(a))]
    blocks = difflib.SequenceMatcher(None, a, b, autojunk=False).get_matching_blocks()
    return [(i + k, j + k) for i, j, n in blocks for k in range(n)]


def compare(servers, title):
    title = urllib.parse.quote(title.replace(' ', '_'), safe='')
    answers, times, rev_id = [], [], 0
    for server in servers:
        # Both should answer for the same revision.
        answer, first = server.ask(f'whocolor/v1.0.0-beta/{title}/{rev_id}/?origin=*')
        _, again = server.ask(f'whocolor/v1.0.0-beta/{title}/{rev_id}/?origin=*')
        rev_id = answer['rev_id']
        answers.append(answer)
        times += [first, again]
    contents = [server.ask(f'api/v1.0.0-beta/rev_content/{title}/{rev_id}/{EVERYTHING}')[0] for server in servers]
    ours, theirs = (list(content['revisions'][0].values())[0]['tokens'] for content in contents)
    both = pairs(*([token['str'] for token in tokens] for tokens in (ours, theirs)))
    origin = sum(ours[i]['o_rev_id'] == theirs[j]['o_rev_id'] for i, j in both)
    same = sum(ours[i] == theirs[j] for i, j in both)
    colors = [colored(answer) for answer in answers]
    both = pairs(*([token[1] for token in answer['tokens']] for answer in answers))
    found = sum(j in colors[1] and colors[0].get(i) == colors[1][j] for i, j in both)
    return times, [len(ours), len(theirs), origin, same], [*map(len, colors), found]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--user-agent', default='wikiwho-compare')
    ap.add_argument('--patience', type=float, default=300)
    ap.add_argument('urls', nargs=2, metavar='URL')
    ap.add_argument('wiki')
    ap.add_argument('titles', nargs='+')
    a = ap.parse_args()
    servers = [Server(url, a.wiki, a) for url in a.urls]
    print(f'{"":30}{"first":>17}{"again":>15}{"tokens":>16}{"same origin":>13}{"same":>9}{"colored":>16}'
          f'{"found":>9}')
    total = [0] * 5
    for title in a.titles:
        try:
            (a1, a2, b1, b2), (ours, theirs, origin, same), (here, there, found) = compare(servers, title)
        except (ValueError, OSError) as error:
            print(f'{title[:29]:30}{error}', flush=True)
            continue
        most = max(ours, theirs, 1)
        total = [x + y for x, y in zip(total, (most, origin, same, there, found))]
        print(f'{title[:29]:30}{a1:8.2f} {b1:8.2f}{a2:7.2f} {b2:7.2f}{ours:8} {theirs:7}{origin / most:13.2%}'
              f'{same / most:9.2%}{here:8} {there:7}{found / max(there, 1):9.2%}', flush=True)
    if total[0]:
        most, origin, same, there, found = total
        print(f'{"total":61}{most:16}{origin / most:13.2%}{same / most:9.2%}{there:16}{found / max(there, 1):9.2%}')
    else:
        sys.exit(1)


if __name__ == '__main__':
    main()
