# axo `1ff7741`: file changes across a session tree

**axo revision:** `1ff7741397cf0a8c18b7935640df0e442fac4baa` (four commits past `35dcb4d`: `367d6f9` "track and restore file changes across session trees", two docs commits `d250587` and `50c3e03`, and `1ff7741` "anchor tree file changes to their root call, with call outcomes"). Paths are in the axo repository unless they start with `src`. Read from source and from `crates/axo/docs/extending.md`; the Axome break list is from `cargo check --workspace --all-targets` against this revision, and the behaviors marked **Observed** are from Axome's tests in `src-crates/axome-core/src/services/axo/tests.rs` (`changes_*`).

## What breaks when Axome compiles against it

All in `src-crates/axome-core/src/services/axo/`:

- `FileChange.after` and `SquashedChange.after` are `Option<SnapshotBlob>` (absent iff `deleted`): `mod.rs` read `file.after.sha256`, `.binary`, `.omitted`.
- New `Entry::FileRestore { base, changes }`: five exhaustive `Entry` matches (three in `convert.rs`, one each in `live.rs` and `history.rs`).
- New `SessionEvent::TreeFilesChanged { session_id }`: the event match in `live.rs`.
- `SubmissionProvenance::Agent` gained `call_id: Option<String>`: five test literals in `convert.rs`.

Nothing else failed. Axo-Extras needed only its axo pin moved.

## Recorded data (`367d6f9`)

- **`FileChange`** (`crates/axo/src/tools/changes.rs`): `after` is absent iff `deleted`; `before` is absent when `created`, **or when the earlier bytes were not captured before a command changed the file**. New fields: `deleted`, `written_at` (Unix ms), `write_seq`, `source: ChangeSource` (`Tool`, omitted on the wire; `Observed`; `Restore`).
- **`FileRecord.ledger` is optional**: `None` on a change a command made.
- **`bash` and `run_command` record the files they changed** (`crates/axo/src/tools/watch.rs`). A stat-only walk of the cwd before and after each command that can write there (respects `.gitignore`, skips `.git`), plus probes of ledger paths. Results are `details.files` records with `ledger: None`, `source: observed`.
  - Hardcoded caps: 50,000 entries, 75 ms walk, 200 ms git, 200 files per command, a 256 KiB inline patch budget per command on top of 64 KiB per patch. Past the budget `LineDiff.patch_truncated` is set; counts and blobs stay.
  - `before` bytes come from, in order: the session's snapshot store when the file ledger has an entry for the path whose stat matches the pre-command stat (`resolve_before`); git `HEAD` when the file is clean and tracked; otherwise nothing.
  - A background (promoted) command carries its records on `Entry::JobEnd.files`, not on the tool result.
  - An aborted command that changed files returns a tool result (`is_error: true`) instead of a tool error (`crates/axo/src/jobs/command.rs`).
- **Text reads up to 4 MiB are snapshotted**, so a later change of a read file has its `before`.
- **Fold rule** (`fold_changes`, `tools/changes.rs`): changes fold per `key`; a pair is discontinuous when the earlier one's `deleted` differs from the later one's `created` or their blob hashes do not chain; a file that ends where it began (including created then deleted) is dropped unless discontinuous.

## Tree queries (`367d6f9`, `1ff7741`)

- `Session::collect_changes(scope)` and lock-free `Axo::collect_changes(session_path, scope)` return `CollectedChanges { changes: Vec<AttributedChange>, squashed: Vec<SquashedTreeChange> }` (`crates/axo/src/session/changes.rs`). Live journals are read when a session is open, stored files otherwise. Every child referenced by a `ChildStart` on the projected branch is walked, with no depth limit; an unloadable child is skipped with a warning.
- `ChangeScope`: `Session` (the projected branch, the child work it caused, and child work the host drove), `Run { run_id }`, `Range { from, to }` (entry ids; `from` exclusive, `to` inclusive or the leaf; an unknown id is `Error::EntryNotFound`).
- `AttributedChange`: `change`, `session_id`, `session_path`, `job_path` (`[]` root, `["agent_1"]` a direct child), `run_id`, `call_id`, and from `1ff7741`:
  - `anchor: Option<ChangeAnchor { entry_id, call_id }>`: the root-session assistant message whose tool call the change traces back to through spawn and `send` causes (or, with `call_id: None`, the root entry that recorded a change no tool call produced). `None` for descendant work no root call caused, which only `ChangeScope::Session` includes.
  - `outcome: Option<ChangeOutcome { is_error, exit: Option<CommandExit> }>`: how the producing tool result, nested call or `JobEnd` ended. `None` for `FileRestore` and custom messages.
- A background command's files belong to the call that started it, whenever it ends. `codemode` nested calls are not double counted. Work caused from a branch the parent navigated away from is excluded.
- `SquashedTreeChange` is `SquashedChange` with `before` / `after` as `StoredBlob { blob, session_path }`: the two ends can sit in different sessions' stores. `Axo::read_snapshot(session_path, sha256)` reads one.
- `Axo::squash_tree_changes(&[AttributedChange])` nets any subset of a `CollectedChanges.changes`, kept in the order returned. Only files with more than one mutation are re-diffed from blobs.
- `SessionEvent::TreeFilesChanged { session_id }` fires when a file change is journaled in the session or any descendant. It is a hint: it may over-report, and it does not fire on navigation.
- `Session::restore_files(RestoreRequest)` reverts files (open, idle session only) and journals `Entry::FileRestore`. Not adopted; see [T17](../../plan.md#t17-axo-1ff7741-file-changes-across-the-session-tree).

## Observed in Axome's tests

- **Anchor entry ids are Axome's `ChatEntry.id`** for the assistant message holding the call, so a frontend can group changes by turn without run ids (`changes_group_by_anchor_across_live_and_closed_sessions`).
- **A host-spawned child's change** arrives with `session_id` of the child, no anchor, and blobs readable through the child's path (`changes_include_a_child_session_and_read_its_blobs`).
- **A command's change to a file it has no earlier bytes for has `before: None`.** Outside git, that is every file the session did not read or write with a file tool (`changes_mark_files_a_command_created_modified_and_deleted`).
- **A file one command creates and a later command deletes does not net out.** The creation's `after` blob is stored but the path is not entered in the file ledger, so the deletion has `before: None`, the pair is discontinuous, and the tree squash returns the file with `created: true`, `deleted: true`, no blobs and `mutations: 2` (same test). [INFERENCE] By the same rule in `resolve_before`, a file one command creates or changes and a later command changes again comes back `discontinuous` unless it is clean in git or was read in between; not exercised.

## Not measured

- Cost of the walk and git calls around `bash` on large repositories and on remote hosts.
- Cost of `collect_changes(Session)` on long chats with many children, and how often `TreeFilesChanged` fires in a busy tree.
- Whether `restore_files` flips `ChatLive.running` for its duration.

## What Axome did with it

[T17](../../plan.md#t17-axo-1ff7741-file-changes-across-the-session-tree) and [P53](../../design.md#decisions).
