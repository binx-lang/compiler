#!/usr/bin/env python3
"""Puts the counters of ci/std-coverage.sh together, as an lcov file.

  ci/std-coverage.py FOLDER out.lcov

FOLDER has pairs: `x.map` says what line each counter is, `x.hits` has a byte
for each, 1 when it ran. A program that was built and never run has no `.hits`.
A constant (`let LIMIT = 10` at the top of a file) isn't counted: its value is
put where it's used, so its own line never runs.
"""
import glob
import os
import sys


STD = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")


def constants(file):
    try:
        with open(os.path.join(STD, file)) as f:
            return {n for n, text in enumerate(f, 1) if text.startswith("let ")}
    except FileNotFoundError:
        return set()


def main():
    folder, out = sys.argv[1], sys.argv[2]
    lines = {}  # (file, line) -> ran?
    for path in glob.glob(os.path.join(folder, "*.map")):
        with open(path) as f:
            names = f.read().splitlines()
        try:
            with open(path[:-4] + ".hits", "rb") as f:
                hits = f.read()
        except FileNotFoundError:
            hits = b""
        for k, name in enumerate(names):
            file, line = name.rsplit(":", 1)
            at = (file.replace("<std>/", "std/"), int(line))
            lines[at] = lines.get(at, False) or (k < len(hits) and hits[k] != 0)
    for file in {file for file, _ in lines}:
        for line in constants(file):
            lines.pop((file, line), None)
    with open(out, "w") as f:
        for file in sorted({file for file, _ in lines}):
            f.write(f"SF:{file}\n")
            for (name, line), ran in sorted(lines.items()):
                if name == file:
                    f.write(f"DA:{line},{int(ran)}\n")
            f.write("end_of_record\n")
    ran = sum(lines.values())
    print(f"std: {100 * ran / max(1, len(lines)):.2f}% of {len(lines)} lines, written to {out}")


if __name__ == "__main__":
    main()
