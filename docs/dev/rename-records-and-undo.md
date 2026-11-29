# Rename change records and undo

- Date: 2026-11-29
- Status: implemented (Unreleased)

## Problem

- `rename_files` writes no record. A renamed `userList.tmpl` breaks every reference to it, and nothing says which files moved.
- `group` records its moves in `changes.json`, but nothing reads the record except the reference scanner.
- Neither can be reversed. Outside git, a bad rename is permanent.

## Goals

- Every run that moves files writes one record of the moves.
- `rename_files` can scan for and fix references, as `group` does.
- `reformat undo changes.json` reverses a record: renames, groups and pipelines.

Non-goals:

- Undoing content edits. Content steps are not journalled; git restores them.
- Undoing reference fixes. They are content edits, and `fixes.json` lists each one.
- Records that stay valid on another machine. `base_dir` is absolute.

## Record format

The record is the existing `ChangeRecord` (`changes.rs`).

| Field | `rename_files` | Pipeline |
|-|-|-|
| `operation` | `rename` | the preset or job label |
| `base_dir` | current directory, absolute | current directory, absolute |
| `changes` | one `file_moved` per renamed file, one `directory_renamed` per directory | every move, in execution order |

Paths are relative to `base_dir`, or absolute when outside it. The undo resolves each as `base_dir.join(path)`, which handles both.

- `file_moved` over the unused `file_renamed` variant: the scanner reads `file_moves()`, so a rename record feeds it unchanged. Nothing writes or reads `file_renamed`.
- `directory_renamed` is a new variant. The scanner ignores it: matching a bare directory name such as `utils` would rewrite every occurrence of the word.
- In a pipeline, `group`'s moves are rebased from the group directory to `base_dir`. A standalone `group` keeps its group-relative record, so `apply_fixes` workflows are unchanged.

## Where the record goes

`./changes.json`, or `--changes-file`. An existing file is refused, as `group` already does: it may hold moves whose references are not fixed yet.

Alternative considered: a state directory (`$XDG_STATE_HOME/reformat/`), with a bare `reformat undo` taking the latest record. Rejected, because:

- the state is hidden from the user;
- the record could not be reviewed in the work tree;
- it would differ from `group`.

Cost of the chosen option: outside git, a second rename refuses until the record is removed. Inside git, the guard already refuses, because the first rename left the tree dirty. `rename_files --no-record` skips the record for scripts that rename repeatedly and do not need `undo`.

A record is written only when the run writes and moved at least one file. A dry run, `--check` or `--diff` writes none. If the record cannot be written, it goes to stderr (`save_changes`).

## Reference fixing for renames

`rename_files --scope DIR` (repeatable) scans `DIR` after renaming and writes `fixes.json` (`--fixes-file`). `reformat apply_fixes` applies it. There is no interactive prompt, unlike `group`: `rename_files` runs in scripts and pipelines, where a prompt would block.

## Undo

`reformat undo [--dry-run] RECORD`

1. Walk the changes in reverse order.
2. Simulate first, given the moves before each entry in the walk:
   - `to` exists and `from` is free: move it back.
   - `from` exists and `to` is missing: already undone, skip. This makes an interrupted undo resumable.
   - Anything else refuses the whole undo before anything moves. So does any path inside `.git`.
3. Move each entry back with `fs::rename`.
4. Remove each `directory_created` if it is empty. A directory that is not empty is reported and kept, and the exit status is 2.
5. On full success, delete the record. It describes a state that no longer exists, and a leftover record blocks the next run. On any failure, keep it.

The dirty-tree guard does not apply. The record's own moves are uncommitted by definition, so the guard would always refuse. Undo renames files and never rewrites their contents, so edits made since the move survive.

## Failure modes

| Case | Result |
|-|-|
| A moved file was deleted or moved again | Refused before any move; names the entry |
| Both the original and the new path exist | Refused before any move |
| Record edited to point into `.git` | Refused before any move |
| Record already undone | Every entry skipped; record deleted |
| Group directory gained a new file | Files moved back; directory kept; exit 2 |
| Interrupted mid-undo | Record kept; rerunning skips the entries already reversed |
