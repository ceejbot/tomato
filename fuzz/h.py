import os, pathlib, subprocess, tomllib, sys

# The binary under test: $TOMATO, or the debug build of the checkout this file is in.
T = os.environ.get("TOMATO") or str(pathlib.Path(__file__).resolve().parent.parent / "target" / "debug" / "tomato")
if not os.path.exists(T):
    sys.exit(f"no binary at {T}: run `cargo build`, or set TOMATO")

# Findings that are decisions, not defects. A run fails on anything else.
#   empty-*-vanished   removing the last key of a table that has no header of its
#                      own removes the table too (REVIEW.md, "Demoted")
#   refused(expected   tomato declines to turn an array-of-tables entry into a
#                      value, or to append to something that is not an array
KNOWN = ("empty-table-vanished", "empty-container-vanished", "refused(expected-kind)")


def known(category):
    return any(k in category for k in KNOWN)


def report(summary, fails, examples):
    """Print what a run found. Returns its exit status: 1 if anything is new."""
    print(summary)
    for cat, n in fails.most_common():
        print(f"  {n:5d}  {cat}" + ("  (known)" if known(cat) else ""))
    new = sorted(cat for cat in examples if not known(cat))
    for cat in new:
        doc, args, out, note = examples[cat]
        print("=" * 70)
        print("CATEGORY", cat, "| tomato", " ".join(args))
        print("--- in"); print(doc, end="")
        print("--- out"); print(out, end="" if out.endswith("\n") else "<no-nl>\n")
        if note:
            print("--- note"); print(note)
    return 1 if new else 0


def run(doc, *args, binary=False):
    data = doc if isinstance(doc, bytes) else doc.encode("utf-8")
    p = subprocess.run([T, *args], input=data, capture_output=True)
    out = p.stdout if binary else p.stdout.decode("utf-8", "replace")
    return p.returncode, out, p.stderr.decode("utf-8", "replace")


def show(doc, *args):
    rc, out, err = run(doc, *args)
    print("=== tomato", " ".join(args), " rc=%d" % rc)
    print("--- in");  print(doc, end="" if doc.endswith("\n") else "<no-nl>\n")
    print("--- out"); print(out, end="" if out.endswith("\n") else "<no-nl>\n")
    if err.strip():
        print("--- err"); print(err)
    try:
        tomllib.loads(out)
    except Exception as e:
        if rc == 0:
            print("!!! OUTPUT DOES NOT PARSE:", e)
    return rc, out, err
