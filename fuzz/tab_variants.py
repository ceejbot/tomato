import random, sys, collections
import fuzz_tab as F
from h import run
rng = random.Random(int(sys.argv[1]))
opts = dict(comments=True, blank=True, dotted=True, detached=True)
bad = collections.Counter(); ex = {}
n = 0
for _ in range(int(sys.argv[2])):
    g = F.G(rng, opts)
    doc = g.build()
    cases = [['rm', '.'.join(cli)] for cli, py, bi in g.keys] + [['rm', '.'.join(cli)] for cli, py, kind in g.tables]
    cases += [['set', '.'.join(cli), 'e998'] for cli, py, kind in g.tables if kind != 'aot-entry']
    cases += [['set', 'k999', 'e999']]
    for args in cases:
        rc, base, _ = run(doc.encode(), *args, binary=True)
        for name, send, back in (
            ('crlf', doc.replace('\n', '\r\n').encode(), lambda o: o.replace(b'\r\n', b'\n')),
            ('bom', b'\xef\xbb\xbf' + doc.encode(), lambda o: o[3:] if o.startswith(b'\xef\xbb\xbf') else b'NO-BOM' + o),
            ('nonl', doc.encode()[:-1] if doc.endswith('\n') else doc.encode(), lambda o: o + b'\n' if o else o),
        ):
            if name == 'crlf' and b'\r\n' not in send:
                continue  # nothing in the input says which line ending to use
            n += 1
            rc2, out, err = run(send, *args, binary=True)
            norm = back(out)
            if name == 'crlf' and (b'\n' in out.replace(b'\r\n', b'') or b'\r' in out.replace(b'\r\n', b'')):
                bad['crlf-mixed'] += 1; ex.setdefault('crlf-mixed', (send, args, out))
            cmpbase = base
            if name == 'nonl' and not base.strip(b'\n'):
                continue
            if norm != cmpbase and not (name == 'nonl' and norm.rstrip(b'\n') == base.rstrip(b'\n')):
                bad[name] += 1
                if name not in ex or len(send) < len(ex[name][0]):
                    ex[name] = (send, args, out, base)
print(n, 'cases', dict(bad))
for k, v in ex.items():
    print('==', k); [print('  ', repr(x)) for x in v]
sys.exit(1 if bad else 0)
