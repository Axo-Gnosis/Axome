# TODO

## Ongoing

- [ ] Keep CommandCenter updated
  Register new features, views, and actions as commands so they are discoverable in the command palette and keyboard shortcuts.

## Backlog

- Memory: gate folder-level `memory.bank`/`memory.banks` on Workspace Trust (D4) once it exists; today any opened repo may point memory at any bank or path.

### UI

- [ ] `VariableHeightVirtualList` sibling primitive
  Land a measurement-based variant of `FixedHeightVirtualList` that caches per-row heights (cached on `entry.height` for diff rows), then migrate `DiffStack.svelte` onto it. Today the diff stack ships its own `setDiffScrollContext` + `IntersectionObserver` (in `MonacoDiffBody.svelte`) + `heightPreloader` pipeline while the file tree uses `FixedHeightVirtualList`. One shared primitive set keeps both stacks coherent.
  `DiffStack.svelte` mounts a `DiffStackFile` header for every file (measured: 1,000 files ≈ 305 ms mount, ~12k DOM nodes); window headers as part of this migration.
- [ ] Overscroll feature
  Allow elastic overscroll when scrolling past the end of a scrollable surface.
  Start with a single-surface prototype and settle the threshold, max distance, trigger input, and return behavior before expanding it.

### Git Stash UX

- [ ] Stash operation error handling
  Pop/apply conflicts already route to the Changes pane, but the guidance says "then continue" (stash has no operation to continue) and never says the entry was kept and must be dropped after resolving. "Local changes would be overwritten" and drop failures fall through to a generic toast. `popStash` reuses the "Applying stash" / "Stash applied" notification text.
- [ ] Stash action button states
  Add in-flight or disabled states for the row Pop / Drop buttons and the context-menu Apply / Pop / Branch items so rapid clicks cannot race shifted stash indices (two quick Pops on `stash@{0}` pop two entries).

### Editor

- [ ] Editor settings
  There is no `editor` settings section; only code font family/size are configurable (via `typography`). `renderWhitespace: 'all'`, `tabSize: 2`, and `insertSpaces` are hardcoded in `MonacoEditor.svelte`; `wordWrap` is markdown-only; indent rainbow is an in-memory toggle that resets on reload.

### Language Support

- [ ] Bash: bash-language-server builtin, shfmt formatter
- [ ] Java: jdtls builtin
- [ ] Markdown: marksman builtin
- [ ] TOML: real highlighting (currently mapped to `ini`; add a Shiki grammar) and a taplo builtin
- [ ] YAML: yaml-language-server builtin
- [ ] JSX / TSX: `.jsx`/`.tsx` map to plain `javascript`/`typescript` with no `javascriptreact`/`typescriptreact` language IDs; verify LSP servers handle JSX correctly

### Diff View

- [ ] Verify repeat reveal of the same file in commit and stash diffs without an unnecessary viewer remount.
  Scroll away and reselect the file. Check `DiffStack.svelte` for the reveal and `DiffSurface.svelte` for whether the viewer remounts.
- [ ] Investigate editable diff mode
- [ ] Add a visual focus cue when opening a diff-stack file from the git tree

### Markdown

- [ ] Interactive checklists
  `remark-gfm` already renders `- [ ]` / `- [x]` as disabled checkboxes; make them clickable and write the toggle back to the source.

### Startup

- [ ] Render the workbench before all startup work finishes
  `WorkbenchPage.svelte` starts shell and integration catalog loading in the background. The path that gates rendering registers the desktop open-target listener, waits for saved projects and text-file sync listeners, then runs `restoreWorkbench` in `workbench/state.svelte.ts`. Restore loads retained items (`openItems.svelte.ts`), restores right panes (reclaiming desktop files in `rightPane.svelte.ts`), then resolves and claims the last active project (`focus.svelte.ts`) and opens its chat, preferring a retained chat. The page then waits for active-work reconciliation and, on desktop, signals `window.ready()` and enables deep links before showing the workbench.
- [ ] Investigate shell and task reattachment on Reload View
  `reloadView` in `src/lib/features/app-actions/actions.svelte.ts` confirms dirty text on desktop before reloading; the web unload guard handles it on web. Check whether live shells and tasks reattach and whether task output survives a reload before deciding if users need a warning.

### File Handling & File Explorer

- [ ] Vykar repo backups (beta opt-in)
  Add an opt-in backup management section to the files sidebar.
- [ ] Inline rename for files and folders
  Replace the `PromptDialog` (also used for New File / New Folder) with an in-tree input.
- [ ] Paste: safety cap, progress, and cancel
  `FileService::paste` has no size/count limit, progress, or cancel, and the UI shows only a final success toast. The frontend already pastes one source per call, a natural place to hook progress and cancel.
- [ ] Symlink support in file operations
  Copy (and cross-filesystem cut) follows symlinks instead of preserving them and fails on links to directories. `delete` and `paste_collisions` use `exists()`, so broken symlinks cannot be deleted or detected as collisions.
- [ ] File operations follow-through
  Add a Duplicate action and an explicit Delete Permanently (menu item / Shift+Delete). The delete dialog says "Delete File" for folders too.
- [ ] File preview/viewer for common types
  Images, audio, video, and markdown preview exist. Missing: JSON/CSV/structured data views, SVG as image, PDF, and media preview for files opened at a git ref.

### Notifications & Feedback

- [ ] Notification update API should allow clearing descriptions
  `NotificationUpdate.description` ignores `undefined`, so `runNotifiedTask` success toasts keep the loading description.
- [ ] Progress + cancel in notifications
  `Notification` has no progress or cancel fields and there are no shared cancel semantics; the only cancel path (large-file reads) lives inside `FileEditor`, outside the store.

### Terminal / PTY

- [ ] Verify that PTY input stays fenced across run ID reuse
  Server-initiated stop and worktree root drain already invalidate fanouts. In `src-crates/axome-server/src/pty_stream.rs`, fanout `input` now resolves the Host backend using the stream's attachment token rather than calling `host.pty.write(run_id, ...)` or `host.pty.resize(run_id, ...)` by ID alone. Verify that a stale fanout cannot write to or resize a replacement run after the Host independently evicts a completed run or replaces a run under the same textual ID, including if the old stream attempts to reattach. Keep the check at the Host boundary without a core-to-server callback.

### Performance

- [ ] Switch desktop PTY `Channel<Vec<u8>>` to `tauri::ipc::InvokeResponseBody::Raw`
  Desktop shell start, task start, and PTY view attachment output channels still send JSON number arrays (~3.5× binary size), decoded via `new Uint8Array(bytes)` in `transport.desktop.ts`. Web/remote already use raw frames.
- [ ] Revisit git reconcile polling
  `git_watcher` now pushes `GitChanged` events and invalidates the 300 ms summary cache, yet the active folder still polls every 2 s (`RECONCILE_INTERVAL_MS`). Decide whether the poll can be slowed or dropped.
