# axome-cli

Fullscreen terminal client and one-shot CLI for [axo](https://git.ryot.foo/toph/axo) and [Axome](../../README.md).

`axome-cli` opens an iroh connection to the Axome service on this machine and renders an alternate-screen TUI built with `ratatui` and `crossterm`. It shares desktop Axome's configuration, credentials, sessions, model roles, extensions, memory, and Nix environment detection.

Unlike the desktop and web app, the CLI can’t select another [machine](../../README.md#allow-other-machines-to-connect), even if it’s paired or on a shared list. `-C` takes a local directory. To work on another computer, SSH into it and run `axome-cli` there.

Install the matching `axome-server` package too. The first client starts `axome-server.service` through your systemd user manager. Without a unit, run `axome-server serve` in another terminal first. Quitting the TUI detaches without stopping chats. Opening a chat as your main conversation immediately marks it seen, including a chat you resume after it finished. Completions while it stays open count as seen too. Inspecting a child or running in print mode doesn’t acknowledge it. Marking the open chat Done, here or from another client, starts a new chat. Inline `!` / `!!` commands run in the CLI itself, using the folder environment from the service. In print mode, Ctrl+C or a broken output pipe stops the submitted turn; an unavailable or incompatible service reports the error on stderr and exits with code 2. See [The Axome service](../../README.md#the-axome-service) and the [upgrade note](../../README.md#upgrade-note).

## Install

### Nix

With flakes enabled, start the service if needed, then run the client in another terminal:

```sh
nix run github:tophc7/Axome#axome-server -- serve
nix run github:tophc7/Axome#axome-cli
```

For a persistent install, use Home Manager below or install both `packages.<system>.axome-cli` and `packages.<system>.axome-server` and make the server’s user unit available.

### Home Manager

`homeManagerModules.axome` installs the on-demand service by default with either client. Set `programs.axome.service.startAtLogin = true` to start it at login.

```nix
# Desktop + CLI
programs.axome = {
  cli.enable = true;
};

# CLI-only (headless / SSH host, no desktop app)
programs.axome = {
  package = null;
  cli.enable = true;
};
```

### Linux packages (GitHub Releases)

Prebuilt `x86_64` (`amd64`) and `aarch64` (`arm64`) packages are attached to each [GitHub Release](https://github.com/TophC7/Axome/releases/latest):

Download the matching `axome-cli` and `axome-server` files from the same release.

- **Debian / Ubuntu:** `sudo apt install ./axome-{cli,server}_*_$(dpkg --print-architecture).deb`
- **Fedora:** `sudo dnf install ./axome-{cli,server}-*-1.$(uname -m).rpm`
- **Portable tarballs (including Arch):**

```sh
for name in axome-server axome-cli; do
  tar -xf "$name"-*-linux-$(uname -m).tar.gz
  PREFIX="$HOME/.local" "$name"-*-linux-$(uname -m)/install.sh
done
systemctl --user daemon-reload
```

### From source

Inside the repo’s `nix develop` shell, run `cargo run -p axome-server -- serve` if needed, then in another dev shell:

```sh
cargo run -p axome-cli
```

## Usage

```sh
axome-cli [OPTIONS] [PROMPT]
```

Running `axome-cli` in a terminal opens the fullscreen TUI in the current directory. Passing `-p` / `--print`, `--json`, or piping stdin/stdout runs in one-shot print mode instead. A print-mode turn that ends with a result awaiting review (for example in `--mode plan`) exits with an error, since nothing is saved until the review is accepted; open the session in the TUI or desktop app to accept it. Review actions in the TUI, like the desktop's, wait while a turn runs; **Dismiss** stays available.

In either mode, `--resume` takes priority over `--continue`. The latter waits up to three seconds for a scan of this folder or the whole machine, then chooses the newest non-Done chat from the available index. A refresh of an unrelated folder doesn’t hold it up.

### Options

| Flag | Description |
| --- | --- |
| `-p, --print <PROMPT>` | Run a single prompt in non-interactive print mode |
| `-C, --dir <DIR>` | Working directory for the session (defaults to current directory) |
| `-r, --resume <SESSION_ID>` | Resume a chat by session ID, reopening it if Done |
| `-c, --continue` | Continue the most recent chat in the folder that is not Done |
| `--new` | Start a fresh session in interactive mode |
| `-m, --model <SELECTOR>` | Model selector (`provider/id` or role such as `@work`) |
| `--effort <LEVEL>` | Reasoning effort: `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max` |
| `--tier <TIER>` | Service tier: `standard`, `flex`, `fast`, `ultrafast` |
| `--mode <MODE>` | Initial mode (for example `plan`, `research`) |
| `--persona <NAME>` | Root persona name (or `default`) |
| `--json` | Emit structured JSONL events in print mode |
| `--config-dir <DIR>` | Directory for CLI presentation preferences (`cli.json`) only |

### Examples

```sh
# Start an interactive chat in the current repo
axome-cli

# Continue the most recent chat in another repo
axome-cli -C /path/to/repo -c

# One-shot print mode with piped input
git diff | axome-cli -p "Summarize these changes"

# Machine-readable JSONL event stream
axome-cli -p "List the workspace crates" --json
```

## Features

- **Fullscreen scrollable transcript:** Alternate-screen layout with internal scrolling, Markdown rendering (`pulldown-cmark` + `syntect`), ASCII/Unicode Mermaid diagrams (`mmdflux`), live step folding with a rolling 5-line output tail on active tools, clickable code-block copy (OSC 52), inline `ask` prompts, plan and result reviews, and collapsible changed-file summaries directly under `Worked for`.
- **Session tree and branching:** Bottom-anchored session tree (`Esc Esc` or `Ctrl+T`) with search, filters, branch switching, and forking. Navigating up into the transcript lets you copy (`y`), toggle files (`f`), or edit and branch from an earlier user message.
- **Multi-line composer:** Slash-command and argument autocomplete (`/resume`, `/theme`, `/mode`, plus session commands, modes, and skills), `@` fuzzy file mentions, `#` folder note mentions (`note://`), clipboard image paste (`Alt+V`) and image drop with inline thumbnail cards, inline `!cmd` / `!!cmd` Nix shell escape, paste folding, `axo-predict` ghost text, external `$VISUAL`/`$EDITOR` editing (`Alt+G`), mid-turn steering (`Enter`), and follow-up queuing (`Alt+Enter`).
- **Inline terminal images:** Renders composer thumbnails, sent user image attachments, and tool-result images (`read`, screenshots) inline via Kitty Graphics Protocol Unicode placeholders (`U=1`, supported by Ghostty, Kitty, Rio, and tmux passthrough), with an `Inline images` toggle in Settings (`Alt+,`) and Command Palette (`Ctrl+P`).
- **Resizable inspector drawer (`Ctrl+D`):** Session/Context/Usage, Subagents & Teams, Background Jobs, Session Files and diffs, Toolbox, Notes (jot, archive, insert `note://`), Plan, Memory, and folder Nix environment selection.
- **Dual themes:** Switch live between `Axome` (desktop Axome warm tokens over a transparent terminal canvas) and `Terminal` (strict 16-color ANSI following your terminal palette) via `/theme`. Preference is saved to `~/.config/axome/cli.json`.

## Keyboard and mouse shortcuts

Press `F1` inside `axome-cli` for the built-in reference, or `Ctrl+P` for the Command Palette.

| Shortcut | Action |
| --- | --- |
| `Esc Esc` / `Ctrl+T` | Open Session Tree |
| `Ctrl+P` / `Alt+,` | Command Palette / Settings & Model Roles |
| `/resume` / `Ctrl+S` | Switch chats (`Tab` for All Chats, `Alt+P` to pin, `Alt+A` for Done). Search `is:done` and reopen with `Enter` before pinning, or `path:` to filter by folder. |
| `Ctrl+M` / `Ctrl+L` | Models & Roles / Providers & Accounts |
| `Ctrl+D` / `Left` `Right` / `Tab` | Toggle inspector panel / switch top tabs / sub-tabs |
| Drag seam / `<` `>` / `m` | Resize or expand inspector panel |
| `Enter` / `Shift+Enter` | Send or steer / insert newline |
| `Alt+Enter` / `Alt+G` | Queue follow-up (or send queued) / edit draft in `$EDITOR` |
| `Alt+C` / `Alt+V` | Copy last reply via OSC 52 / paste clipboard image |
| `!cmd` / `!!cmd` | Run local shell command in Nix env / run and attach output |
| `@` / `#` | Fuzzy file mentions / folder note mentions (`note://`) |
| `Ctrl+Backspace` / `Ctrl+Delete` | Delete word backward / forward |
| `Ctrl+Left` `Right` / `Ctrl+A` `E` | Word jump / line start and end |
| `Ctrl+U` / `K` / `Z` / `Y` | Kill to line start / end / undo / redo |
| Mouse wheel / `PgUp` / `PgDn` | Scroll transcript |
| `Alt+Up` / `[` `]` / `Alt+O` | Navigate turns / switch branches / cycle folds |
| `Alt+T` / `Alt+A` / `Alt+R` | Cycle effort / focus `ask` / focus review |
| `Esc` / `Ctrl+Q` | Back out or abort running turn / quit |

In **Providers & Accounts** (`Ctrl+L`), each row shows the provider's name and id, its status or credential problem, credential source, how many of its models are shown out of the total, whether it is blocked (naming the extension when an extension blocks it), and only the actions it allows now; the sheet header lists the selected row's keys. The sheet lists at most ten providers around the selection, fewer when the terminal is short, and uses the remaining lines for cached subscription usage. `Enter` logs in when the provider allows it, otherwise opens the API key prompt; `k` sets a key on a provider that offers both; `d` removes a stored key or logs out (which can also sign out a linked account). Credential keys act only on a visible row; `Esc`, the arrow keys and `r` work regardless. Actions on a provider an extension of the current folder contributes apply to that folder; all others apply to the host. `r` (and **Refresh Subscription Usage** in the command palette) asks every usage-reporting provider on the host for a fresh report, whichever row is selected, then rereads the cached usage; if the refresh request fails, some providers fail (named by id), or the cache cannot be read, an error toast says so. The usage shown changes only when the cache read succeeds. Only `r` confirms success. The terminal client does not block or allow models; do that in the desktop or web app's **Settings → Providers** or in `axo.modelPolicy`. A chat on a blocked model shows the blocked error as a failed turn.

## Storage and configuration

The service uses these XDG paths by default:

- **Config:** `~/.config/axome/` (`settings.jsonc`, `models.jsonc`, `axo/`, plus `cli.json` for CLI theme preference)
- **Data:** `~/.local/share/axome/` (`server.db`, `axo/auth.json`, `axo/sessions/`, `memory/`, `predict/`)
- **Cache:** `~/.cache/axome/`
