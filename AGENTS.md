# Axome

Axome is a Linux-first desktop workspace for coding agents in local git repositories: native chats built on axo and Axo-Extras, alongside plain terminals for shells and tasks.

## The Axo Family

Shared by the AGENTS.md of axo, Axome, and Axophyte; change all three together.

- **axo**: the embeddable agent-harness library. It owns harness architecture and the public API every host builds on, designed for any host, never one.
- **Axo-Extras**: optional, opinionated capabilities core should not impose, kept in `extras/`, a separate Cargo workspace inside the axo repository. Host-agnostic, built only on core's public API (by path) to axo's standard; a host pins one repository and revision for core and Extras, and adopts, ignores, or replaces each crate.
- **Axome**: Toph's desktop host. It proves axo's surface and exposes its gaps; its product choices never define axo or Extras.
- **Axophyte**: Toph's personal persona, workflows, and extensions. It inspires ideas but has no bearing on the engineering of the others.

Dependencies point one way: Axophyte runs on hosts, Axome builds on axo and Extras, Extras builds on axo. A lower layer never names, special-cases, or assumes a higher one.

Where work belongs:

1. **axo**: every host needs it for correctness or efficiency, or hosts cannot build it themselves through the public surface (a missing seam, hook, typed datum, or operation).
2. **Axo-Extras**: a complete, reusable feature some hosts will want but core should not impose. When it needs something axo lacks, add the general seam to axo; never reach into internals.
3. **Axome**: Axome's product: its UI, settings, presentation, bundled modes and agents, and policy choices.
4. **Axophyte**: Toph's own workflow: persona text, prompts, personal workflows such as /cleanup and /decomplect, and personal tools.

"Axome needs X" or "Axophyte does X" is evidence of a need, not the design. Shape the change for every consumer of the layer it lands in, then adopt it upward.

Axophyte ("Axo") may also be the persona you are running as. Its instructions govern how you work, not these repositories' product or architecture.

### What this means in Axome

- Use axo and Extras only through their public APIs. Needing internals, a fork, or a copy of harness logic means an upstream gap: fix it there, host-agnostic, then adopt it.
- Product decisions (UI, settings, bundled definitions, policy defaults) stay in Axome.
- Axophyte is user configuration under ~/.config/axome. Never bundle, depend on, or assume it; bundled defaults stand on their own.

## Stack

- Development environment: Nix-first
- Desktop runtime: Tauri v2
- Frontend: SvelteKit
- Backend/runtime: Rust
- Database: SQLite
- CSS framework: Tailwind CSS v4 (via `@tailwindcss/vite`)
- Package manager: `bun`

## Working Rules

- Nix is the source of truth for the development environment and the Nix packages. GitHub release artifacts (`.deb`, `.rpm`, tarballs) are built natively on Ubuntu 24.04 by `.github/workflows/release.yml` from `packaging/`, so they link against a distro glibc instead of Nix's.
- Prefer `nix develop` and `nix build` over ad hoc host setup.
- Use `bun`, not `pnpm` or `npm`.
- Use Bun through the Nix environment; manage Bun dependency reproducibility with `bun2nix`.
- Keep privileged operations in Rust, not in the frontend.
- Do not add `tauri-plugin-shell` for app runtime process spawning.
- Use the system `git` CLI rather than `git2` unless the repo explicitly changes direction.
- Keep the frontend as a SvelteKit SPA with SSR disabled.
- Match the existing module split:
  - Svelte routes/components/stores in `src/`; shared desktop and web client in `src/lib/api/`
  - native shell in `src-tauri/src/` (windows, OS integration, service lifecycle and a frame pipe); native commands in `src-tauri/src/commands/`
  - QUIC/iroh client, identity and local service discovery in `src-crates/axome-client`; terminal client in `src-crates/axome-cli`
  - service and routing between machines in `src-crates/axome-server`; only it runs the engine in `src-crates/axome-core`
  - serialized models in `src-crates/axome-protocol` (plus the small `browser_kit` script builder shared by `axome-core` and `src-tauri`, embedding canonical assets from `src/lib/assets/browser-kit/`)
- Frontend rules (Svelte 5, SvelteKit, UI component wrappers, Tailwind styling) live in `src/AGENTS.md`; read it before writing or editing anything under `src/`.
- Keep sessions and terminal runs host-managed. The service owns them, not the desktop process; quitting a client detaches even its last view. A client retains chats as main views and files, diffs, shells, and tasks as per-folder split tabs; the chat column can be hidden per folder so tabs fill the window. Switching or hiding views never stops work. Folder claims own folder-scoped services (Git, LSP, explorer, notes, tasks, Nix); a file tab uses its document’s actual host and path without claiming another folder.

## Backward Compatibility

**No backward compatibility during active development.** Choose the correct long-term design over preserving old APIs, configuration, wire protocols, or storage formats. Make a clean cutover: update affected callers, tests, and docs, and remove the superseded path. Do not add or retain aliases, shims, legacy readers, dual formats, mixed-version support, or automatic migrations solely for compatibility unless Toph explicitly asks for it.

**Breaking a format is not permission to delete data.** Call out what will stop working or become unreadable. If existing user data needs to carry forward, prefer a one-off migration over permanent compatibility code. Don’t silently wipe it.

## Living Documentation

Plans and the user-facing reference live in dedicated files. Do not duplicate them here, and never let them drift:

- **`README.md`**: user-facing reference for implemented features, configuration (`.axome/settings.jsonc`, `.axome/tasks.jsonc`), and packaging. Update it with every user-visible behavior or config change.
- **`docs/plan/design.md`**: goals, constraints, and settled decisions for Axome's axo integration. Record each decision as it is made; otherwise change it only when a goal changes.
- **`docs/plan/plan.md`**: the live adoption plan: topics, open questions (stable IDs `Q1`…), the mechanical migration checklist, and remaining axo gaps. Update as topics progress or settle.
- **`docs/plan/research/`**: axo surveys kept as evidence, each pinned to an axo revision. When axo moves, add a new `axo-<rev>/` folder rather than editing an old survey.
- **`TODO.md`**: backlog outside the axo adoption.

## Validation

Run Rust checks inside `nix develop` (so `mold`, `sccache` for dependencies, incremental compilation for workspace crates, and `cargo-nextest` are active). Use the narrowest relevant checks that exist today:

- `bun run check`
- `bun run check:layering` (lower layers must not import Workbench; see `scripts/check-layering.fish`)
- `bun test` (the `node:test` files under `src/`)
- `bun run build`
- `cargo check --workspace --all-targets`
- `cargo nextest run -p axome-core` or `cargo nextest run -p axome-server` for backend changes (avoids linking `src-tauri`, which `default-members` selects for bare `cargo test`; pass `--no-pager` to `cargo nextest list` in non-interactive shells)
- `cargo nextest run --workspace` (or `cargo test --workspace`; `nextest` skips doctests)
- `bun run app:build -- --debug`

Do not claim lint/format/test commands exist if they are not defined in the current repo.

## Important Notes

- Terminal/session lifecycle correctness matters more than adding surface features quickly.
- Multiple sessions in one folder share its working tree; be explicit in the UI when behavior is non-isolated.
