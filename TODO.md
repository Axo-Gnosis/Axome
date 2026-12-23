# TODO

## Ongoing

- [ ] Keep CommandCenter updated

Register new features, views, and actions as commands so they are discoverable in the command palette and keyboard shortcuts.

## Backlog

- **Revisit cross-backend mode/keyword handoff and `model:` overrides:** After using `Session::handoff` for modes (`/plan`, `/research`) and keywords in daily work, check back on how it feels in practice and reconsider whether `model:` overrides on modes and keywords should be simplified or redesigned.
- **`axo-agy-hook` packaging check:** Nix and the release workflow build the hook from the pinned `axo` source and set `AXOME_AGY_HOOK`. Run one Antigravity turn from a packaged build: it is the only proof the hook is found.
- Memory: gate folder-level `memory.bank`/`memory.banks` on Workspace Trust ([D4](docs/plan/design.md#decisions)) once it exists; today any opened repo may point memory at any bank or path.
- pi service tiers (design in `extras/axo-pi/README.md` § Open work).

### Service

- [ ] Support keeping work running after logout (systemd user lingering).
- [ ] Split device preferences from host settings and group Settings by which machine they affect.
- [ ] Protect machine keys from agent shells.
- [ ] Let `axome-cli` choose another machine through the local service.
- [ ] Check tray activation across desktops: click-to-open depends on the panel. **Open Axome** in the menu should always work.

### UI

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
- [ ] Batch turn-diff loading (one call for all files of a turn) once axo exposes turn patches.
- [ ] Add a visual focus cue when opening a diff-stack file from the git tree

### Markdown

- [ ] Git change gutter in the Writing view (Source has it)
- [ ] Editable table cells in Writing, with single-cell edits and no automatic re-padding; a **Format Table** command
- [ ] Mermaid in the shared renderer (chat) and in Writing; footnotes; math
- [ ] Paste and drop images into a Markdown document
- [ ] Render raw HTML blocks in Writing
- [ ] Follow `file.md#heading` links to the heading
  `openLink` drops non-numeric fragments (`src/lib/features/workbench/links/parseLink.ts`).
- [ ] A properties form for frontmatter
- [ ] Move the chat composer to CodeMirror (separate plan)

### Startup

- [ ] Show the workbench while the last chat and split tabs restore.
  Chat lists now load in the background, but `WorkbenchPage.svelte` still waits for file listeners and `restoreWorkbench()` before rendering the workspace.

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
  Images, SVG, audio, video, and markdown preview exist. Missing: PDF (planned in `.axome/plans/pdf-viewer.md`), JSON/CSV/structured data views, and media preview for files opened at a git ref.
- [ ] Chat multimodal uploads and previews for PDF, audio, and video
  Companion to `axo/plan/plan.md`: once `axo` extends `UserBlock`, `PromptPart`, and `read` beyond text + images, wire composer uploads, `@file` attachment hints, and transcript previews for PDF, audio, and video across both native and ACP driver chats.

### Notifications & Feedback

- [ ] Notification update API should allow clearing descriptions
  `NotificationUpdate.description` ignores `undefined`, so `runNotifiedTask` success toasts keep the loading description.
- [ ] Progress + cancel in notifications
  `Notification` has no progress or cancel fields and there are no shared cancel semantics; the only cancel path (large-file reads) lives inside `FileEditor`, outside the store.

### Terminal / PTY

- [ ] Verify that PTY input stays fenced across run ID reuse
  Server-initiated stop and worktree root drain already invalidate fanouts. In `src-crates/axome-server/src/pty_stream.rs`, fanout `input` now resolves the Host backend using the stream's attachment token rather than calling `host.pty.write(run_id, ...)` or `host.pty.resize(run_id, ...)` by ID alone. Verify that a stale fanout cannot write to or resize a replacement run after the Host independently evicts a completed run or replaces a run under the same textual ID, including if the old stream attempts to reattach. Keep the check at the Host boundary without a core-to-server callback.

### Performance

- [ ] Revisit git reconcile polling
  `git_watcher` now pushes `GitChanged` events and invalidates the 300 ms summary cache, yet the active folder still polls every 2 s (`RECONCILE_INTERVAL_MS`). Decide whether the poll can be slowed or dropped.
