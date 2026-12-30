---
name: cleanup-disk-space
description: Use when this repo (path contains `git/gale`) takes up too much disk space, the disk is full or nearly full, a build fails with "No space left on device", or the user asks to clean up, shrink or free space from `target/`, build output, `benchmarks/.repos`, `.clones` or other large files in gale.
---

# Clean up disk space

## Overview

Nearly all of this repo's size is regenerable: cargo never prunes `target/debug`, and
the benchmark and differential harnesses clone whole repos with their `node_modules`.
`cleanup.sh` deletes only those, and knows which parts must stay.

## Steps

1. Dry run, which prints every path with its size and a total per tier:

   ```bash
   bash .claude/skills/cleanup-disk-space/cleanup.sh --clones
   ```

2. Pick the tier from the request:

   | Request | Command |
   |---|---|
   | Clean up, free some space | `bash .claude/skills/cleanup-disk-space/cleanup.sh --apply` |
   | Clean up, but a benchmark or differential run is due soon | the same: the clones are what that run needs |
   | Names the clones or benchmark repos, or wants as much space as possible | `bash .claude/skills/cleanup-disk-space/cleanup.sh --clones --apply` |

   A request to clean up is the go-ahead for its tier. If the user only asked what is
   using the space, stop after the dry run. Sizing and deleting take minutes, so run
   both in the background.

3. Report the free space before and after, every `keep` line that has local work, and
   what the next build or benchmark has to redo (table below). After the first tier,
   say how much `--clones` would add.

## What goes and what it costs

| Path | Tier | To get it back |
|---|---|---|
| Everything in `target/` except `release`, plus `target-docker-linux-x64` | default | The next `cargo` or `bun run build:all` recompiles from scratch |
| `benchmarks/.repos`, `tests/differential/.clones` | `--clones` | The next benchmark or differential run clones and installs again, at the latest upstream commit, so numbers can shift |
| `tests/stylelint-compat/.clones` | `--clones` | `bun extract.mjs` in `tests/stylelint-compat` |
| `target/release` | never | The benchmarks and feature tests run its `gale` binary |
| `node_modules` | never | Small, and the git hooks need lefthook from it |

The "never" rows hold even for "delete everything that isn't source". Say they were kept.

The script does not look at gitignored files inside a clone, so those go with it.

## Before the next benchmark

- `benchmark.sh` uses `tests/differential/.clones` whenever that directory exists, even
  if it holds one clone, and ignores `benchmarks/.repos`. To use the repos already
  installed there, run `bun run benchmark --repos-dir benchmarks/.repos`.
- The kept `target/release/gale` can be older than the source. Run
  `bun run build:release` before `test:api`, `test:features` or `benchmark:quick`.

## When the script keeps something

- **A clone with local changes, commits or stashes:** show the user what is there. Such a
  file can be hand-written and exist nowhere else. Delete the clone only once the user
  says so or the work has been moved out.
- **A clone with thousands of `D` entries:** usually an interrupted checkout. Say so, and
  leave the decision to the user. While it stays, later runs reuse the broken checkout.
- **"In use right now":** a build or benchmark is running. Wait for it. Do not kill it.

## Do not use instead

- `cargo clean`: also deletes `target/release`.
- `git clean -fdX`: also deletes `.claude/settings.local.json` and `node_modules`, and
  skips the clones. With `-ff` it deletes clones without checking them for local work.

Other worktrees have their own `target/`. Run the script from inside each one; it only
touches the checkout it lives in.
