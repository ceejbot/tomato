"""Differential fuzz of rm/set/append on table keys, tables, arrays of tables.

The document is built from blocks, so the expected surviving lines and the
owner of each comment are known without parsing the output.
"""
import random, re, sys, tomllib, collections, copy
from h import run, report

COM = re.compile(r'#(c\d+)')
FAILS = collections.Counter()
EXAMPLES = {}


def fail(cat, doc, args, out, note=''):
    FAILS[cat] += 1
    if cat not in EXAMPLES or len(doc) < len(EXAMPLES[cat][0]):
        EXAMPLES[cat] = (doc, args, out, note)


class G:
    def __init__(self, rng, opts):
        self.r = rng
        self.o = opts
        self.c = 0
        self.k = 0
        self.blocks = []   # dicts
        self.keys = []     # (cli path, py path, block index)
        self.tables = []   # (cli path, py path, kind)

    def com(self):
        self.c += 1
        return f'#c{self.c}'

    def decor(self, ind=''):
        """blank / detached / above-comment lines in front of something"""
        r, o = self.r, self.o
        if o.get('blank') and r.random() < 0.2:
            self.blocks.append(dict(kind='blank', text='\n'))
        if o.get('detached') and r.random() < 0.15:
            c = self.com()
            self.blocks.append(dict(kind='detached', text=f'{ind}{c}\n\n', cid=c[1:]))
        above = ''
        if o.get('comments') and r.random() < 0.3:
            for _ in range(r.choice([1, 1, 2])):
                above += f'{ind}{self.com()}\n'
        return above

    def beside(self):
        if self.o.get('comments') and self.r.random() < 0.3:
            return self.r.choice([' ', '  ', '\t']) + self.com()
        return ''

    def value(self, n):
        r = self.r
        forms = [f'"e{n}"'] * 5 + [f'["e{n}", 2]', f'{{ x = "e{n}" }}', f'[\n  "e{n}",\n  2,\n]', f'"""\ne{n}\nmore"""', f"'e{n}'"]
        return r.choice(forms)

    def body(self, cli, py, nkeys, ind=''):
        r = self.r
        i = 0
        while i < nkeys:
            if self.o.get('dotted') and r.random() < 0.2:
                self.k += 1
                d = f'd{self.k}'
                m = r.choice([1, 2, 3])
                self.tables.append((cli + [d], py + [d], 'dotted'))
                deep = r.random() < 0.2
                for _ in range(m):
                    self.k += 1
                    n = self.k
                    above = self.decor(ind)
                    mid = ['m'] if deep else []
                    text = f'{above}{ind}{".".join([d] + mid + [f"k{n}"])} = {self.value(n)}{self.beside()}\n'
                    self.blocks.append(dict(kind='key', text=text, path=py + [d] + mid + [f'k{n}'], id=f'k{n}'))
                    self.keys.append((cli + [d] + mid + [f'k{n}'], py + [d] + mid + [f'k{n}'], len(self.blocks) - 1))
                i += m
                continue
            self.k += 1
            n = self.k
            above = self.decor(ind)
            sp = r.choice([' = ', ' = ', '=', '  =  '])
            text = f'{above}{ind}k{n}{sp}{self.value(n)}{self.beside()}\n'
            self.blocks.append(dict(kind='key', text=text, path=py + [f'k{n}'], id=f'k{n}'))
            self.keys.append((cli + [f'k{n}'], py + [f'k{n}'], len(self.blocks) - 1))
            i += 1

    def header(self, text, py, cli, kind):
        above = self.decor()
        self.blocks.append(dict(kind='header', text=f'{above}{text}{self.beside()}\n', path=py, id=text))
        self.tables.append((cli, py, kind))

    def build(self):
        r = self.r
        if self.o.get('detached') and r.random() < 0.4:
            c = self.com()
            self.blocks.append(dict(kind='detached', text=f'{c}\n\n', cid=c[1:]))
        self.body([], [], r.choice([0, 0, 1, 2, 3]))
        nt = r.choice([0, 1, 2, 3])
        t = 0
        aot_done = False
        while t < nt:
            t += 1
            kind = r.choice(['table', 'table', 'aot', 'implicit', 'sub'])
            ind = r.choice(['', '', '  '])
            if kind == 'table':
                name = f't{t}'
                self.header(f'[{name}]', [name], [name], 'table')
                self.body([name], [name], r.choice([0, 1, 2, 3]), ind)
            elif kind == 'sub':
                name = f't{t}'
                self.header(f'[{name}]', [name], [name], 'table')
                self.body([name], [name], r.choice([0, 1, 2]), ind)
                self.header(f'[{name}.sub]', [name, 'sub'], [name, 'sub'], 'table')
                self.body([name, 'sub'], [name, 'sub'], r.choice([0, 1, 2]), ind)
            elif kind == 'implicit':
                name = f't{t}'
                self.tables.append(([name], [name], 'implicit'))
                self.header(f'[{name}.deep]', [name, 'deep'], [name, 'deep'], 'table')
                self.body([name, 'deep'], [name, 'deep'], r.choice([0, 1, 2]), ind)
                if r.random() < 0.4:
                    self.header(f'[{name}.other]', [name, 'other'], [name, 'other'], 'table')
                    self.body([name, 'other'], [name, 'other'], r.choice([0, 1, 2]), ind)
            elif kind == 'aot' and not aot_done:
                aot_done = True
                name = f't{t}'
                m = r.choice([1, 2, 3])
                self.tables.append(([name], [name], 'aot'))
                for j in range(m):
                    self.header(f'[[{name}]]', [name, j], [f'{name}[{j}]'], 'aot-entry')
                    self.body([f'{name}[{j}]'], [name, j], r.choice([0, 1, 2]), ind)
                    if r.random() < 0.25:
                        self.header(f'[{name}.sub]', [name, j, 'sub'], [f'{name}[{j}]', 'sub'], 'table')
                        self.body([f'{name}[{j}]', 'sub'], [name, j, 'sub'], r.choice([1, 2]), ind)
        if self.o.get('blank') and r.random() < 0.2:
            self.blocks.append(dict(kind='blank', text='\n'))
        if self.o.get('comments') and r.random() < 0.25:
            c = self.com()
            self.blocks.append(dict(kind='eof', text=f'{c}\n', cid=c[1:]))
        return ''.join(b['text'] for b in self.blocks)


