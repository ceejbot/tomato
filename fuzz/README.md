# Fuzzers

These generate TOML documents, run `tomato` on them, and check the result
against something that shares no code with `tomato`: Python's `tomllib` for the
data, and the layout of the page for the comments. Every element in a generated
document carries a unique token (`e1`, `e2`, ...) and so does every comment
(`#c1`, `#c2`, ...), so a comment's owner can be read off the text before and
after an edit without knowing how `toml_edit` stores it.

They exist because the unit tests for comment handling were written from the
same understanding of `toml_edit` as the code, and passed on every layout
their author had thought of while the code was wrong on others.

## Running

    just fuzz               # seed 1, 150 documents per fuzzer, under a minute
    just fuzz 7 2000        # another seed, a longer run

`just ci` runs the first form. A run is deterministic for a given seed and
count. It needs Python 3.15 or later and nothing outside the standard library:
the generated documents use TOML 1.1 (inline tables that span lines), which
`tomllib` reads from 3.15 on.
The binary tested is `target/debug/tomato`, or `$TOMATO` if that is set.

| Script | What it edits | What it checks |
| --- | --- | --- |
| `fuzz_seq.py` | arrays and inline tables: `rm`, `set`, `append` | data, comment owners, order, the text outside the list, line endings |
| `fuzz_tab.py` | keys, tables, arrays of tables | data, comment owners, every untouched line |
| `fuzz_data.py` | random paths in varied documents, with values of every type | data only |
| `fmt_fuzz.py` | a copy of each value, made with `get -f toml` and `set` | that the output parses to what `get -f json` says, and that the copy equals the original |
| `tab_variants.py` | the `fuzz_tab.py` documents as CRLF, with a byte-order mark, with no final newline | that the edit is the same edit |

`run.py` runs all five; `h.py` holds what they share.

## Reading a failure

A fuzzer prints each category of finding with a count, and the smallest
document that showed it: the input, the command, the output, and what was
expected. Run the command on the input by hand to reproduce it.

A finding is one of three things. The code is wrong: fix it, and add the
document to the unit tests in `src/decor.rs`. The fuzzer's idea of the right
answer is wrong: fix the fuzzer. Or it is behaviour the project has decided to
keep: add its category to `KNOWN` in `h.py`, with the reason. Findings marked
`(known)` do not fail a run.
