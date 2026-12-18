"""Generate awkward CSV/TSV files and record what DuckDB's ``read_csv_auto`` makes of them.

The records are the oracle for ``crates/linkml-map-pipeline/src/duckdb_csv.rs``, which emulates the DuckDB 1.5.6
reads upstream makes on its join paths (``read_csv_auto(?, all_varchar=true, delim=..., null_padding=true)``).  Run
under the upstream venv (DuckDB 1.5.6)::

    /home/user/upstream/upvenv/bin/python tests/differential/csv_sniff.py OUT.jsonl N SEED [--big]

then replay the records against the Rust reader::

    DUCKDB_CSV_ORACLE=OUT.jsonl cargo test --release -p linkml-map-pipeline --lib replays_local_oracle_files \\
        -- --include-ignored

Each output line is ``{"id", "delim", "data" (base64), "sniff", "names", "rows"}``, or carries ``"error": {"class",
"msg"}`` instead of the names and rows.  ``--big`` makes half the files 2,047 to 25,000 rows long (past the sniffer's
2,048-row sample and DuckDB's 20,480-row sample size).  ``CLEAN=1`` leaves out quoted newlines and almost every
unterminated quote, and ``TAME=1`` also drops the malformed rows, so that long files are mostly read rather than
rejected.  ``JOBS`` sets the worker count (default 8) and ``SNIFF_TMP`` the directory for the temporary files.
"""

import base64
import json
import multiprocessing as mp
import os
import random
import sys
import tempfile

TAME = os.environ.get("TAME") == "1"
CLEAN = TAME or os.environ.get("CLEAN") == "1"
TMP = os.environ.get("SNIFF_TMP") or os.path.join(tempfile.gettempdir(), "csv_sniff")

WORDS = ["a", "b", "x", "id", "name", "foo bar", "Q", "o1", "p2", "naïve", "日本", "NULL", "null", "N/A", "true",
         "false", "T", "F", "yes", "0x10", "1e3", "-", "#", "#x", "a#b", "\\N", "nan", "inf", "Infinity", "-inf"]
NUMS = ["0", "1", "2", "10", "007", "-3", "+4", "1.5", "2.", ".5", "-0.0", "1e5", "1_000", "1,5", " 12", "12 ",
        "99999999999999999999", "3.14159", "9223372036854775807", "9223372036854775808", "-9223372036854775808"]
DATES = ["2020-01-01", "2021-12-31", "01/02/2020", "13/02/2020", "02-13-2020", "2020/01/02", "20-01-02", "2020-02-30",
         "1.2.2020", "2020-01-01 10:00:00", "2020-01-01T10:00:00", "2020-01-01 10:00:00.123", "2020-01-01 10:00:00+02",
         "2020-01-01 10:00:00Z", "10:00:00", "10:00", "25:00:00", "12:30:45.5", "01/02/2020 10:11:12 PM",
         "2020-01-01 10:00:00 UTC", "2020-01-01 10:00:00 Europe/Paris", "epoch", "infinity", "2020-1-1", "99-01-01"]
BOOLS = ["true", "false", "TRUE", "False", "t", "f", "1", "0", "y", "n"]


def cell(r: random.Random, delim: str, kind: str) -> str:
    k = r.random()
    if kind == "num":
        v = r.choice(NUMS)
    elif kind == "date":
        v = r.choice(DATES)
    elif kind == "bool":
        v = r.choice(BOOLS)
    else:
        v = r.choice(WORDS)
    if k < 0.08:
        return ""
    if k < 0.12:
        return " " * r.randint(1, 2)
    if k < 0.20:
        q = r.choice(['"', "'"])
        inner = v
        x = r.random()
        if x < 0.2:
            inner = v + delim + r.choice(WORDS)
        elif x < 0.3 and not CLEAN:
            inner = v + r.choice(["\n", "\r\n"]) + r.choice(WORDS)
        elif x < 0.4:
            inner = v + q + q + "z"
        elif x < 0.5:
            inner = v + "\\" + q + "z"
        elif x < 0.55:
            inner = ""
        elif x < 0.6:
            inner = " " + v + " "
        s = q + inner + q
        y = r.random()
        if y < (0.0005 if CLEAN else 0.05):
            s = q + inner  # unterminated
        elif y < 0.1 and not TAME:
            s = s + "tail"
        elif y < 0.15:
            s = " " + s
        elif y < 0.2:
            s = s + " "
        return s
    if TAME and k < 0.32:
        return v
    if k < 0.24:
        return v + r.choice(['"', "'"]) + r.choice(WORDS)
    if k < 0.27:
        return v + "\\" + r.choice(['"', "'", "\\", "n", delim])
    if k < 0.29:
        return r.choice([" ", "  "]) + v
    if k < 0.31:
        return v + r.choice([" ", "\t" if delim != "\t" else " "])
    if k < 0.32:
        return v + r.choice([",", ";", "|", "\t"])
    return v