def under(path, prefix):
    return path[:len(prefix)] == prefix


def line_id(line):
    code = line.split('#')[0]
    m = re.match(r'\s*((?:[\w]+\.)*k\d+)\s*=', code)
    if m:
        return m.group(1).split('.')[-1]
    if code.strip().startswith('['):
        return code.strip()
    return None


def analyze(text):
    """comment -> (kind, owner id)"""
    lines = text.split('\n')
    # skip lines inside multi-line values: none of those hold comments
    out = {}
    current = None
    for i, line in enumerate(lines):
        if line_id(line):
            current = line_id(line)
        m = COM.search(line)
        if not m:
            continue
        cid = m.group(1)
        code = line[:m.start()]
        if code.strip():
            out[cid] = ('beside', line_id(line) or current or code.strip())
            continue
        j = i + 1
        while j < len(lines) and lines[j].strip().startswith('#'):
            j += 1
        if j >= len(lines) or (j == len(lines) - 1 and lines[j] == ''):
            out[cid] = ('eof',)
        elif lines[j].strip() == '':
            out[cid] = ('detached',)
        else:
            out[cid] = ('above', line_id(lines[j]) or lines[j].strip())
    return out


def sig(text, drop=()):
    res = []
    for line in text.split('\n'):
        if not line.strip():
            continue
        m = COM.search(line)
        if m and m.group(1) in drop and not line[:m.start()].strip():
            continue
        res.append(line)
    return res


def pyget(data, path):
    cur = data
    for p in path:
        cur = cur[p]
    return cur


def pydel(data, path):
    parent = pyget(data, path[:-1])
    del parent[path[-1]]


