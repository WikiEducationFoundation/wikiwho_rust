#!/usr/bin/env python3
"""Get the whole history of a page from a wiki, for reference_dump.py and
`wikiwho-parity real`.

Usage: capture_history.py [--api URL] [--user-agent NAME] [--until REV_ID] TITLE OUT.jsonl

URL is https://en.wikipedia.org/w/api.php unless given. Wikimedia wants to know
whom to contact in case of problems, so please put that into NAME.

Writes one revision per line as MediaWiki returns it, oldest first. Hidden ones are
included, without their text. Asks for one thing at a time and waits as long as the
site wants. A page with 10,000 revisions takes some minutes.
"""
import argparse
import json
import os
import sys

from reference_highlight import Api


def revisions(api, title, until):
    query = dict(action='query', prop='revisions', titles=title, redirects='1', rvdir='newer', rvlimit='max',
                 rvprop='ids|timestamp|user|userid|comment|flags|size|sha1|content', rvslots='main')
    if until:
        query['rvendid'] = until
    proceed = {}
    while proceed is not None:
        answer = api(**query, **proceed)
        if 'error' in answer:
            sys.exit(answer['error']['info'])
        page, = answer['query']['pages']
        if 'revisions' not in page and not proceed:
            sys.exit(f'there is no page {title}')
        for revision in page.get('revisions', []):
            yield revision
            if revision['revid'] == until:
                return
        proceed = answer.get('continue')


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--api', default='https://en.wikipedia.org/w/api.php')
    ap.add_argument('--user-agent', default='wikiwho-parity')
    ap.add_argument('--until', type=int, help='the last revision to get')
    ap.add_argument('title')
    ap.add_argument('out')
    a = ap.parse_args()
    count = 0
    partial = a.out + '.part'
    with open(partial, 'w', encoding='utf-8') as out:
        for revision in revisions(Api(a.api, a.user_agent), a.title, a.until):
            out.write(json.dumps(revision, ensure_ascii=False) + '\n')
            count += 1
            if count % 1000 == 0:
                print(f'{count} revisions', file=sys.stderr, flush=True)
    os.replace(partial, a.out)
    print(f'{a.title}: {count} revisions, {os.path.getsize(a.out) / 1e6:.1f} MB')


if __name__ == '__main__':
    main()
