"""Differential fuzz of rm/append/set on arrays and inline tables.

Every element carries a unique token eN and every comment a unique token cN.
A comment's owner is worked out from the page the same way for input and
output, and the two are compared after applying the expected edit.
"""
import random, re, sys, tomllib, collections
from h import run, report

TOK = re.compile(r'e\d+')
COM = re.compile(r'#(c\d+)')


def analyze(text):
    """comment id -> owner description, computed from layout."""
    text = text.replace('\r\n', '\n')
    lines = text.split('\n')
    # depth at start of each line (strings never hold brackets or #)
    depth_at = []
    d = 0
    for line in lines:
        depth_at.append(d)
        code = line.split('#')[0]
        d += code.count('[') + code.count('{') - code.count(']') - code.count('}')
    out = {}
    for i, line in enumerate(lines):
        m = COM.search(line)
        if not m:
            continue
        cid = m.group(1)
        before = line[:m.start() - 0]
        code = before
        dnow = depth_at[i] + code.count('[') + code.count('{') - code.count(']') - code.count('}')
        toks = tuple(TOK.findall(code))
        if code.strip():
            if dnow <= 0 and depth_at[i] <= 0:
                out[cid] = ('outside-beside', re.sub(r'\s+', ' ', re.sub(r'[\[{].*', '', code)).strip())
            elif dnow <= 0:
                out[cid] = ('outside-beside', 'close')
            elif toks:
                out[cid] = ('beside', toks)
            else:
                out[cid] = ('beside-struct', re.sub(r'\s+', '', code))
        else:
            j = i + 1
            while j < len(lines) and lines[j].strip().startswith('#'):
                j += 1
            if j >= len(lines):
                out[cid] = ('eof',)
            elif lines[j].strip() == '':
                out[cid] = ('detached',)
            else:
                nxt = lines[j].split('#')[0]
                ntoks = tuple(TOK.findall(nxt))
                if depth_at[j] <= 0:
                    out[cid] = ('above-outside', re.sub(r'\s+', ' ', re.sub(r'[\[{].*', '', nxt)).strip())
                elif ntoks:
                    out[cid] = ('above', ntoks)
                else:
                    out[cid] = ('above-struct', re.sub(r'\s+', '', nxt))
    return out


def order(text):
    return re.findall(r'e\d+|#c\d+', text)


class Gen:
    def __init__(self, rng, kind, opts):
        self.r = rng
        self.kind = kind
        self.o = opts
        self.c = 0
        self.e = 0

    def com(self):
        self.c += 1
        return f'#c{self.c}'

    def elem(self):
        self.e += 1
        n = self.e
        r = self.r
        if self.kind == 'array':
            forms = [f'"e{n}"'] * 4 + [f"'e{n}'", f'["e{n}", 1]', f'{{ k = "e{n}" }}', f'{{k="e{n}", j=[1,2]}}', f'[["e{n}"]]']
            if self.o.get('unicode'):
                forms.append(f'"e{n} é中\U0001f345"')
            return n, r.choice(forms)
        key = f'k{n}'
        if r.random() < 0.15:
            key = f'"k {n}"'
        forms = [f'"e{n}"'] * 4 + [f'["e{n}", 1]', f'{{ k = "e{n}" }}']
        sp = r.choice([' = ', ' = ', '=', ' =  '])
        return n, f'{key}{sp}{r.choice(forms)}'

    def build(self):
        r = self.r
        o = self.o
        op, cl = ('[', ']') if self.kind == 'array' else ('{', '}')
        n = r.choice([0, 1, 1, 2, 2, 3, 3, 4, 5])
        elems = [self.elem() for _ in range(n)]
        self.elems = elems
        multi = r.random() < 0.75
        if not multi:
            pad = r.choice(['', ' ', '  '])
            sep = r.choice([', ', ', ', ',', ' , ', ',  ', ',\t'])
            tc = r.choice(['', '', ',', ', ', ' ,']) if n else ''
            body = sep.join(t for _, t in elems)
            if n == 0:
                return op + r.choice(['', ' ', '  ']) + cl
            return f'{op}{pad}{body}{tc}{pad}{cl}'
        ind = r.choice(['  ', '    ', '\t', '', ' '])
        # rows
        rows = []
        i = 0
        while i < n:
            k = 1
            if o.get('shared_rows') and r.random() < 0.25:
                k = r.choice([2, 3])
            rows.append(elems[i:i + k])
            i += k
        s = op
        first_on_open = bool(rows) and r.random() < 0.15
        if not first_on_open:
            if o.get('comments') and r.random() < 0.2:
                s += ' ' + self.com()
            elif r.random() < 0.1:
                s += ' '
            s += '\n'
        nrows = len(rows)
        close_on_last = bool(rows) and r.random() < 0.15
        for ri, row in enumerate(rows):
            last = ri == nrows - 1
            on_open = ri == 0 and first_on_open
            if not on_open:
                if o.get('blank') and r.random() < 0.15:
                    s += '\n'
                if o.get('detached') and r.random() < 0.15:
                    s += f'{ind}{self.com()}\n\n'
                if o.get('comments') and r.random() < 0.3:
                    for _ in range(r.choice([1, 1, 2])):
                        s += f'{ind}{self.com()}\n'
                s += ind
            elif r.random() < 0.5:
                s += ' '
            s += r.choice([', ', ', ', ',', ' , ']).join(t for _, t in row)
            comma = True
            if last:
                comma = r.random() < 0.6
            if comma:
                s += r.choice([',', ',', ' ,'])
            if last and close_on_last:
                s += r.choice(['', ' '])
            else:
                if o.get('comments') and r.random() < 0.5:
                    s += r.choice([' ', '  ', '\t', '']) + self.com()
                elif r.random() < 0.05:
                    s += ' '
                s += '\n'
        if not (rows and close_on_last):
            if o.get('comments') and r.random() < 0.15:
                s += f'{ind}{self.com()}\n'
            if o.get('blank') and r.random() < 0.08:
                s += '\n'
            s += r.choice(['', '', ind])
        s += cl
        return s


