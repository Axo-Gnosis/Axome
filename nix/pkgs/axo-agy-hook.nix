# The hook forwarder `agy` runs for Axome's Antigravity sessions, from the axo revision Axome
# pins. It is a single std-only file, so rustc builds it without axo-agy's dependency graph.
{
  runCommandCC,
  rustc,
  axoSrc ?
    let
      cargo = builtins.fromTOML (builtins.readFile ../../Cargo.toml);
      pin = cargo.workspace.dependencies.axo-agy;
    in
    builtins.fetchGit {
      url = pin.git;
      inherit (pin) rev;
      allRefs = true;
    },
}:
runCommandCC "axo-agy-hook"
  {
    nativeBuildInputs = [ rustc ];
    meta.mainProgram = "axo-agy-hook";
  }
  ''
    mkdir -p "$out/bin"
    rustc --edition 2024 -C opt-level=3 -o "$out/bin/axo-agy-hook" \
      ${axoSrc}/extras/axo-agy/src/bin/axo-agy-hook.rs
  ''