def check(doc, g, args, edit):
    """edit: ('rmkey', bi) | ('rmtable', pypath) | ('setold', bi) | ('setnew', pypath_parent)
            | ('replace', pypath) | ('noop',)"""
    rc, out, err = run(doc, *args)
    tag = edit[0]
    if rc != 0:
        fail(f'{tag}:nonzero-exit', doc, args, err)
        return
    try:
        got = tomllib.loads(out)
    except Exception as ex:
        fail(f'{tag}:invalid-toml', doc, args, out, str(ex))
        return
    want = tomllib.loads(doc)
    blocks = g.blocks
    gone = set()        # block indexes expected to vanish
    dontcare = set()    # detached comments inside a removed region
    changed = {}        # block index -> new text
    newline = None
    if tag == 'rmkey':
        bi = edit[1]
        pydel(want, blocks[bi]['path'])
        gone.add(bi)
    elif tag in ('rmtable', 'replace'):
        tp = edit[1]
        idx = [i for i, b in enumerate(blocks) if b['kind'] in ('key', 'header') and under(b['path'], tp)]
        if tag == 'rmtable':
            pydel(want, tp)
        else:
            parent = pyget(want, tp[:-1]); parent[tp[-1]] = 'e998'
            newline = True
        gone.update(idx)
        if idx:
            for i in range(min(idx), max(idx) + 1):
                if blocks[i]['kind'] == 'detached':
                    dontcare.add(blocks[i]['cid'])
    elif tag == 'setold':
        bi = edit[1]
        b = blocks[bi]
        parent = pyget(want, b['path'][:-1]); parent[b['path'][-1]] = 'e998'
        newline = True
        gone.add(bi)
    elif tag == 'setnew':
        parent = pyget(want, edit[1]); parent['k999'] = 'e999'
        newline = True
    elif tag == 'appendnew':
        parent = pyget(want, edit[1]); parent['k999'] = ['e999']
        newline = True
    def prune(d):
        if isinstance(d, dict):
            return {k: prune(v) for k, v in d.items() if not (isinstance(v, (dict, list)) and not prune(v))}
        if isinstance(d, list):
            return [prune(v) for v in d]
        return d
    if got != want and prune(got) == prune(want):
        fail(f'{tag}:empty-table-vanished', doc, args, out, f'want {want}\n got {got}')
    elif got != want:
        fail(f'{tag}:data-mismatch', doc, args, out, f'want {want}\n got {got}')
        return
    # comments
    exp = {}
    for i, b in enumerate(blocks):
        cids = COM.findall(b['text'])
        if b['kind'] in ('key', 'header'):
            if i in gone and tag != 'setold':
                if tag == 'replace' and i == min(gone):
                    for l in b['text'].split('\n'):
                        if l.strip().startswith('#'):
                            exp[COM.search(l).group(1)] = ('above-replaced-table',)
                continue
            for c in cids:
                exp[c] = ('attached', b['id'])
        elif b['kind'] == 'detached':
            if b['cid'] not in dontcare:
                exp[b['cid']] = ('free',)
        elif b['kind'] == 'eof':
            exp[b['cid']] = ('free',)
    a_out = analyze(out)
    for c in dontcare:
        a_out.pop(c, None)
    lost = sorted(set(exp) - set(a_out))
    lost_kinds = sorted({exp[c][0] for c in lost})
    if lost:
        fail(f'{tag}:comment-lost:' + '+'.join(lost_kinds), doc, args, out, f'lost {lost}')
    extra = sorted(set(a_out) - set(exp))
    if extra:
        fail(f'{tag}:comment-survived-its-owner', doc, args, out, f'extra {extra}')
    for c in set(exp) & set(a_out):
        e, a = exp[c], a_out[c]
        if e[0] == 'attached':
            if a[0] not in ('beside', 'above') or a[1] != e[1]:
                fail(f'{tag}:comment-moved:attached->{a[0]}', doc, args, out, f'{c}: want {e} got {a}')
        elif e[0] == 'free':
            if a[0] not in ('detached', 'eof'):
                fail(f'{tag}:detached-comment-became-attached', doc, args, out, f'{c}: got {a}')
    # significant lines
    want_lines = []
    for i, b in enumerate(blocks):
        if i in gone:
            continue
        if b['kind'] == 'detached' and b['cid'] in dontcare:
            continue
        want_lines += [l for l in b['text'].split('\n') if l.strip()]
    got_lines = sig(out, dontcare)
    if newline:
        # one or more lines were (re)written; compare what was not touched
        want_set = collections.Counter(want_lines)
        got_rest = []
        for l in got_lines:
            if 'e999' in l or 'e998' in l:
                continue
            if tag in ('replace', 'setnew', 'appendnew') and re.fullmatch(r'\[[\w.]+\]', l.strip()) and l not in want_set:
                continue
            got_rest.append(l)
        if tag == 'setold':
            b = blocks[edit[1]]
            # lines of the rewritten block other than the value survive
            want_lines2 = []
            for i, bb in enumerate(blocks):
                if i == edit[1]:
                    want_lines2 += [l for l in bb['text'].split('\n') if l.strip().startswith('#')]
                    continue
                want_lines2 += [l for l in bb['text'].split('\n') if l.strip()]
            want_lines = want_lines2
        if tag == 'replace':
            # the comments above the replaced table stay, above a header or
            # above the first of its dotted keys
            hb = blocks[min(gone)] if gone else None
            if hb:
                keep = [l for l in hb['text'].split('\n') if l.strip().startswith('#')]
                # they move with the key, order is not checked here
                got_rest = [l for l in got_rest if l not in keep]
        if sorted(got_rest) != sorted(want_lines):
            fail(f'{tag}:other-lines-changed', doc, args, out,
                 'missing: %r\nextra: %r' % (sorted((collections.Counter(want_lines) - collections.Counter(got_rest)).elements()),
                                               sorted((collections.Counter(got_rest) - collections.Counter(want_lines)).elements())))
        elif tag in ('setold', 'setnew', 'appendnew') and got_rest != want_lines:
            fail(f'{tag}:line-order-changed', doc, args, out)
    else:
        if got_lines != want_lines:
            if sorted(got_lines) == sorted(want_lines):
                fail(f'{tag}:line-order-changed', doc, args, out)
            else:
                fail(f'{tag}:other-lines-changed', doc, args, out,
                     'missing: %r\nextra: %r' % (sorted((collections.Counter(want_lines) - collections.Counter(got_lines)).elements()),
                                                   sorted((collections.Counter(got_lines) - collections.Counter(want_lines)).elements())))
    if tag == 'noop' and out != doc:
        fail('noop:bytes-changed', doc, args, out)
    if doc.endswith('\n') and out and not out.endswith('\n'):
        fail(f'{tag}:final-newline', doc, args, out)