def make_doc(rng, kind, opts):
    g = Gen(rng, kind, opts)
    body = g.build()
    where = rng.choice(['root', 'root', 'sect', 'aot', 'nested'])
    name = 'a'
    before = ''
    after = ''
    if opts.get('comments') and rng.random() < 0.3:
        before += f'{g.com()}\n\n'
    if rng.random() < 0.5:
        before += 'first = 1\n'
    if opts.get('comments') and rng.random() < 0.3:
        before += f'{g.com()}\n'
    tail = ''
    if opts.get('comments') and rng.random() < 0.3:
        tail = ' ' + g.com()
    if rng.random() < 0.6:
        after += 'z = 26\n'
    if rng.random() < 0.4:
        after += '\n[zz]\nq = 1\n'
    if where == 'root':
        path = name
        doc = f'{before}{name} = {body}{tail}\n{after}'
    elif where == 'sect':
        path = 'sect.' + name
        doc = f'top = 0\n\n[sect]\n{before}{name} = {body}{tail}\n{after}'
    elif where == 'aot':
        path = 'aot[1].' + name
        doc = f'[[aot]]\nn = 0\n\n[[aot]]\n{before}{name} = {body}{tail}\n{after}'
    else:
        # the target is the first element of an outer multi-line array
        path = 'outer[0]'
        tail = ''
        doc = f'{before}outer = [\n  {body},{tail}\n  7,\n]\n{after}'
    return doc, path, g


def navigate(data, path):
    cur = data
    parent = None
    key = None
    for part in re.findall(r'[A-Za-z_]\w*|\[-?\d+\]', path):
        parent = cur
        if part.startswith('['):
            key = int(part[1:-1])
        else:
            key = part
        cur = cur[key]
    return parent, key, cur


def keyname(tok_text):
    # for inline entries: the key text and its python name
    m = re.match(r'("k \d+"|k\d+)', tok_text)
    k = m.group(1)
    return k, k.strip('"')


FAILS = collections.Counter()
EXAMPLES = {}


def fail(cat, doc, args, out, note=''):
    FAILS[cat] += 1
    if cat not in EXAMPLES or len(doc) < len(EXAMPLES[cat][0]):
        EXAMPLES[cat] = (doc, args, out, note)