def gen_file(r: random.Random, big: bool) -> tuple[str, bytes]:
    delim = r.choice([",", ",", "\t"])
    nl = r.choice(["\n"] * 6 + ["\r\n"] * 2 + ["\r"])
    ncols = r.choice([1, 1, 2, 2, 3, 3, 3, 4, 5, 12])
    nrows = r.choice([0, 1, 1, 2, 2, 3, 3, 4, 5, 6, 8, 12])
    if big and r.random() < 0.5:
        nrows = r.choice([2047, 2048, 2049, 2050, 4100, 20479, 20480, 20482, 25000])
    kinds = [r.choice(["word", "word", "num", "date", "bool"]) for _ in range(ncols)]
    lines = []
    style = r.random()
    # header
    if r.random() < 0.8:
        hdr = []
        for i in range(ncols):
            x = r.random()
            if x < 0.06:
                hdr.append("")
            elif x < 0.12 and hdr:
                hdr.append(r.choice(hdr))
            elif x < 0.16:
                hdr.append(" " + r.choice(WORDS) + " ")
            elif x < 0.20:
                hdr.append(cell(r, delim, kinds[i]))
            elif x < 0.24:
                hdr.append(r.choice(["A", "a", "a_1", "column1", "column0"]))
            else:
                hdr.append(r.choice(["id", "name", "person_ref", "value", "k", "Id", "x", "y"]) + (str(i) if r.random() < 0.5 else ""))
        lines.append(delim.join(hdr))
    for j in range(nrows):
        x = r.random()
        if x < 0.04:
            lines.append("")
            continue
        if x < 0.08:
            lines.append("#" + r.choice(["", " comment", delim.join(["c", "d"]), "x" * 20]))
            continue
        if x < 0.10 and not TAME:
            lines.append(r.choice(["junk", "Title line", "a" + delim + "b" + delim + "c" + delim + "d"]))
            continue
        if x < 0.115 and not TAME:
            lines.append(r.choice(["  #c", " " + delim + "  #c", "x" + delim + "  #c" + delim + "y", "#" + delim * ncols,
                                   delim * max(0, ncols - 1), "\r" + delim.join(["e"] * ncols), " "]))
            continue
        n = ncols
        if r.random() < 0.12:
            n = max(1, ncols + r.choice([-2, -1] if TAME else [-2, -1, 1, 2]))
        row = [cell(r, delim, kinds[i % ncols]) for i in range(n)]
        if style < 0.1:
            row = [f'"{c}"' for c in row]
        s = delim.join(row)
        if r.random() < 0.05 and not TAME:
            s += delim
        if r.random() < 0.03 and not TAME:
            s += " #" + r.choice(["tail", "x" * 12])
        lines.append(s)
    text = nl.join(lines)
    if r.random() < 0.7:
        text += nl
    if r.random() < 0.05:
        text += nl
    data = text.encode("utf-8")
    z = r.random()
    if z < 0.04:
        data = b"\xef\xbb\xbf" + data
    elif z < 0.05:
        data = b""
    elif z < 0.06:
        data = data.replace(b"a", b"\xff", 1)
    elif z < 0.065:
        data = data.replace(b"a", b"\x00", 1)
    elif z < 0.08 and nl == "\n":
        data = data.replace(b"\n", b"\r\n", 1)
    return delim, data


def run_one(args):
    idx, seed, big = args
    import duckdb

    r = random.Random(f"{seed}:{idx}")
    delim, data = gen_file(r, big)
    con = duckdb.connect()
    fd, path = tempfile.mkstemp(suffix=".csv", dir=TMP)
    os.write(fd, data)
    os.close(fd)
    d = "\\t" if delim == "\t" else delim
    out = {"id": f"{seed}:{idx}", "delim": delim, "data": base64.b64encode(data).decode()}
    try:
        q = f"SELECT Quote, Escape, NewLineDelimiter, Comment, SkipRows, HasHeader, Columns FROM sniff_csv(?, delim=E'{d}', all_varchar=true, null_padding=true)"
        s = con.execute(q, [path]).fetchall()[0]
        out["sniff"] = {"quote": s[0], "escape": s[1], "newline": s[2], "comment": s[3], "skip": s[4], "header": s[5],
                        "names": [c["name"] for c in s[6]]}
    except Exception as e:  # noqa: BLE001
        out["sniff"] = {"error": type(e).__name__ + ": " + str(e).split("\n")[0].replace(path, "<PATH>")}
    try:
        cur = con.execute(f"SELECT * FROM read_csv_auto(?, all_varchar=true, delim=E'{d}', null_padding=true)", [path])
        out["names"] = [x[0] for x in cur.description]
        out["rows"] = [list(t) for t in cur.fetchall()]
    except Exception as e:  # noqa: BLE001
        out["error"] = {"class": type(e).__name__, "msg": str(e).replace(path, "<PATH>")}
    os.unlink(path)
    con.close()
    return json.dumps(out, ensure_ascii=False)


def main():
    out, n, seed = sys.argv[1], int(sys.argv[2]), sys.argv[3]
    big = "--big" in sys.argv
    os.makedirs(TMP, exist_ok=True)
    with mp.Pool(int(os.environ.get("JOBS", "8"))) as pool, open(out, "w") as f:
        f.writelines(line + "\n" for line in pool.imap(run_one, [(i, seed, big) for i in range(n)], chunksize=16))


if __name__ == "__main__":
    main()
