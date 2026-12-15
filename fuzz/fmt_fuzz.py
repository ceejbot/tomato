import random, sys, json, tomllib, collections
import fuzz_tab as F
import fuzz_seq as S
from h import run
rng = random.Random(int(sys.argv[1]))
opts = dict(comments=True, blank=True, dotted=True, detached=True)
n = 0; bad = collections.Counter(); ex = {}
def norm(x):
    return json.loads(json.dumps(x, default=str))
for it in range(int(sys.argv[2])):
    if it % 2:
        g = F.G(rng, opts); doc = g.build()
        targets = [('.'.join(cli), 'table') for cli, py, kind in g.tables] + [('.'.join(cli), 'value') for cli, py, bi in g.keys]
    else:
        doc, path, g = S.make_doc(rng, rng.choice(['array', 'inline']), dict(comments=True, blank=True, shared_rows=True))
        targets = [(path, 'value')] + [(path.split('.')[0].split('[')[0], 'any')]
    for key, kind in targets:
        rc, out, err = run(doc, 'get', '-f', 'toml', key)
        rcj, outj, _ = run(doc, 'get', '-f', 'json', key)
        if rc != 0: continue
        n += 1
        want = json.loads(outj)
        got = None
        for attempt in (out, 'v = ' + out):
            try:
                d = tomllib.loads(attempt)
            except Exception as e:
                continue
            d = norm(d['v'] if attempt is not out else d)
            if d == want:
                got = d; break
        if got is None:
            bad['toml-output-differs'] += 1
            if 'x' not in ex or len(doc) < len(ex['x'][0]): ex['x'] = (doc, key, out, outj)
        # What `get -f toml` prints for a value can be handed back to `set`. Not a
        # string: `set` takes the outer quotes off one and keeps the rest as typed.
        if kind == 'value' and not isinstance(want, str):
            n += 1
            rc, copied, err = run(doc, 'set', 'zz_copy', out.rstrip('\n'))
            rcj, backj, _ = run(copied, 'get', '-f', 'json', 'zz_copy')
            if rc != 0 or rcj != 0 or json.loads(backj) != want:
                bad['set-of-toml-output-differs'] += 1
                if 'y' not in ex or len(doc) < len(ex['y'][0]): ex['y'] = (doc, key, out, copied if rc == 0 else err)
print(n, 'cases', dict(bad))
for k, v in ex.items():
    for x in v: print(x); print('-----')
sys.exit(1 if bad else 0)