def check(doc, args, kind, path, g, edit, variant='lf'):
    """edit: ('rm', n) | ('append',) | ('setnew',) | ('setold', n)"""
    send = doc
    if variant == 'crlf':
        send = doc.replace('\n', '\r\n')
    elif variant == 'nonl':
        send = doc[:-1] if doc.endswith('\n') else doc
    elif variant == 'bom':
        send = '﻿' + doc
    rc, out, err = run(send, *args)
    if rc != 0:
        fail('nonzero-exit', doc, args, err)
        return
    if variant == 'crlf':
        if '\n' in out.replace('\r\n', ''):
            fail('crlf-bare-lf', doc, args, out)
        if '\r' in out.replace('\r\n', ''):
            fail('crlf-bare-cr', doc, args, out)
        out_n = out.replace('\r\n', '\n')
    elif variant == 'nonl':
        if out.endswith('\n') and not send.endswith('\n'):
            fail('nonl-gained-newline', doc, args, out)
        out_n = out + '\n'
    elif variant == 'bom':
        if not out.startswith('﻿'):
            fail('bom-lost', doc, args, out)
        out_n = out.lstrip('﻿')
    else:
        out_n = out
    if variant != 'lf':
        rc2, base, _ = run(doc, *args)
        if base != out_n:
            fail(f'{variant}-differs-from-lf', doc, args, out, base)
        return
    try:
        got = tomllib.loads(out)
    except Exception as ex:
        fail('invalid-toml', doc, args, out, str(ex))
        return
    want = tomllib.loads(doc)
    parent, key, cont = navigate(want, path)
    removed_tok = None
    rename = {}
    if edit[0] == 'rm':
        n = edit[1]
        removed_tok = f'e{n}'
        if kind == 'array':
            idx = [i for i, (m, _) in enumerate(g.elems) if m == n][0]
            del cont[idx]
        else:
            _, pk = keyname([t for m, t in g.elems if m == n][0])
            del cont[pk]
    elif edit[0] == 'append':
        cont.append('e999')
    elif edit[0] == 'setnew':
        cont['k999'] = 'e999'
    elif edit[0] == 'setold':
        n = edit[1]
        rename[f'e{n}'] = 'e998'
        if kind == 'array':
            idx = [i for i, (m, _) in enumerate(g.elems) if m == n][0]
            cont[idx] = 'e998'
        else:
            _, pk = keyname([t for m, t in g.elems if m == n][0])
            cont[pk] = 'e998'
    if got != want:
        fail('data-mismatch', doc, args, out, f'want {want}\n got {got}')
        return
    a_in = analyze(doc)
    a_out = analyze(out)
    def norm(o):
        if o[0] in ('beside', 'above'):
            t = tuple(x for x in o[1] if x != 'e999')
            return (o[0], t) if t else ('new-element',)
        if o[0] == 'outside-beside':
            return ('outside-beside',)
        return o
    a_out = {c: norm(o) for c, o in a_out.items()}
    a_in = {c: (('outside-beside',) if o[0] == 'outside-beside' else o) for c, o in a_in.items()}
    exp = {}
    for cid, owner in a_in.items():
        if owner[0] in ('beside', 'above'):
            toks = tuple(rename.get(t, t) for t in owner[1] if t != removed_tok)
            if not toks:
                continue
            exp[cid] = (owner[0], toks)
        else:
            exp[cid] = owner
    if set(exp) - set(a_out):
        lost = sorted(set(exp) - set(a_out))
        kinds = sorted({a_in[c][0] for c in lost})
        fail('comment-lost:' + '+'.join(kinds), doc, args, out, f'lost {lost}')
    if set(a_out) - set(exp):
        extra = sorted(set(a_out) - set(exp))
        kinds = sorted({a_in[c][0] for c in extra})
        fail('comment-survived-its-element:' + '+'.join(kinds), doc, args, out, f'extra {extra}')
    for cid in set(exp) & set(a_out):
        if exp[cid] != a_out[cid]:
            fail(f'comment-moved:{edit[0]}:{exp[cid][0]}->{a_out[cid][0]}', doc, args, out, f'{cid}: want {exp[cid]} got {a_out[cid]}')
    # order of surviving things
    o_in = [rename.get(t, t) for t in order(doc) if t != removed_tok and (not t.startswith('#') or t[1:] in a_out)]
    o_out = [t for t in order(out) if t not in ('e999',)]
    if o_in != o_out and not (set(exp) - set(a_out)) :
        fail('order-changed', doc, args, out)
    # the lines outside the container: everything before the key line and after the close
    head = doc.split('a = ')[0] if 'outer' not in path else doc.split('outer = ')[0]
    if not out.startswith(head):
        fail('text-before-changed', doc, args, out)
    for tailtxt in ('z = 26\n', '\n[zz]\nq = 1\n'):
        if tailtxt in doc and tailtxt not in out:
            fail('text-after-changed', doc, args, out)
    if doc.endswith('\n') != out.endswith('\n'):
        fail('final-newline', doc, args, out)


def main():
    seed = int(sys.argv[1]) if len(sys.argv) > 1 else 1
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 400
    flags = sys.argv[3].split(',') if len(sys.argv) > 3 else ['comments', 'blank', 'shared_rows']
    opts = {f: True for f in flags}
    rng = random.Random(seed)
    ncases = 0
    for _ in range(count):
        kind = rng.choice(['array', 'inline'])
        doc, path, g = make_doc(rng, kind, opts)
        try:
            tomllib.loads(doc)
        except Exception as ex:
            print('GENERATOR BUG', ex); print(doc); sys.exit(2)
        edits = []
        for idx, (n, t) in enumerate(g.elems):
            if kind == 'array':
                i = idx if rng.random() < 0.7 else idx - len(g.elems)
                edits.append((['rm', f'{path}[{i}]'], ('rm', n)))
                if rng.random() < 0.3:
                    edits.append((['set', f'{path}[{i}]', 'e998'], ('setold', n)))
            else:
                k, _ = keyname(t)
                edits.append((['rm', f'{path}.{k}'], ('rm', n)))
                if rng.random() < 0.3:
                    edits.append((['set', f'{path}.{k}', 'e998'], ('setold', n)))
        if kind == 'array':
            edits.append((['append', path, 'e999'], ('append',)))
        else:
            edits.append((['set', f'{path}.k999', 'e999'], ('setnew',)))
        for args, edit in edits:
            for variant in ('lf', 'crlf', 'nonl', 'bom'):
                ncases += 1
                check(doc, args, kind, path, g, edit, variant)
    sys.exit(report(f'seed {seed}: {ncases} cases, flags {flags}', FAILS, EXAMPLES))


if __name__ == '__main__':
    main()