def main():
    seed = int(sys.argv[1]) if len(sys.argv) > 1 else 1
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 300
    flags = sys.argv[3].split(',') if len(sys.argv) > 3 else ['comments', 'blank']
    opts = {f: True for f in flags}
    rng = random.Random(seed)
    n = 0
    for _ in range(count):
        g = G(rng, opts)
        doc = g.build()
        try:
            tomllib.loads(doc)
        except Exception as ex:
            print('GENERATOR BUG', ex); print(doc); sys.exit(2)
        cases = []
        for cli, py, bi in g.keys:
            cases.append((['rm', '.'.join(cli)], ('rmkey', bi)))
            if rng.random() < 0.3:
                cases.append((['set', '.'.join(cli), 'e998'], ('setold', bi)))
        for cli, py, kind in g.tables:
            if opts.get('skipknown') and kind == 'implicit':
                continue
            cases.append((['rm', '.'.join(cli)], ('rmtable', py)))
            if kind != 'aot-entry' and rng.random() < 0.4 and not (opts.get('skipknown') and kind == 'dotted'):
                cases.append((['set', '.'.join(cli), 'e998'], ('replace', py)))
            if kind in ('table', 'aot-entry', 'dotted') and rng.random() < 0.5:
                cases.append((['set', '.'.join(cli + ['k999']), 'e999'], ('setnew', py)))
            if kind in ('table', 'aot-entry') and rng.random() < 0.2:
                cases.append((['append', '.'.join(cli + ['k999']), 'e999'], ('appendnew', py)))
        cases.append((['set', 'k999', 'e999'], ('setnew', [])))
        cases.append((['rm', 'nothing.here'], ('noop',)))
        for args, edit in cases:
            n += 1
            check(doc, g, args, edit)
    sys.exit(report(f'seed {seed}: {n} cases, flags {flags}', FAILS, EXAMPLES))


if __name__ == '__main__':
    main()
