"""Data-level differential: set/append/rm at random paths in structurally varied documents."""
import random, sys, tomllib, copy, collections, datetime, json
from h import run, report

SNIPS = [
    'r1 = 1\nr2 = "two"\n',
    'ia = { x = 1, y = { z = 2 } }\n',
    'arr = [1, 2, 3]\nnest = [[1, 2], [3]]\naoi = [{ a = 1 }, { a = 2, b = [5] }]\n',
    'dot.a = 1\ndot.b.c = 2\n',
    '[t]\nk = 1\nsub.x = 1\n',
    '[t2]\n[t2.child]\nk = [1]\n',
    '[imp.deep]\nk = 1\n',
    '[imp2.a.b]\nk = 1\n[imp2.c]\nj = 2\n',
    '[[aot]]\nn = 1\n[[aot]]\nn = 2\ninner = { q = 1 }\n[aot.sub]\ns = 1\n',
    '[[deep.aot]]\nn = 1\n[[deep.aot.more]]\nm = 1\n',
    '[e]\n',
    '[last]\nv = [\n  1,\n  2,\n]\n',
]


# What to type on the command line, and what TOML should then hold. A value is
# typed by TOML's own grammar; in quotes, or when it is not TOML, it is a string.
VALUES = [
    ('nv', 'nv'),
    ('7', 7),
    ('true', True),
    ('2024-01-01', datetime.date(2024, 1, 1)),
    ('10:30:00', datetime.time(10, 30)),
    ('[]', []),
    ('{}', {}),
    ('[1, [2, "x"]]', [1, [2, 'x']]),
    ('{ p = 1, q = { r = [true] } }', {'p': 1, 'q': {'r': [True]}}),
    ('"[]"', '[]'),
    ("'2024-01-01'", '2024-01-01'),
    ('1.2.3', '1.2.3'),
    ('[skip ci]', '[skip ci]'),
]


def paths(data, cur=()):
    """every container and leaf path"""
    yield cur, data
    if isinstance(data, dict):
        for k, v in data.items():
            yield from paths(v, cur + (k,))
    elif isinstance(data, list):
        for i, v in enumerate(data):
            yield from paths(v, cur + (i,))


def cli(path):
    s = ''
    for p in path:
        if isinstance(p, int):
            s += f'[{p}]'
        else:
            s += ('.' if s else '') + p
    return s


def prune(d):
    if isinstance(d, dict):
        return {k: prune(v) for k, v in d.items() if not (isinstance(v, (dict, list)) and not prune(v))}
    if isinstance(d, list):
        return [prune(v) for v in d]
    return d


FAILS = collections.Counter()
EX = {}


def fail(cat, doc, args, out, note=''):
    FAILS[cat] += 1
    if cat not in EX or len(doc) < len(EX[cat][0]):
        EX[cat] = (doc, args, out, note)


def main():
    seed = int(sys.argv[1]) if len(sys.argv) > 1 else 1
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 300
    rng = random.Random(seed)
    n = 0
    for _ in range(count):
        root = [s for s in SNIPS[:4] if rng.random() < 0.5]
        tabs = [s for s in SNIPS[4:] if rng.random() < 0.5]
        doc = ''.join(root) + ''.join(tabs)
        data = tomllib.loads(doc)
        allp = list(paths(data))
        for _ in range(12):
            path, node = rng.choice(allp)
            op = rng.choice(['set-new', 'set-new-deep', 'set-existing', 'rm', 'append', 'append-new'])
            want = copy.deepcopy(data)
            tgt = want
            for p in path:
                tgt = tgt[p]
            parent = want
            for p in path[:-1]:
                parent = parent[p]
            expect_err = False
            if op == 'set-new':
                if not isinstance(node, dict):
                    continue
                typed, value = rng.choice(VALUES)
                args = ['set', cli(path + ('nk',)), typed]
                tgt['nk'] = copy.deepcopy(value)
            elif op == 'set-new-deep':
                if not isinstance(node, dict):
                    continue
                args = ['set', cli(path + ('n1', 'n2')), '7']
                tgt['n1'] = {'n2': 7}
            elif op == 'set-existing':
                if not path:
                    continue
                typed, value = rng.choice(VALUES)
                args = ['set', cli(path), typed]
                # an entry of an array of tables cannot become a value
                parent[path[-1]] = copy.deepcopy(value)
            elif op == 'rm':
                if not path:
                    continue
                args = ['rm', cli(path)]
                del parent[path[-1]]
            elif op == 'append':
                if not isinstance(node, list):
                    continue
                typed, value = rng.choice(VALUES)
                args = ['append', cli(path), typed]
                tgt.append(copy.deepcopy(value))
            else:
                if not isinstance(node, dict):
                    continue
                typed, value = rng.choice(VALUES)
                args = ['append', cli(path + ('na',)), typed]
                tgt['na'] = [copy.deepcopy(value)]
            n += 1
            rc, out, err = run(doc, *args)
            if rc != 0:
                first = err.strip().split('\n')[0] + ' / ' + (err.strip().split('\n')[2] if len(err.strip().split('\n')) > 2 else '')
                known = 'table_array_entry' in err or 'cannot_append' in err or 'append' in err and 'array of tables' in err
                fail(('refused(expected-kind):' if known else 'refused:') + op + ' ' + first[:110], doc, args, err)
                continue
            try:
                got = tomllib.loads(out)
            except Exception as ex:
                fail(f'{op}:invalid-toml', doc, args, out, str(ex))
                continue
            if got != want:
                if prune(got) == prune(want):
                    fail(f'{op}:empty-container-vanished', doc, args, out, f'want {want}\n got {got}')
                else:
                    fail(f'{op}:data-mismatch', doc, args, out, f'want {json.dumps(want, default=str)}\n got {json.dumps(got, default=str)}')
            # second opinion from tomato itself
            rc2, j, _ = run(out, 'get', '-f', 'json', cli(path[:1]) if path else 'nope')
    sys.exit(report(f'seed {seed}: {n} cases', FAILS, EX))


if __name__ == '__main__':
    main()
