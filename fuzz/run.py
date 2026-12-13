"""Run every fuzzer once, with every generator option on, and fail if one of
them finds something that is not on the list in h.py. `just fuzz` runs this."""
import pathlib, subprocess, sys

# The generated documents use TOML 1.1: inline tables that span lines and end
# with a comma. tomato reads those, and so must the parser it is checked against.
try:
    import tomllib
    tomllib.loads("a = {\n  b = 1,\n}\n")
except Exception:
    sys.exit("the fuzzers need a tomllib that reads TOML 1.1, which python 3.15 has and 3.14 does not")

HERE = pathlib.Path(__file__).resolve().parent
seed = sys.argv[1] if len(sys.argv) > 1 else "1"
count = sys.argv[2] if len(sys.argv) > 2 else "150"

RUNS = [
    # rm, set and append on arrays and inline tables, in every layout
    ["fuzz_seq.py", seed, count, "comments,blank,shared_rows,detached,unicode"],
    # the same on keys, tables and arrays of tables
    ["fuzz_tab.py", seed, count, "comments,blank,dotted,detached"],
    # the data after an edit, at random paths in varied documents
    ["fuzz_data.py", seed, count],
    # `get -f toml` against `get -f json`
    ["fmt_fuzz.py", seed, count],
    # CRLF, a byte-order mark, and no final newline. Three runs a case, so half as many.
    ["tab_variants.py", seed, str(max(1, int(count) // 2))],
]

failed = []
for script, *args in RUNS:
    print(f"== {script} {' '.join(args)}", flush=True)
    if subprocess.run([sys.executable, "-B", str(HERE / script), *args]).returncode != 0:
        failed.append(script)

if failed:
    sys.exit(f"new findings from {', '.join(failed)}")
print("no new findings")
