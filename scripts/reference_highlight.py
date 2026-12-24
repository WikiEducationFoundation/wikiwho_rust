#!/usr/bin/env python3
"""Let the Python reference mark up pages, and MediaWiki render the result.

Usage: reference_highlight.py --wikiwho CHECKOUT --whocolor CHECKOUT --api URL
                              [--user-agent NAME] [--parser legacy|parsoid] OUT.jsonl
                              [--history FILE...] [--title TITLE...]

The API is asked for the text of each TITLE, whereas a FILE (see
reference_dump.py) provides the text of its last revision. Every page is then
rendered twice, as it is and with the spans that WhoColor adds to the wikitext.

Writes one JSON object per page: title, tokens, html, and expected, which is the
html with spans. Pages that are already in OUT.jsonl are skipped. Asks for one
thing at a time and waits as long as the site wants.
"""
import argparse
import json
import multiprocessing
import os
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from reference_dump import load


class Api:
    def __init__(self, url, user_agent, parser='legacy'):
        self.url, self.headers, self.parser = url, {'User-Agent': user_agent}, parser

    def __call__(self, **parameters):
        parameters.update(format='json', formatversion='2')
        body = urllib.parse.urlencode(parameters).encode()
        while True:
            try:
                request = urllib.request.Request(self.url, body, self.headers)
                with urllib.request.urlopen(request, timeout=120) as response:
                    answer = json.load(response)
                time.sleep(1)
                return answer
            except urllib.error.HTTPError as error:
                if error.code not in (429, 503):
                    raise
                wait = int(error.headers.get('Retry-After') or 10) + 1
                print(f'told to wait for {wait} s', file=sys.stderr, flush=True)
                time.sleep(wait)

    def texts(self, titles):
        for i in range(0, len(titles), 20):
            answer = self(action='query', prop='revisions', rvprop='content', rvslots='main',
                          titles='|'.join(titles[i:i + 20]), redirects='1')
            for page in answer['query']['pages']:
                yield page['title'], page['revisions'][0]['slots']['main']['content']

    def render(self, title, text):
        answer = self(action='parse', title=title, text=text, contentmodel='wikitext', prop='text',
                      parser=self.parser, disablelimitreport='1')
        return answer['parse']['text']


def mark_up(job):
    title, text, wikiwho, whocolor = job
    sys.path[:0] = [wikiwho, whocolor]
    from WikiWho.wikiwho import Wikiwho
    from WhoColor.parser import WikiMarkupParser
    analysis = Wikiwho(title)
    analysis.analyse_article([{'revid': 1, 'timestamp': '2001-01-01T00:00:00Z', 'user': 'A',
                               'userid': 1, 'comment': '', '*': text}])
    words = [word.value for word in _words(analysis.revisions[1])]
    tokens = [{'str': word, 'editor': '1', 'editor_name': 'A', 'class_name': '1', 'conflict_score': 0}
              for word in words]
    parser = WikiMarkupParser(text, tokens)
    parser.generate_extended_wiki_markup()
    return {'title': title, 'tokens': words, 'text': text, 'marked': parser.extended_wiki_text}


def _words(revision):
    from WikiWho.utils import iter_rev_tokens
    return iter_rev_tokens(revision)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--wikiwho', required=True)
    ap.add_argument('--whocolor', required=True)
    ap.add_argument('--api', required=True)
    ap.add_argument('--user-agent', default='wikiwho-parity-check')
    ap.add_argument('--parser', choices=['legacy', 'parsoid'], default='legacy')
    ap.add_argument('out')
    ap.add_argument('--history', nargs='*', default=[])
    ap.add_argument('--title', nargs='*', default=[])
    a = ap.parse_args()
    api = Api(a.api, a.user_agent, a.parser)
    done = set()
    if os.path.exists(a.out):
        with open(a.out, encoding='utf-8') as f:
            done = {json.loads(line)['title'] for line in f}

    def jobs():
        for path in a.history:
            with open(path, encoding='utf-8') as f:
                payload = json.load(f)
            name = os.path.basename(path).removesuffix('.json').removesuffix('_revisions')
            title = payload.get('title', name) if isinstance(payload, dict) else name
            text = next(r['*'] for r in reversed(load(path)) if '*' in r)
            yield title, text, a.wikiwho, a.whocolor
        for title, text in api.texts([title for title in a.title if title not in done]):
            yield title, text, a.wikiwho, a.whocolor

    todo = [job for job in jobs() if job[0] not in done]
    with multiprocessing.Pool() as pool, open(a.out, 'a', encoding='utf-8') as out:
        for page in pool.imap_unordered(mark_up, todo):
            page['html'] = api.render(page['title'], page.pop('text'))
            page['expected'] = api.render(page['title'], page.pop('marked'))
            out.write(json.dumps(page, ensure_ascii=False) + '\n')
            out.flush()
            print(page['title'], len(page['tokens']), len(page['html']), flush=True)


if __name__ == '__main__':
    main()
