#!/bin/sh
# Runs the tests of the official packages with one compiler, and prints a line for each.
#
#   ci/packages.sh target/release/binx          all of them
#   ci/packages.sh target/release/binx 3 14     the third of 14 parts, for GitHub's machines
#   PACKAGES="ini csv" ci/packages.sh target/release/binx
#   BRANCH=wip ci/packages.sh target/release/binx     that branch of each package that has it
#
# A change to the standard library or the runtime can break a package whose own tests nobody
# ran: this is how we know before a merge (.github/workflows/packages.yml).
set -u
binx=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
part=${2:-1}
parts=${3:-1}
[ -x "$binx" ] || { echo "no compiler at $binx"; exit 2; }

work=$(mktemp -d)
mkdir "$work/bin" "$work/packages" "$work/logs"
ln -s "$binx" "$work/bin/binx"
PATH="$work/bin:$PATH"
BINX_HOME="$work/home"
export PATH BINX_HOME

site=https://github.com/binx-packages
if [ -n "${PACKAGES:-}" ]; then
  names=$PACKAGES
else
  names=$(gh api --paginate orgs/binx-packages/repos --jq '.[] | select(.archived | not) | .name' | grep -v '^\.' | sort | awk -v p="$part" -v n="$parts" 'NR % n == p % n')
fi
[ -n "$names" ] || { echo "no packages to test"; exit 2; }

fetch() {
  [ -d "$work/packages/$1" ] && return 0
  for _ in 1 2 3; do
    if [ -n "${BRANCH:-}" ] && git clone -q --depth 1 -b "$BRANCH" "$site/$1" "$work/packages/$1" 2>/dev/null; then
      echo "        $1: its branch $BRANCH"
      return 0
    fi
    git clone -q --depth 1 "$site/$1" "$work/packages/$1" && return 0
    rm -rf "${work:?}/packages/$1"
    sleep 5
  done
  return 1
}

# Some tests read a package that stands beside theirs.
for p in glob jsonvalue regex; do
  fetch "$p" || { echo "can't fetch $p"; exit 2; }
done

failed=0
for p in $names; do
  if ! fetch "$p"; then
    echo "FAILED  $p: can't be fetched"
    failed=$((failed + 1))
    continue
  fi
  [ -f "$work/packages/$p/binx.json" ] && [ -f "$work/packages/$p/test.sh" ] || continue
  from=$(date +%s)
  if (cd "$work/packages/$p" && ./test.sh) > "$work/logs/$p.txt" 2>&1; then
    echo "ok      $p ($(($(date +%s) - from)) s)"
  else
    failed=$((failed + 1))
    echo "FAILED  $p ($(($(date +%s) - from)) s)"
    echo "::group::what $p printed"
    grep -E -A12 '✗|^error|below the minimum|not run' "$work/logs/$p.txt" | head -80
    echo "..."
    tail -15 "$work/logs/$p.txt"
    echo "::endgroup::"
  fi
done
rm -rf "${work:?}"
echo "$failed failed"
[ "$failed" = 0 ]
