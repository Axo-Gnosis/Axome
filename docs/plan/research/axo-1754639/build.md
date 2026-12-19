# axo `1754639`: dependency changes since `216afb8`

The root and Extras manifests drop Tokio’s standard stream feature and move Reqwest form encoding to `extras/axo-codex/Cargo.toml:17`, where the login flow uses it. Extras requests only UTC clock support from Chrono and drops Zstandard’s legacy decoding and dictionary training features (`extras/Cargo.toml:50–56`). The prediction snapshot format and the host API are unchanged.

The native libraries in `flake.nix:31–35` apply only to axo’s development shell. Axome supplies AWS-LC, SQLite and Zstandard in its own `nix/devshell.nix` so the same optimization works here without requiring those libraries on other build targets.
