#!/usr/bin/env python3
"""Run the Python WikiWho reference over a revision history and dump the result.

Usage: reference_dump.py --wikiwho PATH_TO_WIKIWHO_CHECKOUT [--pure] OUTDIR FILE...

FILE is a JSON list of revisions as returned by the MediaWiki Action API
(formatversion 1 or 2), or a JSONL file with one revision per line.

For each FILE it writes OUTDIR/<stem>.oracle.tsv:

    T <title>
    E <elapsed_ms_of_analysis>
    S <spam_rev_id>
    R <rev_id> <n_tokens> <md5 of the little-endian u32 token ids>
    W <token_id> <origin_rev_id> <last_rev_id> <in,in,..> <out,out,..> <value>
"""
import argparse, array, hashlib, json, os, sys, time


def normalise(rev):
    """Accept formatversion=2 responses as well: the reference reads v1 shapes."""
    if 'slots' in rev:
        main = rev['slots'].get('main', {})
        rev = dict(rev)
        rev.pop('slots')
        if 'content' in main:
            rev['*'] = main['content']
        elif '*' in main:
            rev['*'] = main['*']
        if main.get('texthidden'):
            rev['texthidden'] = ''
        if main.get('textmissing'):
            rev['textmissing'] = ''
    if 'content' in rev and '*' not in rev:
        rev = dict(rev)
        rev['*'] = rev.pop('content')
    for flag in ('minor', 'texthidden', 'textmissing', 'userhidden', 'commenthidden', 'sha1hidden'):
        if rev.get(flag) is False:
            rev = dict(rev)
            rev.pop(flag)
    return rev


def load(path):
    with open(path, encoding='utf-8') as f:
        if path.endswith('.jsonl'):
            return [normalise(json.loads(line)) for line in f if line.strip()]
        payload = json.load(f)
    revs = payload['revisions'] if isinstance(payload, dict) else payload
    return [normalise(r) for r in revs]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--wikiwho', required=True)
    ap.add_argument('--pure', action='store_true', help='disable the native C helper')
    ap.add_argument('outdir')
    ap.add_argument('files', nargs='+')
    a = ap.parse_args()
    sys.path.insert(0, a.wikiwho)
    if a.pure:
        sys.modules['WikiWho._structural_native'] = None
    from WikiWho import wikiwho as mod
    from WikiWho.utils import iter_rev_tokens
    if a.pure:
        assert mod._structural_native is None
    os.makedirs(a.outdir, exist_ok=True)
    for path in a.files:
        revs = load(path)
        stem = os.path.basename(path)
        for suffix in ('.jsonl', '.json', '_revisions'):
            if stem.endswith(suffix):
                stem = stem[:-len(suffix)]
        ww = mod.Wikiwho(stem)
        t0 = time.perf_counter()
        ww.analyse_article(revs)
        ms = (time.perf_counter() - t0) * 1000
        out = os.path.join(a.outdir, stem + '.oracle.tsv')
        with open(out, 'w', encoding='utf-8', newline='\n') as f:
            f.write('T\t%s\nE\t%.1f\n' % (stem, ms))
            for r in ww.spam_ids:
                f.write('S\t%d\n' % r)
            for r in ww.ordered_revisions:
                ids = array.array('I', [w.token_id for w in iter_rev_tokens(ww.revisions[r])])
                f.write('R\t%d\t%d\t%s\n' % (r, len(ids), hashlib.md5(ids.tobytes()).hexdigest()))
            for w in ww.tokens:
                f.write('W\t%d\t%d\t%d\t%s\t%s\t%s\n' % (
                    w.token_id, w.origin_rev_id, w.last_rev_id,
                    ','.join(map(str, w.inbound)), ','.join(map(str, w.outbound)),
                    json.dumps(w.value, ensure_ascii=False)))
        print('%-48s revs=%5d spam=%4d tokens=%7d %9.1f ms  %.3f ms/rev' % (
            stem, len(revs), len(ww.spam_ids), len(ww.tokens), ms, ms / max(1, len(revs))), flush=True)


if __name__ == '__main__':
    main()
