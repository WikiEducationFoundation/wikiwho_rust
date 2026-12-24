#!/usr/bin/env python3
"""Compare the server's answers with those of the original service.

Usage: reference_answers.py --wikiwho PATH_TO_WIKIWHO_CHECKOUT
                            --service PATH_TO_WIKIWHO_API_CHECKOUT
                            [--revisions N] URL HISTORY.json...

URL is that of a running wikiwho-server which gets its pages from

    wikiwho-parity wiki ADDRESS 0 HISTORY.json...

The other side is computed here with the original's code: the algorithm, the
functions that make the answers from its result, and what WhoColorHandler does
with them. The HTML is not compared, see reference_highlight.py for that.

The imitation has each page a second time, in the User namespace. For those, the
original is told not to look for mass deletions, because we do not do that either
for pages that are not articles.

Needs python-dateutil.
"""
import argparse, hashlib, json, math, sys, urllib.error, urllib.parse, urllib.request
from collections import Counter

from reference_dump import load

PARAMETERS = ['o_rev_id', 'editor', 'token_id', 'in', 'out']
# What the original does not have.
ADDITIONAL = ['namespace', 'ephemeral', 'window_start_rev_id', 'window_revisions']


def get(url):
    try:
        with urllib.request.urlopen(url, timeout=60) as answer:
            return answer.status, json.load(answer)
    except urllib.error.HTTPError as error:
        return error.code, json.load(error)


def whocolor(wikiwho, names, rev_id, title):
    """What the service adds to the output of get_whocolor_data."""
    data = wikiwho.get_whocolor_data(rev_id)
    class_name = lambda editor: hashlib.md5(editor.encode()).hexdigest() if editor.startswith('0|') else editor
    counts = Counter(token['editor'] for token in data['tokens'])
    order = sorted(counts, key=counts.get, reverse=True)
    total = len(data['tokens'])
    return {
        'present_editors': [[names.get(e, e), class_name(e), counts[e] * 100.0 / total] for e in order],
        'tokens': [[t['conflict_score'], t['str'], t['o_rev_id'], t['in'], t['out'], class_name(t['editor']),
                    t['age']] for t in data['tokens']],
        'revisions': {str(i): [time, parent, class_name(editor), names.get(editor, editor)]
                      for i, (time, parent, editor) in data['revisions'].items()},
        'biggest_conflict_score': data['biggest_conflict_score'],
        'success': True,
        'rev_id': rev_id,
        'page_title': title,
    }


def difference(ours, theirs, path=''):
    """Where they differ, if anywhere. Ages may differ a little."""
    if isinstance(theirs, float) and isinstance(ours, (int, float)):
        return None if abs(ours - theirs) < (120 if theirs > 1000 else 1e-9) else (path, ours, theirs)
    if type(ours) is not type(theirs):
        return path, ours, theirs
    if isinstance(theirs, dict):
        if list(ours) != list(theirs):
            return path + ' keys', list(ours)[:20], list(theirs)[:20]
        return next(filter(None, (difference(ours[k], theirs[k], f'{path}.{k}') for k in theirs)), None)
    if isinstance(theirs, list):
        if len(ours) != len(theirs):
            return path + ' length', len(ours), len(theirs)
        return next(filter(None, (difference(a, b, f'{path}[{i}]') for i, (a, b) in enumerate(zip(ours, theirs)))), None)
    return None if ours == theirs else (path, ours, theirs)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--wikiwho', required=True)
    ap.add_argument('--service', required=True)
    ap.add_argument('--revisions', type=int, default=8, help='of each page')
    ap.add_argument('url')
    ap.add_argument('files', nargs='+')
    a = ap.parse_args()
    sys.path[:0] = [a.wikiwho, a.service + '/wikiwho']
    from WikiWho import wikiwho as algorithm
    from wikiwho_simple import Wikiwho

    pages = []
    for page_id, path in enumerate(a.files, 1):
        history = load(path)
        title = path.rsplit('/')[-1].split('.')[0].removesuffix('_revisions')
        pages.append((title, page_id, True, history))
        history = [dict(revision, revid=revision['revid'] + 10**10) for revision in history]
        pages.append((f'User:Example/{title}', page_id + 10**6, False, history))

    checked = different = 0
    longest = algorithm.PREVIOUS_LENGTH
    for title, page_id, is_article, history in pages:
        algorithm.PREVIOUS_LENGTH = longest if is_article else math.inf
        window = '' if is_article else 'window=2000'
        wikiwho = Wikiwho(title)
        wikiwho.page_id = page_id
        wikiwho.analyse_article(history)
        names = {str(r['userid']): r['user'] for r in history if r.get('userid')}

        def check(what, query, theirs):
            nonlocal checked, different
            ours = get(f'{a.url}/en/{query}{window}')
            if isinstance(ours[1], dict):
                for key in ['extended_html'] if is_article else ['extended_html', *ADDITIONAL]:
                    ours[1].pop(key, None)
            checked += 1
            if found := difference(list(ours), json.loads(json.dumps(list(theirs)))):
                different += 1
                print(f'{title} {what}: {str(found)[:300]}')

        accepted = wikiwho.ordered_revisions
        step = max(1, len(accepted) // a.revisions)
        quoted = urllib.parse.quote(title, safe='')
        for i, rev_id in enumerate(accepted[::-step]):
            wanted = [PARAMETERS, [], ['o_rev_id', 'editor'], ['token_id', 'in']][i % 4]
            query = '&'.join(f'{p}={"true" if p in wanted else "false"}' for p in PARAMETERS)
            theirs = wikiwho.get_revision_content([rev_id], wanted)
            check(rev_id, f'api/v1.0.0-beta/rev_content/rev_id/{rev_id}/?{query}&', (200, theirs))
            check(rev_id, f'whocolor/v1.0.0-beta/{quoted}/{rev_id}/?', (200, whocolor(wikiwho, names, rev_id, title)))
        for rev_id in list(wikiwho.spam_ids)[:a.revisions]:
            theirs = wikiwho.get_revision_content([rev_id], [])
            check(rev_id, f'api/v1.0.0-beta/rev_content/rev_id/{rev_id}/?', (400, theirs))
            theirs = {'info': f'Requested revision ({rev_id}) is detected as vandalism by WikiWho.',
                      'success': False, 'rev_id': rev_id, 'page_title': title}
            check(rev_id, f'whocolor/v1.0.0-beta/{quoted}/{rev_id}/?', (200, theirs))
    print(f'{checked} answers compared, {different} differ')
    sys.exit(different > 0)


if __name__ == '__main__':
    main()
