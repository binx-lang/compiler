#!/usr/bin/env python3
"""Runs this machine's part of the compiler's tests.

  ci/part.py 2/4 [cargo's own options]    the second of four parts
  ci/part.py 2/4 --objects                the programs that part ran, for llvm-cov
  ci/part.py --check 4                    every test is in a part, and only once

Each system's tests are divided over some machines (.github/workflows/test.yml), so that the
answer comes in minutes, and stays there as tests are added: one more machine is one more number
in `part: [1, 2, 3, 4]`. ci/test-times.json says how many seconds each test program takes on the
slowest system, to divide them evenly; one that isn't there counts as NEW seconds. Only the time
depends on it, never whether a test runs.
"""
import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
NEW = 10
# These run a long list of programs: each part runs its share (tests/share/mod.rs).
SHARED = ["examples", "owner", "regressions"]
# A few long tests in one program: each test goes to one part.
BY_TEST = ["big_code", "sanitize"]


def programs():
    found = [f[:-3] for f in os.listdir(os.path.join(ROOT, "tests")) if f.endswith(".rs")]
    return sorted(found)


def tests_of(program):
    code = open(os.path.join(ROOT, "tests", program + ".rs")).read()
    names = re.findall(r"^#\[test\]\n(?:#\[.*\]\n|//.*\n)*fn (\w+)", code, re.M)
    # Every one of them, or a test would be left out without a word.
    assert len(names) == len(re.findall(r"^\s*#\[test\]", code, re.M)), program
    return names


def divide(parts):
    """For each part: (whole programs, {program: its tests})."""
    times = json.load(open(os.path.join(ROOT, "ci/test-times.json")))
    units = [("unit", None)]
    for p in programs():
        if p in BY_TEST:
            units += [(p, t) for t in tests_of(p)]
        elif p not in SHARED:
            units.append((p, None))
    weight = {}
    for p, t in units:
        weight[p, t] = times.get(p, NEW)
        if t:
            weight[p, t] /= len(tests_of(p))
    out = [(list(SHARED), {}) for _ in range(parts)]
    load = [0.0] * parts
    for p, t in sorted(units, key=lambda u: (-weight[u], str(u))):
        i = load.index(min(load))
        load[i] += weight[p, t]
        if t:
            out[i][1].setdefault(p, []).append(t)
        else:
            out[i][0].append(p)
    return out, load


def check(parts):
    out, load = divide(parts)
    whole = [p for ps, _ in out for p in ps if p not in SHARED]
    single = [(p, t) for _, by in out for p, ts in by.items() for t in ts]
    assert sorted(whole) == sorted(p for p in ["unit"] + programs() if p not in SHARED + BY_TEST)
    assert sorted(single) == sorted((p, t) for p in BY_TEST for t in tests_of(p))
    assert all(p in programs() for p in SHARED + BY_TEST)
    print(f"{len(programs())} test programs in {parts} parts, each once:", *(f"{x:.0f} s" for x in load))


def main():
    if sys.argv[1] == "--check":
        return check(int(sys.argv[2]))
    part, parts = map(int, sys.argv[1].split("/"))
    assert 1 <= part <= parts, sys.argv[1]
    whole, by_test = divide(parts)[0][part - 1]
    options = sys.argv[2:]
    targets = []
    for p in sorted(whole):
        targets += ["--bin", "binx"] if p == "unit" else ["--test", p]
    cargo = ["cargo", "test", "--release"]
    if options == ["--objects"]:
        for p in sorted(by_test):
            targets += ["--test", p]
        made = subprocess.run(cargo + ["--no-run", "--message-format=json"] + targets, cwd=ROOT,
                              check=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        found = (json.loads(row).get("executable") for row in made.stdout.splitlines())
        return print("\n".join(sorted({f for f in found if f})))
    env = dict(os.environ, BINX_PART=sys.argv[1])
    ran = [subprocess.run(cargo + options + ["--no-fail-fast"] + targets, cwd=ROOT, env=env)]
    for p, tests in sorted(by_test.items()):
        ran.append(subprocess.run(cargo + options + ["--test", p, "--", "--exact"] + tests, cwd=ROOT, env=env))
    if any(r.returncode for r in ran):
        sys.exit(f"part {sys.argv[1]}: some tests failed (see above)")


main()
