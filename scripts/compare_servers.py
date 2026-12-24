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
been hidden since. "colored" counts the tokens that are visible in the HTML.
"""
import argparse
import difflib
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


def colored(answer):
    return {int(n) for n in re.findall(r'id="token-(\d+)"', answer['extended_html'])}


def pairs(ours, theirs):
    """Tokens of the same revision are the same, unless one side splits text differently."""
    a, b = ([token['str'] for token in tokens] for tokens in (ours, theirs))
    if a == b:
        return list(zip(ours, theirs))
    blocks = difflib.SequenceMatcher(None, a, b, autojunk=False).get_matching_blocks()
    return [(ours[i + k], theirs[j + k]) for i, j, n in blocks for k in range(n)]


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
    both = pairs(ours, theirs)
    origin = sum(a['o_rev_id'] == b['o_rev_id'] for a, b in both)
    same = sum(a == b for a, b in both)
    return times, len(ours), len(theirs), origin, same, [len(colored(answer)) for answer in answers]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--user-agent', default='wikiwho-compare')
    ap.add_argument('--patience', type=float, default=300)
    ap.add_argument('urls', nargs=2, metavar='URL')
    ap.add_argument('wiki')
    ap.add_argument('titles', nargs='+')
    a = ap.parse_args()
    servers = [Server(url, a.wiki, a) for url in a.urls]
    print(f'{"":30}{"first":>17}{"again":>15}{"tokens":>16}{"same origin":>13}{"same":>9}{"colored":>16}')
    total = [0, 0, 0]
    for title in a.titles:
        try:
            (a1, a2, b1, b2), ours, theirs, origin, same, spans = compare(servers, title)
        except (ValueError, OSError) as error:
            print(f'{title[:29]:30}{error}', flush=True)
            continue
        most = max(ours, theirs, 1)
        total = [total[0] + most, total[1] + origin, total[2] + same]
        print(f'{title[:29]:30}{a1:8.2f} {b1:8.2f}{a2:7.2f} {b2:7.2f}{ours:8} {theirs:7}{origin / most:13.2%}'
              f'{same / most:9.2%}{spans[0]:8} {spans[1]:7}', flush=True)
    if total[0]:
        print(f'{"total":61}{total[0]:16}{total[1] / total[0]:13.2%}{total[2] / total[0]:9.2%}')
    else:
        sys.exit(1)


if __name__ == '__main__':
    main()
