#!/usr/bin/env python3
"""Checks the compiler's test coverage against ci/coverage-floor.

  ci/coverage-check.py macos.lcov [linux.lcov ...]           check
  ci/coverage-check.py --update macos.lcov [linux.lcov ...]  raise the floor
  ci/coverage-check.py --runtime runtime-macos.lcov ...      the C runtime,
                                                  against ci/coverage-floor-runtime
  ci/coverage-check.py --std std.lcov ...         the standard library
                    (ci/std-coverage.sh), against ci/coverage-floor-std

A block whose first line has a `// can't happen: <reason>` comment (a
safety net for a case the code proves impossible) isn't counted, up to the
`}` that closes it; the report says how many lines were left out that way.

Several lcov files (one per system) are merged: a line counts as covered if
the tests ran it on any system, so code that only exists for macOS or Linux
is covered by that system's run. The check fails when coverage drops below
the floor: a change must come with tests for its new lines. The floor only
goes up (`--update` after adding tests), until it reaches 100%.
"""
import os
import sys

FLOOR = os.path.join(os.path.dirname(__file__), "coverage-floor")
RUNTIME_FLOOR = os.path.join(os.path.dirname(__file__), "coverage-floor-runtime")
STD_FLOOR = os.path.join(os.path.dirname(__file__), "coverage-floor-std")


def name(f):
    """A source file as the report names it: src/main.rs, runtime/sched.c.
    The runtime is compiled from copies in BinX's cache, so its paths are
    the cache's: only the file name counts. Mbed TLS isn't BinX's code (it
    has its own tests) and isn't counted."""
    if "/src/" in f:
        return f[f.index("/src/") + 1:]
    if "mbedtls" in f:
        return None
    if f.endswith((".c", ".h")):
        return "runtime/" + os.path.basename(f)
    return f


ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MARK = "// can't happen:"
SKIPPED = set()


def excluded(f):
    """The lines of `f` (src/x.rs, runtime/x.c) inside can't-happen blocks."""
    try:
        lines = open(os.path.join(ROOT, f)).read().split("\n")
    except OSError:
        return set()
    out = set()
    for i, line in enumerate(lines):
        if MARK not in line:
            continue
        depth = 0
        for j in range(i, len(lines)):
            out.add(j + 1)
            depth += lines[j].split("//")[0].count("{") - lines[j].split("//")[0].count("}")
            if depth <= 0:
                break
    return out


def read(paths):
    lines = {}  # (file, line) -> covered?
    skip = {}
    for path in paths:
        f = None
        for row in open(path):
            row = row.strip()
            if row.startswith("SF:"):
                f = name(row[3:])
            elif row.startswith("DA:") and f:
                n, hits = row[3:].split(",")[:2]
                if f not in skip:
                    skip[f] = excluded(f)
                if int(n) in skip[f]:
                    SKIPPED.add((f, int(n)))
                    continue
                key = (f, int(n))
                lines[key] = lines.get(key, False) or int(hits) > 0
    return lines


def main():
    args = sys.argv[1:]
    update = "--update" in args
    floor_file = RUNTIME_FLOOR if "--runtime" in args else STD_FLOOR if "--std" in args else FLOOR
    paths = [a for a in args if a not in ("--update", "--runtime", "--std")]
    if not paths:
        sys.exit(__doc__)
    lines = read(paths)
    files = {}
    for (f, _), hit in lines.items():
        h, t = files.get(f, (0, 0))
        files[f] = (h + hit, t + 1)
    for f in sorted(files):
        h, t = files[f]
        missed = sorted(n for (g, n), hit in lines.items() if g == f and not hit)
        shown = ", ".join(map(str, missed[:12])) + (" ..." if len(missed) > 12 else "")
        print(f"{f:22} {100 * h / t:6.2f}%  {t - h:5} lines not run" + (f": {shown}" if missed else ""))
    hit = sum(lines.values())
    pct = 100 * hit / len(lines)
    floor = float(open(floor_file).read().strip())
    print(f"\ntotal {pct:.2f}% of {len(lines)} lines (floor {floor:.2f}%)")
    if SKIPPED:
        print(f"left out: {len(SKIPPED)} lines in can't-happen blocks (`{MARK} ...`)")
    if update:
        if pct > floor:
            open(floor_file, "w").write(f"{pct:.2f}\n")
            print(f"floor raised to {pct:.2f}%")
        return
    if pct + 1e-9 < floor:
        sys.exit(f"coverage dropped below {floor:.2f}%: add tests for the new lines (see above)")


main()
