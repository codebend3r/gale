#!/usr/bin/env bash
#
# Frees disk space in this checkout of gale by deleting what the repo's own
# scripts can regenerate. Dry run by default: it prints what it would delete.
#
#   bash cleanup.sh                    # show the cargo build output it would delete
#   bash cleanup.sh --apply            # delete it
#   bash cleanup.sh --clones           # also show the corpus clones
#   bash cleanup.sh --clones --apply   # delete both
#
# target/release is always kept: the benchmarks and feature tests run its binary.
# A clone that holds local work is always kept, and reported.
#
# Exit status: 0 on success, 1 if a build is running or a delete failed,
# 2 on a bad argument.

set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd -P)"

APPLY=false
CLONES=false
for arg in "$@"; do
  case "$arg" in
    --apply) APPLY=true ;;
    --clones) CLONES=true ;;
    *) echo "unknown argument: $arg (expected --clones, --apply)" >&2; exit 2 ;;
  esac
done

cd "$ROOT" || exit 1
# Keep `git status` from refreshing the index of the clones it only inspects.
export GIT_OPTIONAL_LOCKS=0
[[ -f Cargo.toml && -d .claude/skills ]] || { echo "not a gale checkout: $ROOT" >&2; exit 1; }

FAILED=0
KEPT=0

free_kb() { df -k "$ROOT" | awk 'NR == 2 { print $4 }'; }
keep() { printf "  keep    %-44s %s\n" "$1" "$2"; KEPT=$((KEPT + 1)); }

# Sizes are measured up front, a few at a time, because walking these trees
# is slow. An --apply run skips them: it reports the free space instead.
SIZES=""
measure() {
  $APPLY && return
  SIZES="$(printf '%s\0' "$@" | xargs -0 -P 6 -n 1 du -sk 2>/dev/null)"
}
size_kb() { awk -F '\t' -v path="$1" '$2 == path { kb = $1 } END { print kb + 0 }' <<<"$SIZES"; }
human() { awk -v kb="$1" 'BEGIN { if (kb >= 1048576) printf "%.1f GB", kb / 1048576; else printf "%.0f MB", kb / 1024 }'; }

TOTAL_KB=0
print_total() {
  $APPLY || printf "  total         %s\n" "$(human "$TOTAL_KB")"
  TOTAL_KB=0
}

# Delete one path given relative to ROOT, or print it in a dry run.
remove() {
  local path="$1"
  [[ -e "$path" || -L "$path" ]] || return 0
  # Never delete through a symlink, such as a target/ shared with other repos.
  if [[ -L "$path" || "$(cd "$(dirname "$path")" && pwd -P)" != "$(dirname "$ROOT/$path")" ]]; then
    keep "$path" "is reached through a symlink"
    return
  fi
  # Everything here is gitignored. A tracked file means the layout changed.
  if [[ -n "$(git ls-files -- "$path" | head -1)" ]]; then
    keep "$path" "contains files tracked by git"
    return
  fi
  if ! $APPLY; then
    local kb
    kb="$(size_kb "$path")"
    TOTAL_KB=$((TOTAL_KB + kb))
    printf "  would delete  %-8s %s\n" "$(human "$kb")" "$path"
  elif rm -rf -- "$path"; then
    printf "  deleted %s\n" "$path"
  else
    printf "  FAILED  %s\n" "$path"
    FAILED=1
  fi
}

# Prints why a clone must be kept, or nothing if it only holds what upstream
# has. Any git error counts as a reason.
local_work() {
  local clone="$1" out
  # Without its own .git, git would answer for the gale repo around it.
  [[ -e "$clone/.git" ]] || { echo "not a git clone"; return; }
  out="$(git -C "$clone" stash list 2>&1)" || { echo "git stash list failed"; return; }
  [[ -z "$out" ]] || { echo "has stashes"; return; }
  out="$(git -C "$clone" log --oneline -1 HEAD --branches --not --remotes 2>&1)" \
    || { echo "git log failed"; return; }
  [[ -z "$out" ]] || { echo "has unpushed commits"; return; }
  out="$(git -C "$clone" status --porcelain 2>&1)" || { echo "git status failed"; return; }
  # The installers and linters the harness runs write these into clones.
  out="$(grep -vE '^(\?\?| M) (.*/)?(bun\.lock|package-lock\.json|yarn\.lock|pnpm-lock\.yaml|\.gale_cache)$' <<<"$out" | grep .)"
  [[ -z "$out" ]] || echo "local changes ($(wc -l <<<"$out" | tr -d ' ')), first: $(head -1 <<<"$out")"
}

# Commands working inside this checkout that write to what is deleted here.
busy="$(lsof -a -d cwd -Fcn 2>/dev/null | awk -v root="$ROOT" '
  /^c/ { cmd = substr($0, 2) }
  /^n/ {
    dir = substr($0, 2)
    if (dir != root && index(dir, root "/") != 1) next
    if (cmd ~ /^(cargo|rustc|cross|hyperfine)/ || dir ~ /\/\.(clones|repos)\//) print "  " cmd " in " dir
  }' | sort -u)"
if [[ -n "$busy" ]]; then
  echo "In use right now:"
  echo "$busy"
  if $APPLY; then
    echo "Nothing deleted. Wait for these to finish, then run this again."
    exit 1
  fi
fi

before="$(free_kb)"

to_measure=(target/* target-docker-linux-x64)
if $CLONES; then
  to_measure+=(benchmarks/.repos/* tests/differential/.clones/* tests/stylelint-compat/.clones/*)
fi
measure "${to_measure[@]}"

echo "Cargo build output"
for path in target/* target-docker-linux-x64; do
  case "$path" in
    target/release) keep "$path" "benchmarks and feature tests run this binary" ;;
    target/CACHEDIR.TAG) ;;
    *) remove "$path" ;;
  esac
done
print_total

if $CLONES; then
  echo "Corpus clones"
  for clone in benchmarks/.repos/* tests/differential/.clones/* tests/stylelint-compat/.clones/*; do
    [[ -d "$clone" ]] || continue
    reason="$(local_work "$clone")"
    if [[ -n "$reason" ]]; then
      keep "$clone" "$reason"
    else
      remove "$clone"
    fi
  done
  print_total
  # benchmark.sh picks its clone directory by whether this one exists.
  $APPLY && rmdir benchmarks/.repos tests/differential/.clones tests/stylelint-compat/.clones 2>/dev/null
fi

echo
if $APPLY; then
  after="$(free_kb)"
  awk -v a="$after" -v b="$before" 'BEGIN { printf "Free space: %.1f GB before, %.1f GB after\n", b / 1048576, a / 1048576 }'
else
  echo "Dry run, nothing deleted. Add --apply to delete."
fi
exit "$FAILED"
