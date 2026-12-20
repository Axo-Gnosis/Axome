#!/usr/bin/env fish
# One-off: rename the top-level `remotes` settings key to `machines`.
# Delete this script once every machine has run it.

function refuse
    echo "$argv" >&2
    exit 1
end

argparse -X 1 -- $argv; or refuse 'Usage: migrate-remotes-key.fish [settings.jsonc]'

set -l settings $argv[1]
if test -z "$settings"
    # Same resolution as the service: $XDG_CONFIG_HOME, else ~/.config.
    set -l config_home "$XDG_CONFIG_HOME"
    test -n "$config_home"; or set config_home $HOME/.config
    set settings $config_home/axome/settings.jsonc
end

if not test -e "$settings"
    echo "No $settings; nothing to migrate."
    exit 0
end
test -f "$settings" -a -r "$settings" -a -w "$settings"; or refuse "Cannot read and write $settings."

# Scans JSONC by hand so comments, nested keys and string values stay untouched:
# only a key directly inside the root object is renamed.
bun -e '
  // An ES import, not require(): under CommonJS `bun -e` exits 0 on an uncaught throw.
  import fs from "node:fs";
  const path = process.argv[1];
  const text = fs.readFileSync(path, "utf-8");
  const keys = [];
  let depth = 0;
  let expectKey = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === "/" && text[i + 1] === "/") {
      const end = text.indexOf("\n", i);
      i = end < 0 ? text.length : end;
    } else if (c === "/" && text[i + 1] === "*") {
      const end = text.indexOf("*/", i + 2);
      if (end < 0) throw new Error("unterminated comment");
      i = end + 1;
    } else if (c === "\"") {
      let end = i + 1;
      while (end < text.length && text[end] !== "\"") end += text[end] === "\x5c" ? 2 : 1;
      if (end >= text.length) throw new Error("unterminated string");
      if (depth === 1 && expectKey) keys.push({ name: JSON.parse(text.slice(i, end + 1)), start: i, end: end + 1 });
      expectKey = false;
      i = end;
    } else if (c === "{" || c === "[") {
      depth++;
      expectKey = depth === 1 && c === "{";
    } else if (c === "}" || c === "]") {
      depth--;
      expectKey = false;
    } else if (c === ",") {
      expectKey = depth === 1;
    } else if (!/\s/.test(c)) {
      expectKey = false;
    }
  }
  const remotes = keys.filter((key) => key.name === "remotes");
  if (keys.some((key) => key.name === "machines") && remotes.length) {
    console.error(`${path} has both "remotes" and "machines"; merge them by hand.`);
    process.exit(1);
  }
  if (remotes.length !== 1) {
    console.log(remotes.length ? `${path} has "remotes" more than once; fix it by hand.` : `No top-level "remotes" in ${path}; nothing to migrate.`);
    process.exit(remotes.length ? 1 : 0);
  }
  const [{ start, end }] = remotes;
  const temp = `${path}.migrate-${process.pid}`;
  fs.writeFileSync(temp, text.slice(0, start) + "\"machines\"" + text.slice(end), { mode: fs.statSync(path).mode });
  fs.renameSync(temp, path);
  console.log(`Renamed "remotes" to "machines" in ${path}.`);
' "$settings"
