# axo `216afb8`: build changes since `c8f9c69`

`crates/axo-extensions/src/lib.rs:9` raises the compiler recursion limit for nested futures. In `crates/axo/src/exec/supervisor.rs:62–74`, the guard still cleans up and returns failure if it cannot watch the parent or signal readiness. The remaining Rust change is in a test. No host API or runtime behavior changes.

The pinned nightly and parallel type checking in `flake.nix` apply only inside axo’s dev shell. Cargo takes dependency optimization settings from the workspace being built, so Axome controls its own profile even after this bump.
