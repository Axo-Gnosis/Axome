# Axome <img src="src-tauri/icons/icon.svg" width="36" height="36" align="top" alt="" />

**A chat-first Linux desktop workspace for coding agents.**

Chat with native [axo](https://git.ryot.foo/toph/axo) agents alongside a file editor, Git diffs, per-folder notes, and plain terminals for shells and tasks, so you can follow the work and review changes without bouncing between separate apps.

Every chat has a location: a machine and a folder. The left sidebar brings chats from all connected machines into one inbox. Switch chats without interrupting work; each folder keeps its own split tabs beside the chat.

Axome is a passion project in active development, built around a simple idea: put native agent chats at the center, with the editor, diffs, notes, and terminals right beside them.

![Axome in action: switching tabs, editing files, reviewing diffs, and launching agents](docs/readme/tab-driven-workflow.webp)

## Try it

With [Nix](https://nixos.org/) and flakes enabled, start the [Axome service](#the-axome-service) if it isn't already running, then launch the desktop in another terminal:

```sh
nix run github:tophc7/Axome#axome-server -- serve
nix run github:tophc7/Axome
```

Configure a model provider or sign in to a subscription account under **Settings → Providers** to start chatting with Axo; you can also open plain terminals using your login shell or run folder tasks.

<details>
<summary>Install on Debian, Fedora, Arch, or any Linux</summary>

Every release has three packages; install only the ones you want, all from the same release:

- **`axome-server`** (required): the service that runs chats, terminals and tasks. Install it alone for a machine you only reach from other computers or the browser.
- **`axome`**: the desktop app. Needs `axome-server`.
- **`axome-cli`**: the [terminal client](#terminal-client). Needs `axome-server`.

The service needs no setup: each package installs a systemd user unit, and the first desktop or CLI client starts it. To keep it running without a client, see [The Axome service](#the-axome-service). The desktop uses your distribution’s GTK, WebKitGTK, and graphics drivers.

### Debian

Download the `.deb` files you want for your architecture from [GitHub Releases](https://github.com/TophC7/Axome/releases/latest) into one directory, then install them together, for example the desktop:

```sh
sudo apt install ./axome_*_$(dpkg --print-architecture).deb ./axome-server_*_$(dpkg --print-architecture).deb
```

Available for Debian 13+ and Ubuntu 24.04+ on `amd64` and `arm64`. To update, install a newer release with the same command.

### Fedora

Download the `.rpm` files you want for your architecture from [GitHub Releases](https://github.com/TophC7/Axome/releases/latest), then install them together, for example the desktop:

```sh
sudo dnf install ./axome-[0-9]*-1.$(uname -m).rpm ./axome-server-*-1.$(uname -m).rpm
```

Supports Fedora 40+ on `x86_64` and `aarch64`. To update, install a newer release with the same command.

### Arch

Download `axome-bin-<commit>.tar.gz` from [GitHub Releases](https://github.com/TophC7/Axome/releases/latest) into an empty directory. It builds `axome-server-bin`, `axome-bin` (desktop) and `axome-cli-bin`; install the ones you want:

```sh
sudo pacman -S --needed base-devel
tar -xf axome-bin-*.tar.gz
makepkg -s
sudo pacman -U axome-server-bin-*.pkg.tar.zst axome-bin-*.pkg.tar.zst
```

Supports `x86_64` and `aarch64`.

### Other distributions

`axome-server` and `axome-cli` also come as portable `.tar.gz` bundles for `x86_64` and `aarch64` (glibc 2.39 or newer; install `git`, `ca-certificates` and `libatomic`). Unpack one and run `./install.sh`: as root it installs under `/usr/local` for every user, otherwise set `PREFIX=$HOME/.local` to install for yourself. Rerun it from a newer bundle to update.

</details>

### Terminal client

`axome-cli` is a fullscreen terminal client and one-shot CLI. It connects only to this computer’s service, sharing the desktop’s settings, providers and sessions. Quitting the TUI leaves chats running. With the service running as above:

```sh
nix run github:tophc7/Axome#axome-cli
```

Release packages: install `axome-cli` with `axome-server` from the same release, with or without the desktop (see the install section above).

`Ctrl+S` or `/resume` lists chats in the current folder (`-C` to choose another). Press `Tab` for **All Chats** on this machine. Filter by `path:`, or mark Done with `Alt+A`. Done chats are hidden unless you search `is:done`; `Enter` reopens one. Opening a chat in the TUI marks it seen; print mode doesn’t. `--continue` picks the newest chat in the folder that isn’t Done.

In the CLI, `Ctrl+L` opens **Providers & Accounts**: up to ten providers fill the space available, with cached subscription usage below them. `Enter` logs in (or enters a key when login is not offered), `k` enters a key on a provider that also logs in, and `d` removes or logs out; the sheet header shows only the selected row's allowed keys. Each row shows how many of its models are shown and whether it is blocked; blocking is changed in the desktop or web app's **Settings → Providers**. `r` refreshes usage for every provider on the host, whichever row is selected, and an error toast names any provider that failed. See [src-crates/axome-cli/README.md](src-crates/axome-cli/README.md) for flags, shortcuts, and Home Manager setup.

## The Axome service

`axome-server` runs chats, background jobs, shells, tasks and language servers, and manages files, settings, credentials and the database. Only one instance can run per data directory. Closing every client leaves work running **while the service is running**. Logging out may stop a user service.

If the service isn’t running, the first desktop or CLI client runs `systemctl --user start axome-server.service`. Without a user unit, run `axome-server serve` yourself. The desktop shows a reconnect screen if it loses the connection; use **Retry** after fixing the problem. Open windows don't restart a service that stopped; **Retry** starts it again.

```sh
systemctl --user enable axome-server.service   # start at login instead of on first use
systemctl --user restart axome-server.service
systemctl --user stop axome-server.service
journalctl --user -u axome-server
```

On a server-only machine nothing starts the service on demand, and a user service stops when you log out. As the user who should own the service, keep it running without a login session:

```sh
sudo loginctl enable-linger "$USER"
systemctl --user enable --now axome-server.service
```

Then set up [network access](#network-access) or the [browser interface](#work-on-other-machines-or-in-the-browser). With no desktop panel, the tray stays off on its own.

The service shows a tray icon where the desktop panel supports it, even after you close the last window. **Open Axome** (`axome --show`) raises the most recently focused window or opens one if needed. Some panels do this on click; others show the menu. **New Window** opens another window. To hide the icon, set `"tray": false` in `~/.config/axome/server.jsonc` and restart the service. The NixOS system service always runs without a tray.

**Stopping or restarting interrupts work for all clients of this service.** The tray’s **Quit Axome** stops the service. If chats are busy, terminals are running or the count is unknown, confirm with **Stop work and quit**. The desktop command palette’s **Stop Axome Service** also works for a manually started service. For a systemd user service, use **Restart Service** in the tray or **Restart Axome Service** in the palette.

After **Quit** or **Stop**, the desktop exits only if every window is ready. Check each window for prompts about unsaved files or unsent chat work. If you cancel, a window doesn’t respond or a layout can’t be saved, all windows and their buffers stay open. **The service is already stopped.** Choose **Retry** to reconnect; the desktop won’t restart it automatically.

With the flake’s `homeManagerModules.axome`, set `programs.axome.enable = true`. `programs.axome.desktop.enable` defaults to `true`, and `programs.axome.service.enable` defaults to `true` with the desktop or CLI unless NixOS already runs `services.axome-server` for that user. Set `programs.axome.service.startAtLogin = true` for login startup (default `false`); `programs.axome.service.package` selects the server package (default: the flake’s `axome-server`). Both `services.axome-server` and `programs.axome.service` default to `restartOnSwitch = false` so switching generations never interrupts active chats or terminals; restart when ready to use an updated service. With standalone Home Manager, disable the user unit yourself if a system unit already serves that account.

### Network access

The service uses two separate iroh endpoints:

- **Local:** the desktop and CLI find a temporary loopback port through `service.json`. Only the local client key is accepted there. This connection never uses relays.
- **Other machines:** by default, Axome opens this endpoint only when you connect out, on temporary ports. Turn on **Allow other machines to connect** to accept incoming connections too. Even a connection from this computer to that endpoint needs the same authorization as any other machine.

In the desktop’s **Settings → Machines → This computer**, the network and coordinator switches and relay changes apply immediately. Switching network access on or off briefly disconnects this computer’s links to other machines. Outgoing connections normally reconnect in about a second. Local chats, terminals and files stay open. Turning on **Keep my machine list on this computer** also turns on network access. Turn off the coordinator first to disable network access; disabling the coordinator alone leaves access on.

For a headless service, edit `~/.config/axome/server.jsonc`. Set `listen`, `advertiseAddress` and `portMapping` in the file, not the app. Restart after hand edits. These are the defaults:

```json
{
  "network": false,
  "listen": "0.0.0.0:7420",
  "coordinator": false,
  "relays": [],
  "portMapping": false
}
```

- `network` controls incoming access; `listen` selects the UDP address when it’s on. A coordinator requires `network: true`. `axome-server serve --listen ADDR` overrides both `network` and `listen` for that run and disables the network switch.
- `portMapping: true` asks the router to forward a port via UPnP, PCP or NAT-PMP. For a manually forwarded port, set e.g. `"advertiseAddress": "workstation.example.org:17420"`. This adds a hint to pairing links and shared lists alongside addresses from your network interfaces. Use `host:port` with port 1–65535; bracket IPv6 addresses and don’t use link-local IPv6. Invalid addresses prevent startup.

### Reaching another network

Two machines need a reachable address or a relay they both use. Axome ships no relay and uses no public lookup service. Any iroh relay 1.x works. On a LAN or VPN, you may not need one. For computers behind home routers, add the same relay on both, or [share it with a machine list](#share-a-machine-list).

Axome tries direct addresses and relays together. A connection can start **Relayed**, then switch to **Direct** when the machines find a working UDP path. Check the badge in **Settings → Machines**. If no direct path works, the relay carries the encrypted traffic. It can see which IDs communicate and how many bytes they send, not the contents. A relay outage doesn’t interrupt a direct connection. New connections can still use another relay or a reachable address; a connection that depends entirely on the failed relay can lose its path.

In **Relays**, enter the URL and optionally a token and QUIC port, then choose **Add relay**. Axome checks the HTTPS certificate. If it’s not publicly trusted, compare the displayed hash with the one from the relay operator before choosing **Trust and add**. If a self-signed certificate changes, verify the new hash and remove and re-add the relay. **Connected**, **Standby** and **Error** describe the relay, not the path to any one machine.

In `server.jsonc`, each entry in `relays` needs a unique `url` after normalization. A `pin` trusts that certificate only for its relay’s host (relays on the same host share their pins); it doesn’t disable public certificate trust. Prefer `https://host[:port]`. `quicPort` is the relay’s UDP address discovery port (default 7842), not the HTTPS port. Plain `http://` has no certificate, skips discovery and ignores `quicPort`; don’t send secrets over HTTP. The app stores an optional bearer `token` inline. In the file you can use an absolute `tokenFile` path instead, never both.

#### Example: a self-signed relay

On a host both machines can reach, install upstream [iroh-relay](https://github.com/n0-computer/iroh/tree/main/iroh-relay) 1.x. In a private directory, generate a certificate, print its pin and generate a shared token:

```sh
openssl req -x509 -newkey rsa:2048 -nodes -days 365 -subj /CN=relay -keyout relay.key -out relay.crt
openssl x509 -in relay.crt -outform der | sha256sum
openssl rand -hex 32
```

Save this as `relay.toml` beside the files, replacing the token with the last command’s output:

```toml
http_bind_addr = "127.0.0.1:8080"
enable_quic_addr_discovery = true
access.shared_token = ["<shared token>"]

[tls]
https_bind_addr = "0.0.0.0:8443"
quic_bind_addr = "0.0.0.0:7842"
cert_mode = "Manual"
manual_cert_path = "relay.crt"
manual_key_path = "relay.key"
```

Run `iroh-relay --config-path relay.toml` there and allow TCP 8443 and UDP 7842 through the relay host’s firewall. On each Axome machine, add the relay in the app or put this in `server.jsonc` and restart. Substitute the host’s actual IP, the 64 hex digits from `sha256sum` and the same token:

```json
{
  "relays": [{
    "url": "https://192.0.2.10:8443",
    "pin": "<SHA-256 of relay.crt in DER form>",
    "token": "<shared token>"
  }]
}
```

### Upgrade note

**Update every machine together**, including desktops, CLIs and services. Old and new versions both say `axome/2` but cannot connect to each other. A mismatched client and service fail without a clear message; after upgrading, restart the service. Finish running work, close clients and stop the services first.

**Before starting an upgraded coordinator**, check every ID in `~/.local/share/axome/members.json` against devices you trust, especially after a failed removal. The roster itself now grants access, even with coordinator mode switched off. Back up the file and resolve stale entries before allowing connections. Axome won’t reconcile it against `authorized_keys` for you. Existing iroh members keep their `membership.json`; the next sync adds any outgoing-only members missing from the cache.

**Upgrading to the chat inbox:** remove `window.homeFolder` from `settings.jsonc` before starting the service. It is now rejected as an unknown setting. To choose where chats run by default, set `axo.homeFolder` instead. Chat history stays intact. Chats are no longer pinned individually (only Done and unseen marks remain); projects are pinned as a whole.

**Upgrading to the `machines` settings key:** paired machines in `settings.jsonc` now live under `machines` instead of `remotes`. An old `remotes` key is rejected as an unknown setting (the service log warns about it) and the machines in it are not dialed until you rename it. Run `.axome/scripts/migrate-remotes-key.fish [path to settings.jsonc]` on each machine; it renames only that key and keeps comments. Home Manager users rename `settings.remotes.*` to `settings.machines.*` in their configuration instead, since the generated file is replaced on activation.

**No going back after this version:** its first start upgrades `server.db` in the data directory (`~/.local/share/axome/`). Don’t start an older build against that directory afterwards: it can’t read the upgraded database, moves it aside and starts fresh, without pins, Done marks or other saved state.

**Upgrading from certificate-based pairing:** Machine IDs are now public keys, not certificate fingerprints. Pairings aren’t migrated. On each machine, back up the following files before changing them:

1. In `~/.config/axome/`, remove the paired machines from `settings.jsonc` (the `machines` section; older versions called it `remotes`) and delete Axome’s `authorized_keys` if present. In `~/.local/share/axome/`, delete `members.json` and `membership.json` if present. A machine that still holds a pre-iroh `membership.json` must delete it before starting: the service refuses to start with a membership file it cannot read.
2. In `server.jsonc`, set `"network": true` on machines that accept connections, including coordinators. Remove any old loopback-only `listen` value to use the new default. For Nix-managed machines, [update the declarations](#declaring-machines-with-nix) with the new IDs instead of editing generated files.
3. Start the updated services and [pair again](#allow-other-machines-to-connect) or rejoin your list. Saved locations on other machines (`axome://<old id>/…`) no longer resolve. Reopen those folders and files under the new IDs.

## Why I built Axome

I've always liked VS Code's straightforward workflow. I was much less happy with it's use of Electron, especially on Wayland, and wanted something that felt familiar without relying on it.

As coding agents became part of my daily work, I found I really only needed a file tree, Git diffs, an editor, and a terminal. I wasn't using any of the rest of the "IDE" or its extensions anymore; but VS Code's workflow was still the only that worked for me.

Axome grew out of that: a workspace for the parts I actually use when working with agents. It's evolved into a chat-first workflow of its own, while keeping enough familiarity that VS Code users should feel at home.

## What you can do

### Start a chat

Click **AXOME** (or run **New Chat** from the command palette) to start a chat in **Space**, or click **+** on any project row in the sidebar to start one directly in that project. Each window has one movable draft. It starts at **Space** on this machine when you don't specify a project. The folder shows in the composer, beside the attach button: click it, or press `Alt+P`, and a picker opens beside it to choose each machine’s Space, a recent folder or any folder on a connected machine, then **Start Here**. The draft keeps its text when you switch chats and come back. Nothing is saved or listed until you send the first message; after that the same path moves the chat instead (see [Move a chat](#move-a-chat-to-another-location)).

A new chat greets you with a headline above the composer, your personas as cards when you have any, and a **Which Machine?** picker whenever the same project path exists on more than one machine (or for Space across connected machines). The header above the transcript carries the chat’s icon and title. Once the chat has messages, click the title to rename it (clear it to go back to the first message) and the icon to pick another: search the grid, or type any [Hugeicons](https://hugeicons.com) name. **Use Generated** returns to the icon axo chose.

If the machine is offline or forgotten, start a new chat to move the draft to local Space, or choose another reachable folder. Text, pastes and inline attachments travel with it. Within a machine, file references still point to the original files. When changing folders, Axome lists references it can’t carry over, such as folder notes. On another machine that includes all files from the old machine: moving the draft doesn’t upload them. Remove the listed references to proceed, or cancel to keep the draft where it was. The same rules apply when opening a folder, file or split moves the draft.

**Settings → Behavior → Space folder** sets the default on each machine. In that machine’s global `settings.jsonc`, use `"axo": { "homeFolder": "~/Axome" }`. The path must be absolute or start with `~/`. The service creates the folder if needed. Leave it unset for `~/Axome`.

### Projects and chats in the sidebar

The left sidebar groups chats under their projects across every machine. Projects with the same literal path merge into one group across machines, and every machine’s Space folder merges into **Space** at the top. The project name and the selected row’s edge and background share a color based on the path. If a machine disconnects, its last known rows stay visible but dimmed until it reconnects. Empty sections disappear.

- **Space** sits at the top of the sidebar as its own section for general chats and new chats started without a specific project.
- **Pinned** keeps projects you pinned as a whole at the top (sorted by name). Pins are stored on the project’s machine and shared by every window.
- **Active** lists every other project with at least one non-Done chat, running or failed terminal, or open split tab, sorted by recency.
- **Recent** lists every remaining project with nothing currently open in it. Projects whose folders no longer exist on disk are omitted from **Recent** (their chats remain searchable, and open chats stay in **Active** with the move prompt).

Each project row shows a folder icon (open when expanded with chats, closed when collapsed or empty; **Space** uses its planet icon), its name, and when terminals are active or failed, the combined terminal count across its machines (red if any unclosed terminal failed). Clicking a project opens its empty new-chat stage (clicking a chat opens that chat); middle-clicking a project collapses or expands it. Hovering reveals **Collapse/Expand** (when the project has chats) and **+** for a new chat in that project. Collapsed projects show their chat and terminal counts and stay collapsed across restarts until clicked. Right-clicking a project offers **Pin/Unpin**, **Remove from Recent** (for **Recent** projects, hiding the project from **Recent** without deleting its Done chats until reopened or new activity arrives), **Close Project** (when tabs are open), **Collapse/Expand**, **New Chat Here**, **Show Done Chats** (prefills the search bar for that project’s Done chats), and **Copy Path**. Click the folder-plus button in the sidebar header (or press `Ctrl+O`) to open any folder as a project.

Inside a project, chats waiting on you, unread, or failed float to the top. Idle chats on this machine and the default branch (`main` or `master`) take one line; chats on another machine, another branch, or actively working add a second metadata line; questions, reviews, failures, interruptions, and unread replies add a two-line preview. Viewing a chat clears unread emphasis, while questions and reviews stay visible until resolved and **Failed** / **Interrupted** stay until the next turn. Middle-clicking a chat marks an idle chat Done or stops a busy one.

One sort controls the sidebar: newest, oldest or most messages. Search matches both projects and chats (including Done chats) across title, last message, session ID, model, folder and machine. Filter with `is:needs`, `is:working`, `is:done`, `host:`, `path:`, `model:` and `when:today`, `when:week` or `when:month`. Filters on the same field are alternatives; different fields must all match. For example, `host:studio path:api is:needs is:working` finds chats needing attention or working in matching folders on studio.

**Done** closes an idle chat without deleting it. Opening it shows the transcript read-only, even if a previous run was interrupted. Send a message or choose **Reopen** to resume. A busy chat offers **Stop** instead: the sidebar stops the whole chat, including jobs and subagents, while the composer stops just the current run.

A chat always opens for reading. If it can’t be opened for work, the transcript still shows and a note above the composer says why, with **Retry**. For example, when the chat’s model is gone and no other model is configured. Only a session file that can’t be read keeps a chat from showing.

### Expand chat or expand tabs

Whenever a project has open files, diffs, or terminals in its split pane, two opposing buttons sit on either side of the split: **Expand chat** (`Ctrl+Alt+[`) at the far right of the chat title header hides the split pane so the chat fills the window (flipping to **Show tabs** when expanded), and **Expand tabs** (`Ctrl+Alt+]`) at the start of the tab bar hides the chat column so the tabbed workspace fills the window while chats keep running in the background (flipping to **Show chat** when expanded). Selecting any chat or closing the last tab brings the chat back automatically. Opening an external file starts with tabs expanded so the file takes the full width immediately. **Close Project** from a project’s context menu closes its tabs in this window, asking about unsaved files and stopping its terminals.

### Move a chat to another location

Click the folder in the composer, press `Alt+P`, right-click the chat and choose **Move…**, or run **Move Chat…** from the command palette. Pick an existing folder on this or another connected machine and choose **Move Here**. The chat is copied there, the original is marked Done, and the window shows the chat in its new place. A Done chat can move too.

If axo is working, the button reads **Stop and Move Here**: the run, its commands and its subagents are stopped and recorded as stopped before the copy, so nothing keeps running in the old folder and nothing restarts by itself in the new one. There is no whole-chat fork; to branch, use **Fork** on a message, which stays in the same folder.

**Done** and **Move** ask for permission to discard unsent work in the chat or its subagents in **this window**. That includes edited `ask` answers, not just composer drafts. Other windows’ private drafts aren’t checked. Cancel to leave the original alone without moving it. Unsent work isn’t copied. If the copy succeeds but the original changes or can’t be marked Done, keep using the copy rather than moving again. Newer edits stay in this window, even if you need to reopen the original to recover them.

A chat whose folder no longer exists, such as one from a deleted worktree, stays in the inbox and opens read-only. Its path shows struck through in red; move the chat to keep working in it.

The copy includes the full conversation, subagent histories, artifacts, scratch files and snapshots, **not the working tree**. Only root chats with a conversation can be moved, up to 1 GiB compressed. File records under the old folder point into the new one. Earlier messages stay unchanged; a notice explains a changed working directory. Opening a copy can resume a run interrupted by a crash.

### Work beside a chat

The right rail’s **Files**, **Git** and **Notes** follow the selected folder. Files, diffs, shells and tasks open as split tabs. **New Terminal** (`Ctrl+T` on desktop, or the command palette) uses the folder’s default preset. The **Machines** applet on desktop and web lists running and finished terminals by machine, even when you’re viewing another folder. Click a row to attach, or use **Close** to dismiss a finished run.

When you return to a recent folder, **Files**, **Git**, and **Notes** can show their last results while Axome refreshes them. Axome loads the Git graph and lists in the background even if the Git panel is closed. **Create Branch** and **Create Worktree** wait for current branch choices, and the `#` picker offers notes only after the notes list refreshes.

### Keep agents and repositories in reach

In native Axo chats, a reply is a list of steps. The line the agent writes before doing something is that step's title; its tool calls and thoughts sit under it as a rail of one-line rows (`Read 3 files`, `Ran make test`, …), and opening a row shows its output in a single box. The step being worked on stays open, with its full text when that is longer than a line, and folds to one row (`title · N calls`) when the next one starts. Text after the last call is the answer. A finished reply starts with `Worked for 22s · 4 steps · 12 tool calls`; clicking it folds everything before the answer, and replies before the latest one start folded. A reply the agent never narrated shows only that line, which opens straight onto the calls. Every background command gets one row per step (`CommandJobRow`) inside the step fold, and **Open in Jobs** opens **Background Jobs**. Active and finished subagents and teams stay accessible from the persistent **AgentBar** above the composer and open as **AgentChatSurface** side-chat tabs in the right split pane; the right sidebar's **Agent Board** shows live activity and the session-wide coordination feed. The end of a turn shows one line: `Stopped.` (naming jobs still running), a **Turn Failed** alert, or a note such as the output token limit.

`Alt+O` cycles through folded steps, open steps, and open thoughts/tools (including nested calls); anything past the first also opens earlier replies' work, then folds everything again, resetting individual folds. Opening calls keeps long outputs truncated; use each output's More control to reveal the remaining lines. Thoughts and tool outputs start folded.

Live chats label tools, slash commands, and model providers contributed by extensions. Extension-authored messages and posts keep their attribution when reopened. When a tool policy blocks a call, the transcript keeps it visible outside folded work and shows its recorded reason, or offers **Open Extensions** when the policy extension isn't running. Expand the call to see the original output.

Extension diagnostics appear above the transcript. If an extension's provider becomes unavailable or its runner stops, **Open Extensions** or **View Details** opens Settings on that host and folder. **Retry** only retries the extension; it never sends or replays a chat message.

A pending `ask` renders in the transcript; questions asked back to back share one card. Clicking an option, or pressing `Enter` on it, picks it and collapses the question to its answer row (click the row to change it); `Enter` also moves on to the next unanswered question, then to **Send answers**. `Space` selects without collapsing (and ticks options in pick-any questions), `←`/`→` step numbers, typing on a highlighted text question edits it, `Ctrl+Enter` sends, and `Alt+D` dismisses the questions; axo continues with its own judgement. `Alt+A` or **Jump to questions** moves the keyboard to the first open question; typing in the composer instead steers, answering in your own words.

Each dot on the right edge of a chat is a turn: hover it for a preview, click it to go there. Past 30 turns, dots away from where you are fold into pills of ten. Hover a pill to see its ten prompts; click it to jump to the first and open it back into dots.

The keyboard moves through the transcript the way the turn dots on the right do: `↑`/`↓` step between turns and, inside open questions or reviews, between their items; tool calls are not stops. `↑` from the start of the composer (or `Alt+↑` from anywhere) enters the transcript, and `Esc` steps back out to the turn, then to the composer. Every chat key, navigation included, is rebindable in **Settings → Keyboard Shortcuts** under **Chat**, **Chat Input** and **Chat Navigation**.

Assistant messages render fenced code blocks in framed cards with language headers, syntax highlighting, word-wrap and copy controls, scrollable height with a full-height toggle when long, and a **Preview / Raw** toggle for `markdown` blocks (up to 3 nested preview levels). Compaction and other host work render as a collapsible horizontal rule at the point they happened (after the footer when they end a finished turn), labelled like `Compacted · before → after`, expanding via click or `Alt+O` into the same scrollable/full-expand markdown card. Memory captures and live maintenance show in the same kind of rule. Tool output lists each recorded file access and shows saved diffs when available, even if the call did not finish. A `bash` row shows `N files changed` and line totals when the command created, changed or deleted files. A finished turn that changed files (including `local://` session files) shows a collapsible **N files changed** card with net `+A −D` counts. The card counts everything the turn caused: file tools, commands, background commands it started, subagents and team members. Each file carries `A`, `M` or `D`, and a file that ends the turn as it began is left out. Rows are marked `cmd` when a command made the change, `unfinished call` when the edit or command was cut short (a command that exits non-zero is not), and `binary`, `>4 MiB` or `no diff` when there is nothing to show; `no diff` means a command changed a file whose earlier version was not saved. **Review** or clicking a file opens a diff stack backed by `axo`'s content-addressed snapshots, independent of `git status`; a row with nothing to diff opens the file instead. The card appears once the chat's changes have loaded, shortly after the chat opens.

Images in a reply render inline from a project path, a session URL such as `local://shot.png` (both on every client), or an absolute path or `file://` URL (folders on the local desktop only). They are capped in height; click one to open the file.

While a turn runs, its working line shows three animated dots and a theme-colored wave over the elapsed time. The line sits under the steps and names the step in progress (`Working for 12s · step 3`). **Stop** sits at the far right of that line with a red icon, outside the input box and without a keyboard hint; reduced-motion settings keep the indicator static. In a child transcript, `Esc` stops that child, not the parent chat.

The Axo chat composer works like a chat app's:

- **Send & Queue Controls:** you can keep typing and attaching files while the chat connects or compacts. Send becomes available again afterwards. One button sends when idle and becomes **Steer** during a turn (including settling pending `ask` questions when a steer arrives). Hold `Alt` to switch it to **Follow-up**, queuing your message after the current turn; releasing `Alt` restores Steer. `Enter` uses Send or Steer, `Shift+Enter` inserts a newline, and `Alt+Enter` queues a follow-up while running. Queued messages appear in a collapsible **Queued Messages** card above the composer (in both main chats and the subagent inspector) with per-row **Promote to steer / Interrupt & send now** (`→`), **Edit** (prepends back into the composer above your draft), and **Cancel** actions; messages held when a run stops or fails stay visible until resumed or withdrawn.
- **Commands:** type `/` for the session's **Commands** (built-ins and registered handlers), **Modes** and **Skills**. Built-in arguments are highlighted and checked as you type; arguments with fixed values (modes, models, true/false) list them at the caret. Registered commands take free text without attachments. They preserve internal spacing, quotes and newlines, and keep the draft if the handler fails. Commands that need an idle session are disabled while a turn runs.
- **Modes:** `/<mode> text` enters the mode and sends the rest of the message, chips and attachments included. The **Session** panel shows the mode and lets you switch or leave it. Entering or leaving a mode during a turn takes effect at the next model request; until then a bar above the composer names the pending change.
- **Personas:** when you have personas (agents with `runAs: root` or `any`), a new chat offers them as cards, and the **Session** panel or `/persona <name>` switches between them and **Default** later. A persona replaces the agent's instructions and tool set and may switch the model; harness rules stay in place.
- **Keywords:** enabled keywords are highlighted in the composer as you type, using axo's own matching, so the highlight shows what will fire. A keyword that fired is underlined inside the sent message, with a hover naming it and its definition; a fired keyword whose word can no longer be located shows as a chip under the message instead. Fired keywords are recorded in the session journal, so the marks are still there after reopening the chat.
- **Setup in the footer:** changing persona, mode, model, effort or tier writes nothing into the transcript. Each answer's footer names the persona and mode it ran under next to model and effort, brightening what changed since the previous answer (`reviewer → Default` when it changed partway through). While a persona, mode, model, effort or tier change has not reached the model yet, a bar above the composer says what the next message (or, during a turn, the next step) will use. During a turn it lists only what the running request does not use yet, and empties once the turn reaches its next request. Between turns it lists what differs from the last answer, including changes the session made itself, such as a mode that ended when its plan was accepted. A provider serving a slower tier than the one picked is not listed as a change. **Cancel** puts those values back, during a turn or between turns.
- **Mentions:** type `@` to mention a file or directory in the chat’s folder as a chip; start with `../`, `/`, or `~/` to mention anything else on the chat's machine, and press `Tab` on a folder to list its contents. The paperclip opens the folder picker to attach any file or folder there: **Attach** on a file, **Attach Folder** on a folder (to attach the folder you are in, go back one level, where it stays selected). You can also drop files onto the composer. Files axo's machine can see, including drops, are referenced by path rather than copied. Pastes, and local files dropped on a remote chat, are copied into the session (up to 20 MiB per message). Pastes over 20 lines or 2,000 characters collapse into a chip. Backspace, Delete or a click on a file chip turns it back into `@path` with the path selected and the picker open: type to search again, or press Enter to keep it.
- **Text view:** `Alt+G` turns the main chat's input into an editor over the message's text, and back. Files and attachments are `@path` tokens, pastes are folded regions you can unfold and edit, and markdown and fenced code are highlighted. `@` completes paths; a path that names nothing is underlined and sent as plain text; `Ctrl+click` opens a file. `Enter` is a newline, `Ctrl+Enter` sends or steers, `Alt+Enter` queues a follow-up, and `Esc` only closes the editor's popups. Backspace, Delete or a click on a paste chip opens the text view on that paste. Back in the chat input, one Undo reverts the whole text-view session.
- **Predictive text:** as you type, ghost text suggests the rest of the word, learned from the prompts you send (typed text only, never pastes or files). Global settings, `predict` section: `enabled` (on by default), `model` adds a small language model (a 145 MB download, runs on the CPU) for better completions and next-word suggestions, and `nextWords` (0–2, default 1) sets how many words it may suggest past the current one. What it learns stays on this machine in `~/.local/share/axome/predict`; models live under `~/.local/share/axome/models`.
- **Fork:** start a new chat from a user message or a completed reply, even while the original chat runs or compacts. The original keeps going. Edit and branch switching wait until the chat is idle.
- **Chips everywhere:** chips look the same in replayed, reopened, and forked chats.
- **Links:** session links (`local://`, `out://`, `artifact://`, `skill://`, `memory://`, `doc://`, `note://`) open from that chat's own session, even when the chat isn't loaded (`artifact://<id>` opens **Settings → Sharing** directly on that artifact's detail view; `artifact://<id>/<path>` opens that cached file read-only). Session URLs written bare in a reply and paths in backticks, such as `` `src/app.ts:42` ``, are clickable too. `http://localhost` / `127.0.0.1` / `[::1]` links in replies and `browser` tool block links open directly in Axome's built-in Browser tab.
- **Keys:** a chip sits in the text like one character: the caret steps over it, `Backspace` deletes an attachment chip whole (file and paste chips open for editing, above), and it selects, copies, and pastes with the text around it. `Esc` closes a list first, then stops the run.

Each window keeps up to eight chat views attached. Older views detach without stopping work. Switching away from a cached chat keeps its reading position, expanded tool diffs and nested calls, and each code block’s wrap and preview settings. If you left the chat at the bottom, returning follows new output; if you scrolled up to read, returning keeps your place. The workspace, not each chat, remembers which right-rail panel you selected. The rail offers these panels for the current chat:

- **Agent Board & Subagents:** the persistent **AgentBar** above the composer tracks solo subagents and team groups (disappearing when none exist) and opens any child transcript as a side-chat tab (**AgentChatSurface**) in the right split pane, keeping children out of the left sidebar. The right-sidebar **Agent Board** is anchored to the root chat with an active-agent strip, feed filters, a chronological session-wide coordination feed backed by `coordination.jsonl` (read-only on Done and missing-folder chats without reopening closed roots), and a composer using `!` target mentions to address active agents or teams.
- **Background Jobs:** streams live output (capped at a 128 KB tail with an **Open Full Output** `out://` link and **Stop** control while running) and reads the saved output after reopen, with stderr shown in red and a note when capture was incomplete. Foreground `bash` calls also offer a **Background** button while running; if you stop a turn while a background job is running or its result is waiting, a banner above the composer says so and offers **Resume**.
- **Toolbox:** **Tools** occupies the upper pane; drag the horizontal divider to resize it against the lower definitions pane, like the Git sidebar. Tools show direct, promoted and deferred exposure, current-mode restrictions, and parameters without promoting deferred tools. The lower pane switches between **Skills**, **Agents**, **Modes** and **Keywords**, with a **Diagnostics** tab when definitions failed to load. Its header follows the selected catalog. Entries show their details (model, tool limits, read-only `bash`, write scope, reviewed results, team members, `/command`-only skills, …) and open their definition file.
- **Plan:** appears while a plan mode is selected or a plan review is pending. It stays visible while its panel is open. It renders the `local://` draft live as the agent writes it, and **Edit** opens the draft in an ordinary editor tab; what you save there is what gets kept. See **Plan and research modes** below.
- **Session:** the chat's icon and title, status, start time, persona, mode and model sit above the context and usage divisions. Under **Context**, one usage meter shows how full the model's context is and when automatic compaction starts. Fixed, bounded **Context** and **Usage** divisions share the native sidebar header styling. **Conversation**, **Instructions**, and **Tools** are compact graph rows, ordered by estimated token size; click to expand into additional aligned rows for prompt sections, loaded instruction files, or declared tool definitions. Right-aligned **?** controls explain the context estimates and session usage. **Usage** always shows cumulative tokens and cost, including subagents, separately from the current window; **Root** and **Subagents** are evenly spaced subtotals whose labels align with **Cost**. The shortened session ID at the right of the Session header copies the full ID when clicked. Use `/compact` to compact manually.
- **Titles and icons:** after a new chat's first reply, one extra request on the chat's own model writes a short title and picks an icon; the icon replaces the generic chat icon on the chat's sidebar row and in the Session panel. Click the title in the Session panel to rename it (the icon stays); clear it to go back to the first message and the default icon, which also stops automatic titling for that chat. The sparkle button next to the title asks for a new title and icon at any time, replacing a name you typed. A chat you named yourself is never retitled automatically. A chat that already has replies when it is opened is not titled automatically either; use the sparkle button. While a title is being generated, the button reports that instead of asking again. Turn automatic titles off with `"generateTitles": false`.
- **Session Files:** native folder trees for the session's `local://` files and the files the chat edited or read (from axo's file records, not git). Local, Edited and Read have independent folder expansion, directory-chain compaction, and alphabetical folder-first ordering like the main file tree; folders start collapsed. **Edited** lists every file the chat net-changed, including changes made by commands, subagents and team members, each with one mark for what the chat did, like the Git sidebar: the net line change (`+297`, `-3`) when there is one, otherwise `A`, `M` or `D`. Rows also carry the same `cmd`, `unfinished call` and `no diff` marks as the turn card. Clicking an edited file opens the **Session Changes** diff at that file, with **Open in editor** in its header. **Read** lists files the chat itself only read, with their current git status. Local files show their size. Files outside the folder retain an absolute-path root.
- **Memory:** appears when the current folder has a memory bank, and stays visible while its panel is open. It shows what the chat retrieved and what memory captures saved.

While a model request is being retried after a transient provider error, the running reply shows `Retrying n/max · in Ns` with the provider's error. Compaction and other maintenance outside a turn shows as such a rule at the end of the transcript (**Compacting**, **Shaking**, **Summarizing branch**), with the same retry text in a row beneath it while retrying.

When a mode other than a plan mode submits a reviewed result, the agent's turn ends and the transcript shows the result in a card with **Accept** (ends the mode), **Request Changes** (sends your feedback as a message; the card stays until the agent submits again) and **Dismiss** (discards the result and leaves the mode). The actions wait while a turn runs. Typing in the composer is ordinary conversation and leaves the review pending. A pending review is restored from the session file when you reopen the chat; no run is resumed.

Axo chats run on [axo](https://git.ryot.foo/toph/axo), an embeddable agent-harness library, and are configured entirely by Axome; `~/.axo` is never read:

- **Providers:** **Settings → Providers** lists the providers that are set up: accounts (a login or a credential managed by another tool), providers with an API key, and providers that need no credentials. The others stay out of the list until you search; search matches provider names, ids, "via" and key environment variable names, and the names and IDs of loaded models, and shows matching providers that are not set up below the set-up ones, under **Not set up**, 20 at a time (narrow the search for more). Opening a provider found through one of its models opens its model list filtered by your search. **Add Provider** lists every provider that is not set up, to sign in or add a key. The footer counts the set-up providers, the models shown and blocked, and how many more providers search can find. Each shows its name (with its id when different), status (**Configured**, **Not configured**, or **Needs attention** with the local credential problem; a problem means Axome could not prepare the credential, not that a server refused it), and credential source (`models.jsonc`, a stored key, an environment variable, or an external account), and offers only the actions the provider allows now: **Add Key**/**Update Key**, **Log In**, and **Remove** or **Log Out**. Remove and Log Out clear stored credentials and can sign out a linked account; keys in `models.jsonc` or the environment remain in effect. Custom models and providers live in `~/.config/axome/models.jsonc`, edited as a file; a custom provider runs without a key (**Key optional**) or with one stored through **Add Key**, though an `apiKey` in `models.jsonc` takes precedence over the stored key; changes apply to open chats without reopening them, and a broken file is reported there while the last good models keep working. **Refresh Models** fetches the latest model catalog; a provider's own **Refresh** re-lists just that provider's models. Model lists in open chats and Settings update by themselves after any of these changes; a chat whose model is no longer available asks you to pick another before sending. A reply's cost reads **Total** when the provider billed every request, and **Estimated total**, from catalog prices, otherwise.
- **Blocking models and providers:** in **Settings → Providers**, each provider row has a tick for the whole provider and shows "shown / total", and clicking a row opens its detail page (`Providers / <Name>`) with credentials, usage limits (when supported), per-provider **Regex Rules**, and the full searchable model checklist; unticked or blocked models disappear from the model picker, from roles, subagents and mode, agent or keyword `model:` fields. A provider blocked as a whole reads **Blocked**, and Axome stops fetching its model list. Every model is shown unless you untick it or a regex rule hides it, so models a provider adds later appear on their own; to show only chosen models and keep later ones hidden, add an **Allow** rule.
  **Regex rules** add independent **Allow** and **Block** lists, globally under **Model Availability** (searched in `provider/model`) or per provider in `Providers / <Name>` (searched in that provider's bare model IDs, without affecting other providers). They use Rust regex syntax and match anywhere unless anchored, so they also catch IDs a provider lists later: a global `^anthropic/claude-` covers every future Claude model, a block `(preview|beta)` hides every preview, and `-202\d{5}$` hides dated snapshots. While typing, each rule shows how many known models it matches. Block rules, global or per provider, always win, even over a tick. Allow rules restrict: a model must match every non-empty allow list that applies to it, the global one and its provider's, which makes an allow list the way to keep an allowlist (`^anthropic/(claude-opus-4|claude-sonnet-4)$` shows exactly those two). Rust regex has no lookahead, so "everything but" is written as an allow rule, not a negated block. For example, with global allow `^(anthropic|openrouter)/`, global block `(preview|beta)` and OpenRouter allow `:free$`: `openrouter/x:free` and `anthropic/claude-opus-5` are shown, while `openrouter/paid` (no `:free`), every `openai/…` model (no global match) and `openrouter/beta:free` are hidden. A model a rule hides shows a disabled tick with the reason (**blocked by rule**, **filtered by allow rule**, or the other policy blocking it).
  The choice is stored in the global `axo.modelPolicy` (`{ "block": [..], "rules": { "allow": [..], "block": [..], "providers": { "<provider>": { "allow": [..], "block": [..] } } } }`). `block` holds the unticked entries exactly, `provider` or `provider/model`; `*` is an ordinary character there, so `"openrouter/*"` names only a model whose ID is literally `*`, never the whole provider. `rules` hold the regular expressions. Policy changes apply right away, including a hand edit of the file, to Settings, the model picker and open chats, without reopening anything; in a hand edit, a malformed entry is flagged in the editor and the list holding it is left out until you fix it, and a rule that is not a valid regex keeps the last working policy in effect until you fix it. A model selection (`defaultModel`, `modelRoles`, `subagents.defaultModel`, `subagents.models`) saved from Settings must name a model that is currently shown, so to use a blocked model unblock it first, then assign it. A chat already on a blocked model still opens, but sending fails with a **… is blocked** alert and an **Open Providers** button; pick another model to continue, and the work so far is kept. Settings refuses to assign a blocked model to a role, and a role whose model is blocked shows a warning on its card.
  An extension can block models too, through its manifest `modelPolicy` or `host.setModelPolicy` at runtime, with the same `allow`, `block` and per-provider `providers` lists. Its patterns are typed objects, never bare strings: `{ "block": [{ "literal": "openai/gpt-5-mini" }, { "regex": "^openrouter/.*:free$" }], "providers": { "anthropic": { "allow": [{ "regex": "^claude-(opus|sonnet)-" }] } } }` hides exactly `openai/gpt-5-mini`, every free OpenRouter model, and every Anthropic model that is not Opus or Sonnet. An extension's rules and Axome's both apply: a model must pass both, and neither can show what the other hides. That is how to block models for one folder, by enabling such an extension through `axo.projectExtensions`. Models an extension blocks are shown unticked and disabled, labeled "blocked by extension <id>".
- **Accounts & Subscriptions:** OpenAI Codex (`openai-codex`) and the Claude subscription (`anthropic-auth`) come from Axo-Extras, the [`extras/`](https://git.ryot.foo/toph/axo/src/branch/main/extras) workspace of the axo repository. Under **Settings → Providers**, use **Add Provider** (or open the provider's detail page and click **Log In**) and choose a method: Codex offers a browser login or a device code (for headless hosts); Claude offers a browser login or a copy-code login where you paste the `code#state` shown after authorizing. A browser login's callback listens on the host running Axome, so when that host is remote or the browser is on another machine, paste the final redirect URL (or choose the device-code or copy-code method) instead. Each account lists the models it offers, without API pricing. A compact **Usage** strip at the top of **Settings → Providers** shows every signed-in account's current usage windows at a glance (clicking an account opens its detail page with full breakdown and credential actions): reports arrive passively from HTTP response headers and newly opened WebSocket connections (a reply on a reused socket brings none), and **Refresh** (or opening Providers or the Subscriptions applet) asks on demand at most once every five minutes. The desktop asks only signed-in accounts without a credential problem, so a broken account is never retried by a usage check; the CLI's `r` refreshes every account on the host. Sign-in, token refresh, and requests run on the selected host; subscription accounts and API keys are separate (`anthropic-auth` and `anthropic` are two providers). Axome does not switch to `anthropic` if the service rejects a model or blocks access. An account with a credential problem shows **Needs attention** with the reason and keeps its credential actions. Accounts managed by another tool appear signed in when that tool is, with **Log In** or **Log Out** only when it allows them. **Log Out** clears the stored credential on that host and signs out a linked account where allowed; keys in `models.jsonc` or the environment remain in effect. When at least one usage-reporting account is signed in, a **Subscriptions** gauge applet appears in the left sidebar footer showing the tightest usage window across signed-in accounts (configurable via **Show the Subscriptions applet** and **Warn at** under **Settings → Appearance → Interface**, or `window.showSubscriptionsApplet` and `window.subscriptionsWarnAt` in global settings).
- **pi accounts:** Axome publishes the accounts [pi](https://github.com/badlogic/pi-mono) is signed in to as providers, through pi's own library running in a private Bun helper (the `axo-pi` crate of Axo-Extras). It is on by default: **Settings → Providers → pi → Use pi accounts** (`axo.pi.enabled`, default `true`). Each account appears as `pi-<id>` (for example `pi-openai-codex`) and reads "via pi" in the model picker and Providers. **Logins** (`axo.pi.credentials`) is `shared` by default: Axome uses the installed pi's files on that host (`PI_CODING_AGENT_DIR`, else `~/.pi/agent`), so signing in or out in either app affects both. `separate` keeps independent login files under Axome's data directory, starting empty; switching restarts the helper and copies no tokens. Do not copy login files between the two: a subscription login is a rotating refresh token, so once one copy refreshes the other is signed out. Both keys are global-only. pi needs Bun, bundled with Axome or found on `PATH`; without it the section shows why pi is not running and other providers are unaffected. Providers pi can reach only through an environment key are not published. Logins made with the pi CLI appear on their own; **Add Provider** signs in to a new pi provider from the desktop or web app alongside native accounts and API-key providers (the terminal client lists, re-signs-in and signs out pi accounts; add new ones there with `pi login`). **Refresh Models** also refreshes pi's accounts and catalogs. pi accounts report no usage limits and offer no service tiers.
- **Google Antigravity (ACP driver):** Axome integrates Google Antigravity (`agy`) as an external ACP + MCP driver through `axo-agy` in Axo-Extras. Enable it under **Settings → Providers → Antigravity** (`axo.agy.enabled`, default `false`, global-only). **Binary policy** (`axo.agy.binary`: `auto`, `systemOnly`, or `managedOnly`) defaults to `auto`, using a compatible `agy >= 1.6.1` on `PATH` or automatically downloading a managed copy from the ACP Registry when enabled; **Check for updates** updates the managed copy. **Logins** (`axo.agy.credentials`) is `shared` by default (reusing the system `agy` CLI's OS keyring and `~/.gemini/` login, so signing in or out affects both); `separate` keeps an isolated file-backed login inside Axome's data directory without touching the system `agy` CLI or OS keyring (switching restarts `agy` and copies no tokens). Antigravity appears as a standard provider row badged **ACP**, with unified **Log In** / **Log Out** (using `agy login --no-browser` and `agy logout`), quota bars in the **Usage** strip, and full `axo.modelPolicy` checkboxes and regex rules. Picking a model on another backend, or entering a mode or keyword whose `model:` is on one, switches the chat's execution backend in place (keeping the same chat): `agy -> Native` replays the full conversation natively, and `Native -> agy` seeds a fresh driver session with a summary or recent messages plus the earlier transcript at `local://switch-history.md` (tool output is truncated). Accepting a plan made on another backend returns to the model the chat came from in place. Mid-transcript forking uses native per-turn session forking when the driver supports it and falls back to a fresh seeded session (`local://fork-history.md`) otherwise; when a backend does not support forking mid-run, **Fork** waits until the turn finishes. Controls unsupported by an ACP session (`Shake` and service tier) are hidden; branch navigation (Edit / `< 1/N >` / tree) and manual **Compact** are supported. Selecting Antigravity in **Search order** (or adding `"agy"` to `axo.webSearch.providers`) opts in to Antigravity web search (never included in the default order); it uses its own fast default (`gemini-helium:low`) and only uses `axo.webSearch.groundedModel` when explicitly set to an `agy/*` selector (never inheriting `@dash`).
- **Grounded web search** uses the chat credentials for supported backends. Claude subscription is chat-only. For native grounded backends, the search model is **Settings → Tools → Grounded fallback model** (a `provider/id` or a role), else `@dash`. Antigravity search uses `gemini-helium:low` unless **Grounded fallback model** is explicitly set to an `agy/*` selector.
- **Web tools:** `web_search` and `web_fetch` are direct tools; `search_docs` is deferred (read `tool://search_docs`, run it through `call`). `web_fetch` inlines up to 14,000 characters and saves longer pages to `local://web/`; with a `focus`, Parallel returns focused excerpts inline and saves the full page there. If the page cannot be saved, the result keeps the preview and says why. **Settings → Tools → Web Search → Search order** lists the engines in the order they are tried, with **Earlier** and **Later** on each row; with no order set, the default order applies.
- **Built-in Browser & browser automation:** Axome includes a built-in **Browser** tab in the right split pane (open via Command Palette → **Open Browser**, **Preview in Browser** on any `.html` file in the editor, `localhost` links in chat, or when the agent passes `present: true`). On desktop, Browser tabs render natively in isolated child WebKitGTK webviews (separate profile storage, zero Tauri IPC access) with Back/Forward/Reload, a Dark/Light toggle, WebKit Web Inspector, real-time Console & Network error capture, automatic reload on local `.html` edits, and live DOM state preserved across tab switches. In the web client (and for remote-host `.html` files), `.html` previews render inline with automatic reload and external URLs open in a browser tab. Separately, the deferred `browser` tool drives a host-managed Chromium-based browser via Playwright (auto-detected from `PATH`, such as Helium, Chrome, Chromium, Brave, Vivaldi, or Edge, or configured under **Settings → Tools → Browser** / `axo.browser`) with a shared per-folder context (`isolated: true` for clean runs), `present: true`, viewport `resize`, `@e1` ARIA snapshots, screenshots, and token-lean Axome-styled mockups in `local://<name>.html` using `<meta name="axome-kit">` (`skill://ui-mockup`). Output from `browser` tool calls is capped at 24 KB with full unmerged text saved under `local://browser/`.
- **Model roles:** **Settings → Roles** sets the default model and maps `@default`, `@reason`, `@work`, `@dash`, `@conduct`, `@memory` (background memory capture) and your own roles to models. Unset built-in roles inherit `@default`, which is the global `axo.defaultModel`. When it’s empty, creating a chat or picking a model in one sets it. Later picks leave it alone. Model selectors can include effort and service-tier suffixes (`provider/model:xhigh:fast`, `@review:flex`, or `:fast`). `:standard` requests Standard explicitly; leaving the tier absent lets the applicable default or policy choose it. Use a concrete model for `defaultModel`, optionally with suffixes. Without an effort suffix the default effort is Medium. Remove obsolete `axo.defaultThinkingLevel` and `axo.modelRoles.default` by hand: Axome warns and ignores them on read, but they prevent saving through Settings.
- **Model options:** the composer's model button shows an effort gauge and the model, and opens one picker for model, reasoning effort and service tier. The list is on the left; the pane on the right shows the selected model's **Thinking** levels and **Tier**. Nothing changes until **Use**, `Enter` or a double-click: a click selects a model, and thinking and tier wait for it. `↑`/`↓` move in the list; from there `→` steps to Thinking and then Tier, where `↑`/`↓` pick, and `←` steps back. While you are typing a search, `←` and `→` move the text cursor; `↑`/`↓` (or a click on a row) take the keyboard to the list, and typing or a click in the search takes it back. The footer shows what **Use** will apply; in **Settings**, it shows the exact selector that will be saved. Cycle reasoning effort without opening it with `Alt+T`; use `/tier fast` (or `standard`, `flex`, `ultrafast`) to change tier from the next request. An unsupported tier falls back to Standard without losing the selected preference. **Settings → Roles → Tier after switching model** (`axo.serviceTier.onModelChange`, `reset` by default or `keep`) controls whether a model change without an explicit tier resets it. **Settings → Tools → Subagent tier** (`axo.subagents.serviceTier`, `standard` by default or `inherit`) applies when a subagent selector has no tier suffix. Each answer's footer shows the tier when it is not Standard, and **Response Details** shows each request's recorded model, effort, tier and estimated cost.
- **Agent settings:** the **Agent** pages of Settings (**Providers**, **Roles**, **Behavior**, **Tools**, **Project Access**) edit settings under `"axo"` in `~/.config/axome/settings.jsonc`. A folder's `.axome/settings.jsonc` can override permitted keys, but not global-only keys such as `project`, `homeFolder`, `homeAgentsDir`, `defaultModel`, `modelRoles`, `modelPolicy`, `serviceTier`, `cacheTtl`, `cacheWarming`, `subagents`, `extendedContext`, `browser`, `pi` or `agy`. Most changes apply to chats started or reopened afterwards; the model policy, `pi`, `agy` and the extension lists apply to the running host as soon as they are saved, hand edits included.
- **Tool and cache settings:** **Settings → Tools → Read** (`axo.read.outlineMinBytes`, default 24000; `0` returns large code files whole instead of as an outline), **Bash → Block tool-equivalent views** (`axo.bash.blockToolViews`, off), **Subagents → Context files** (`axo.subagents.contextFiles`, default `"nested"`), and **Behavior → Context** cache rows (`axo.cacheTtl.root` automatic/5m/1h, `axo.cacheTtl.child` (`5m` or `1h`, default `5m`), `axo.cacheWarming` off/streaming/idle, default idle).
- **Axo extensions:** author host packages in `~/.config/axome/axo/extensions/` or project packages in `.axome/axo/extensions/`. Enable them with the global `axo.extensions` list or `axo.projectExtensions` (a map from canonical folder paths to lists); entries use `{ "id": "scratch" }` and can optionally name a runner `group`. Later entries win competing provider declarations. Extensions run as your account under Bun; enable only code you trust. Axome can also install packages from host folders or HTTPS/SSH Git repositories. Nix and release packages ship Bun; a local `bun app:build` falls back to Bun on the host's `PATH`.
  **Settings → Extensions** installs, updates, rolls back, and removes host packages; **This Project** manages that folder's extensions and their provider credentials separately. Enabled entries can be reordered or grouped into shared runners. Changes update open root chats. **Runner Memory** reports PSS per process, once on opening and every two seconds while its list is expanded and visible.
- **Default persona:** `"defaultAgent"` (**Settings → Behavior → Default persona**) names the persona new chats start with. A name that isn't a root persona logs a warning and the chat starts on **Default**; reopened and forked chats keep their own persona.
- **Plans directory:** `"plansDir"` (**Settings → Behavior → Plans directory**, default `.axome/plans`) is where accepted plans are saved. A relative path is taken from the chat's folder; an absolute one is used as is. It is read each time a plan is saved, from the folder's `.axome/settings.jsonc` when set there, otherwise from the global settings. `/plan:step` looks for roadmaps there too, using the value read when the chat opened.
- **Generated titles:** `"generateTitles"` (**Settings → Behavior → Generate titles**, default `true`): after a new chat's first reply, one extra request on the chat's own model, reading its prompt cache, writes a short title and picks an icon. `false` leaves the first message as the title; the regenerate button in the Session panel works either way. Read from the folder's `.axome/settings.jsonc` when set there, otherwise from the global settings.
- **Bundled subagents:** `scout` (`@dash`, kernel-enforced read-only `bash`, plus `codemode`) and `task` (`@work`) are built in and overridable with `.md` files in `~/.config/axome/axo/agents/` and `.axome/axo/agents/`. `memory-writer` (`@memory`) runs memory capture; it comes from `axo-memory` and is overridable from `~/.config/axome/axo/agents/` only.
- **Codemode:** on by default; disable in **Settings → Tools → Codemode** (global settings only, `"axo": { "codemode": { "enabled": false } }`). axo's isolated QuickJS `codemode` tool runs multi-step/parallel tool scripts, with configurable promotion timeout, CPU/memory limits, call caps, streaming code and nested call progress (latest 120 calls in the live strip), on-demand nested call inspection, and background script jobs in **Background Jobs**.
- **Bundled keyword:** writing `orchestrate` in a message has the agent split the request across subagents and integrate their results, and switches the chat to `@conduct`, which stays for later turns. Turn it off with the keyword toggles in **Settings → Behavior**.
- **Bundled modes:** `/research`, `/plan`, `/plan:roadmap` and `/plan:step` (see **Plan and research modes** below), overridable with `.md` files in `~/.config/axome/axo/modes/` and `.axome/axo/modes/`.
- **Your files:** user prompts, agents, modes, keywords and skills live in `~/.config/axome/axo/{prompts,agents,modes,keywords,skills}` and `~/.config/axome/axo/AGENTS.md`; a folder adds `.axome/axo/{prompts,agents,modes,keywords,skills}` (alongside `.agents/skills`). In the editor, their frontmatter offers key and value completion and hover descriptions, and flags invalid values (and, in agent files, unknown keys). Credentials are stored in `~/.local/share/axome/axo/auth.json`, sessions in `~/.local/share/axome/axo/sessions/`, and the model catalog cache in `~/.cache/axome/axo/`.
- **Session lifecycle:** the service keeps chats, their extensions and terminals running when you switch folders, reload a view or quit the desktop. Sidebar **Stop** asks for confirmation if jobs or subagents are active or Axome cannot verify their state.

**Plan and research modes.** Four modes are bundled. Only you can enter them (`/name`, optionally followed by a prompt), they run on `@reason`, and they are overridable like any mode:

- **`/research`:** open-ended investigation with no deliverable. The agent keeps notes under `.axome/research/` and scratch work in `local://`; the mode lasts until you exit it.
- **`/plan`, `/plan:roadmap`, `/plan:step`:** the agent drafts one implementation plan, a multi-phase roadmap, or the plan for one phase of an existing roadmap in `local://`, then submits it for review.

Submitting a plan ends the agent's turn. A **Plan ready for review** marker in the transcript opens the **Plan** view, which adds an editable **Save as** path, a feedback box and five actions:

- **Request Changes:** sends your feedback as a message; the agent revises the same draft and submits again.
- **Work:** saves the plan, ends the mode, and starts a turn with the message `Implement the plan in <path>`.
- **Compact & Work:** saves the plan, ends the mode, compacts the conversation, then starts a turn with the same message. A chat too short to compact skips compaction (the "Nothing to compact" notice still shows) and starts the turn anyway.
- **Work in New Session:** saves the plan and opens a separate chat (leaving the New Chat draft alone) whose first message is the same `Implement the plan in <path>`. If the chat can’t open or the first send fails, use the recovery control beside **Open project** in this window to review and resend the message or discard it. Check for an existing turn before retrying: Axome won’t automatically resend a message whose delivery is uncertain. Only the plan file survives closing the window if the message hasn’t been recorded.
- **Save Only:** saves the plan, ends the mode and leaves the chat idle.

Saving copies the draft (with your edits) to the plans directory and deletes it from `local://`: plans as `<name>.md`, roadmaps as `<name>/roadmap.md`, and step plans beside their roadmap as `<name>/<NN>-<step>.md`. An existing file is never overwritten: the agent is refused a `saveAs` that is already taken when it submits, and picks another name before you see the review; if you rename **Save as** onto an existing file, the action fails, the review stays pending, and you can change it and try again. A name that doesn't fit the mode's pattern is refused the same way.

A plan mode's `result.then` is ignored: the action you pick decides what follows. Once a plan is accepted, navigating back in the session tree to before the acceptance does not bring the review back.

**Write scope and read-only `bash`.** Modes and agents can limit `write` and `edit` with a `writes:` frontmatter list of `local://` and directories (relative to the chat's folder, or absolute); `[]` allows no writes and an absent list leaves them unrestricted. The plan modes allow only `local://`; `/research` adds `.axome/research/`. axo enforces the scope, and subagents (including nested ones) inherit it as a ceiling they can only narrow. `bash: readOnly`, which all four modes set, runs `bash` in a kernel sandbox (Linux Landlock, kernel 6.2+) that blocks writes everywhere except scratch space: `/tmp`, an absolute `TMPDIR` that exists, the session's `local://` folder and `/dev/null`. A folder that itself lives under one of those paths is therefore **not** protected from `bash` writes in these modes; the `write`/`edit` scope still applies there. Keep your working folder outside those paths if that matters.

### Give agents a long-term memory

Memory is off by default. **Settings → Memory → Enable memory** (global settings only, `"memory": { "enabled": true }`) gives Axo chats a notebook of plain Markdown files that outlives any one session: decisions and their reasons, facts about a project, and your preferences. The files are the source of truth; edit them in the editor like any other file (**Banks → Open** opens a bank's folder). A derived search index lives in `~/.local/share/axome/memory/index.db` and is rebuilt from the files whenever it is missing or out of date, including after hand edits. Capture history and each chat's capture position live in `~/.local/share/axome/memory/captures.db`.

- **Notes:** each note is a Markdown file with optional YAML frontmatter (`title`, `type`, `permalink`, `tags`). A list item `- [category] text` is a fact (an observation), optionally with `#tags`, a trailing `(context)`, and a validity range right after the category: `@2026-11-21`, `@[2026-01-01,2026-07-01)` or `@valid:2026-11`. `- relation_type [[Other Note]]` is a typed link; any other `[[Other Note]]` counts as `links_to`. A link may point into another bank as `[[bank::Other Note]]`. The format follows [Basic Memory](https://github.com/basicmachines-co/basic-memory)'s.
- **What the agent gets:** one tool and one URL scheme. `memory_search` ranks notes by keyword and meaning together, with filters for row type, category, tags, path, date and `valid_at`; each result gives the note's `memory://` path, and the first result from a note also lists up to ten notes it links to and from. `memory://<bank>/<path>` (`memory://main/projA/Tooling.md`) makes a bank an ordinary folder for `read`, `write`, `edit`, `grep`, `find` and `bash`, so memory edits appear in the turn's changed-files card and follow the session's write scope: `/plan` and `/research` cannot change memory. The bundled `scout` subagent gets `memory_search`.
- **Semantic search:** on by default once memory is enabled (`"semantic"`, also global only). Axome downloads `BAAI/bge-small-en-v1.5` (133 MB) once into `~/.local/share/axome/models/` (beside the predictive-text model) and runs it on the host's CPU; until it is ready, search is keyword-only. After a minute or two without a search or indexing work, the server releases the model from RAM. The next search or indexing batch reloads it from disk on a background worker. **Settings → Memory → Search** shows the download and retries a failed one.
- **Banks:** a bank is a folder of notes. Every folder uses the global bank `main` (`~/.local/share/axome/memory/banks/main/`) unless its settings say otherwise. `"banks": { "<name>": { "path": "…" } }` defines more (an absolute path, `~/…`, or a path relative to the folder; no path means `~/.local/share/axome/memory/banks/<name>/`), and `"bank"` picks the one a folder writes to. A folder's `.axome/settings.jsonc` may set `"bank"`, `"banks"` and `"exclude": true` (no memory in that folder); a bank inside the repository travels with it through git. Memory belongs to the host that runs the chat; other machines keep their own banks.
- **Automatic capture:** after a chat compacts and after you close a chat (`"capture": { "compaction": true, "close": true }`), a background writer reads the new part of the conversation and records durable facts as observations, under `<project>/<Topic>` or `me/<Topic>` pages. The writer's own session is deleted after each capture. The model decides what to keep and whether a fact is new, already known, or replaces an older one; a replaced fact is closed with an end date rather than deleted. It runs on the `@memory` role (**Settings → Roles**); unset, `@memory` follows `@default` and spends that model's tokens, so a local model is a good fit. The writer only adds and closes facts; it never reorganizes notes. **Settings → Memory** shows the last capture and any error.

Memory has no Workspace Trust gate yet: any folder you open can point memory at another bank or path through its `.axome/settings.jsonc`.

### Edit and review the work

Browse files, edit code, and review changes before committing:

- **Unified or side-by-side Git diffs** that stay smooth on large changes. Diffs start unified with long lines wrapped; your choice applies to every diff and is remembered. They have block and line staging from the gutter, find across the whole diff (Ctrl+F), commit and working-tree comparisons, and file or clipboard compare. Conflicted files are not listed in the Changes and Staged diffs; open them from **Merge Changes**. A minute after you leave the last visible diff, its highlighting workers shut down. On the next open, syntax colors can appear just after the text.
- **Full Source Control workflow** with staged and working changes, commit variants (**Commit & Push**, **Commit & Sync**, **Amend**, **Commit All**, **Sign Off**, **Skip Hooks**, **Undo Last Commit**), and branch sync.
- **Merge, rebase, cherry-pick, and conflict resolution** with paused-operation controls (**Continue**, **Skip**, **Abort**), whole-file or per-block resolution in the editor (**Accept Current**, **Accept Incoming**, **Accept Both**), and conflict navigation.
- **Interactive Git graph and ref management** across **Branches**, **Tags**, **Stashes**, and **Worktrees** tabs—check out, cherry-pick, revert, reset, manage remotes, or **Stash & Checkout** when switching with uncommitted edits.
- **Monaco code editing** with built-in language server (LSP) support (Rust, TypeScript/JavaScript, Svelte, Python, Nix, Fish, HTML, CSS, Tailwind, Biome) and Shiki highlighting.
- **Markdown editing** in a Writing view that formats the document as you type and hides Markdown syntax away from the cursor and selection, with clickable task lists and link autocomplete. **Source** switches to the full Monaco editor on the same unsaved text, with one undo history across both.
- **SVG preview:** SVG files open as the picture they draw, and **Source** switches to their markup. The preview shows unsaved edits, and the last view used is remembered per machine. A link to a line opens Source. Scripts and remote resources in the file never run or load.
- **File tree** with filtering, drag-and-drop, status-aware Git actions, and safe deletion/discard to the system trash. Each folder remembers its own filter when you switch folders or sidebar panels. **Reveal in Explorer** clears the filter to show the requested path.
- **Runnable folder tasks** defined in `.axome/tasks.jsonc`. A rerun starts a fresh process and terminal, without copying scrollback. With `"singleton": true`, Axome stops the previous active task before launching its replacement. The old `clearOnRerun` setting has been removed.

<details>
<summary>📷 See Git diffs, the code editor, Markdown preview, and command palette</summary>

![Axome showing a split commit diff beside the file changes and Git graph](docs/readme/commit-diff.png)

![Code editing in Axome](docs/readme/monaco-file.png)

![Markdown source and live preview in Axome](docs/readme/markdown-split.png)

![Workbench command palette](docs/readme/pallete.png)

</details>

Use `Ctrl+Shift+P` for workbench commands, `Ctrl+P` to find files, or `Ctrl+O` to open a folder on any machine as a project. On desktop, `Ctrl+N` runs **New Markdown File**, which opens an untitled `.md` tab in the Writing view; **New File** (plain text) has no default shortcut.

The folder picker (`Ctrl+O`, the composer's folder and paperclip, **Select Folder…** buttons) has two columns: the one you are in, and what the selected row holds — a folder's contents, a file's details (with a thumbnail for images), or a machine's status. **Places** is the top of every path: recent folders on every machine, and the machines themselves. Hovering only highlights; a click selects, a click in the right column moves into it, and a double-click or `Enter` does the footer's action. `↑`/`↓` (and `PgUp`, `PgDn`) move, `→` goes into the selected folder or machine and `←` (or `Backspace` on an empty search) goes back out. While you are typing, `←` and `→` move the text cursor; `↑`/`↓` or a click on a row take the keyboard to the rows, where `←`/`→` always go out and in (`Home`/`End` jump to the first and last row), and typing or a click in the search takes it back. `Ctrl+L` edits the path, and typing `/`, `~` or `axome://` enters one; there `Tab` completes the selected folder, and from the rows `←`/`→` go up a folder or into the selected one. When the choice has to stay on one machine, such as an attachment, only that machine is listed. The command palette also has modes for editor commands (`>`), runnable tasks (`!`), and files (`/`), and exposes the full set of `Git` actions.

The **Float Sidebar** toggle in the left sidebar footer (`Ctrl+Alt+B`, `toggle-sidebar`, labeled **Float Sidebar** / **Dock Sidebar** in the command palette) switches between the docked sidebar and a floating hover-reveal sidebar; `toggle-right-panel` is a separate command with no default shortcut. On desktop, `Ctrl+W` runs **Close Tab**, which closes only the active split tab, never the main chat. Closing a terminal tab stops and releases its run on the host. On web, use **Close Tab** from the command palette; the browser keeps `Ctrl+W`. Shortcuts are customizable. Desktop windows use system decorations by default; turning them off in **Settings → Window** leaves the window without a title bar.

A file link opens in the split of the folder it came from, even when the file lives outside that folder. The editor reads and saves on the file's actual host. Outside files don't participate in that folder's Git, language server, file comparison, or task `${file}` substitution.

On desktop, files and folders opened from the command line or another application go to the most recently focused window, or a new window if none is open. Opening a folder opens its empty new-chat stage. Opening a file opens it as an expanded tab, in the project on screen if that contains the file, otherwise in its Git root (or its parent folder outside a repository). Linux desktop registration covers directories and the Axome scheme; Axome does not register defaults for regular file types.

### Isolate work with Git worktrees

Because chats and terminals in the same folder share its working tree, you can spin up separate Git worktrees when running multiple agents in parallel. Create, open, and remove worktrees from the Git sidebar's **Worktrees** tab, branch menus, or commit history, or use **Migrate Changes to Main** to move uncommitted work back to the primary checkout.

To copy untracked local files (such as `.env`) into new worktrees automatically, configure `git.worktreeCopy` in `.axome/settings.jsonc`:

```jsonc
{
  "git": {
    "worktreeCopy": {
      ".env": true,
      ".local": true,
      ".local/private": false
    }
  }
}
```

Tasks in `.axome/tasks.jsonc` can also run automatically when a worktree is created:

```jsonc
{
  "version": 1,
  "tasks": [
    {
      "id": "setup",
      "label": "Set up worktree",
      "command": "bun install",
      "runOn": "worktreeCreated",
      "confirm": true
    }
  ]
}
```

### Use your folder's Nix environment

Axome detects `flake.nix`, `shell.nix`, and `default.nix`. Select and evaluate an environment from the Nix applet at the bottom of the right rail; once ready, it is used for new terminals, agent sessions, runnable tasks, and language servers.

Everything Axome launches starts from the environment Axome itself was launched with, minus Axome's own packaging edits (the GTK wrapper and devshell record each variable's prior value as `AXOME_ORIG_<NAME>`, and Axome restores it). That environment is resolved through your login shell (`$SHELL -l`, including home-manager session variables), and the folder's Nix environment is layered on top; session values such as `DISPLAY`, `WAYLAND_DISPLAY`, or `SSH_AUTH_SOCK` always come from the host. After changing your login files, run **Reload Environment** from the command palette; new terminals, sessions, and tasks pick it up without restarting Axome.

<details>
<summary>📷 See a terminal session</summary>

![Terminal session with the folder environment status visible](docs/readme/terminal.png)

</details>

### Terminal presets

Define shell launch variants under `shell.presets` in `~/.config/axome/settings.jsonc` or a folder's `.axome/settings.jsonc`. Each preset can override the shell `command`, append `args`, add `env`, and type a `startup` line into the shell after it starts. `shell.defaultPreset` picks what **New Terminal** (`Ctrl+T` on desktop) opens; every preset also gets its own palette command.

```jsonc
{
  "shell": {
    "defaultPreset": "dev",
    "presets": {
      "dev": { "args": ["-l"], "env": { "RUST_LOG": "debug" }, "startup": "git status -sb" }
    }
  }
}
```

A task in `.axome/tasks.jsonc` can run inside a preset with `"shell": "dev"`: the preset's `startup` runs first, then the task's `command`. Tasks without `shell` run under your login shell.

### Jot notes and hand them to Axo

The **Notes** view in the right rail holds small things you jot down for a folder: a bug you noticed, a release checklist, a question for later. A note is written like a chat message: text plus chips for files (`@`), pasted images and attachments. It can carry footer tags, a colour, and a pin.

- **Capture:** click **Jot a note…** at the top of the Notes view, or press **New Note** (`Ctrl+Alt+N`) from anywhere in the app, including a focused terminal: Enter, Esc or clicking away saves, and Shift+Enter is a new line. Click a card to edit it in place with the same keys, or ✓. No key discards: an empty new note closes without saving, and emptying an existing note deletes it. The `?` in the header sums up what notes are for. If a save or delete cannot be confirmed (an error, or a lost connection to another machine), the editor stays open with your draft and the Notes list reloads; the change may or may not have been made, so check the list before saving again. A card being saved cannot be edited again until the list shows the result. A change that went through but left stray attachment files behind is reported as a warning.
- **Checklists:** the checklist button or `Alt+L` (**Toggle Checklist Item**) turns the current line into a checkbox; Shift+Enter continues the list and an empty item ends it. Tick boxes straight on a resting card; its footer shows `done/total`. In the text view (`Alt+G`) items read as `- [ ]` / `- [x]`.
- **Tags** live only in the footer (`#` inside note text means nothing). The chips above the list filter by tag and show each tag's open-note count; right-click one to show only it, rename it everywhere, or remove it from every note. Search matches note text and titles; `#tag` terms match tags exactly.
- **Hand a note to Axo:** right-click → **Add to chat** puts a `note://<id>` chip into the active chat's unsent message (or a new chat), or type `#` in a chat composer to pick a note. Axo reads the note through the `note://` scheme; images stored in a note reach it as references, not pixels. Axo cannot create, list, search or edit notes. Its one tool, `note`, leaves a comment on a note and can close it, which archives it as "closed by axo". The card shows the latest comment, with older ones under **History**, and the chat shows "Commented on …" or "Closed …" where it happened. Notes are for Axo chats only; plain terminals do not see them.
- **Archive:** archived notes sit in an **Archived** pane under the list, folded to its header by default. Click the header to open it, and drag the divider to resize it; dragging it most of the way down folds it again. Its count follows the search, and a `note://` link to an archived note opens it.
- **Storage:** per folder, in `.axome/notes.db` (SQLite) with pasted files under `.axome/notes/<id>/`. The old issue tracker is gone and its `.axome/issues.db` is no longer read; the file is left on disk.

### Work on other machines or in the browser

Press `Ctrl+O` in the desktop or browser to open a folder as a project on any machine known to the service you’re using. That service connects to the other machines by public key using iroh. Files and running work live on the machine you open. Disconnecting leaves chats, shells and tasks running there. A paired device can use this computer, but can’t connect through it to a third machine.

The browser interface is off by default. With a packaged service, add `"web": {}` to `~/.config/axome/server.jsonc`, restart and open `http://127.0.0.1:7421`. With [Home Manager](#declaring-machines-with-nix) managing the user service, set `programs.axome.service.web.enable = true` (and `web.allowedOrigins` as needed) instead. That generates a read-only `server.jsonc`. On NixOS, use `services.axome-server.web`. Use the desktop to manage machines, devices, pairing and network access. **The web listener has no login. Anyone who can reach it can work as the service user, including on machines that service can reach.** Keep it on loopback.

Every web request, including static files and WebSocket connections, needs a `Host` of `localhost`, a loopback IP or a hostname listed in `web.allowedOrigins`. WebSockets also require the page’s own origin or an explicitly allowed origin. Behind a reverse proxy, list the full public origin in `server.jsonc`, for example `"web": { "allowedOrigins": ["https://axome.example.org"] }`. Include the port if nonstandard. Forward the public `Host` and original `Origin`, support WebSocket upgrades on `/ws` and `/ws/stream`, and enforce authentication and HTTPS at the proxy. **The allow-list is not authentication.**

Each desktop window and browser tab reopens on its last chat (or a fresh Space draft if none) with each folder's split tabs and expand state. You can open the same file in two desktop windows without Axome redirecting focus. A browser tab with no saved layout starts from the last layout saved in that browser; once initialized, changes in one tab don't replace another tab's layout, even on reload. Browser tabs also use independent language-server sessions, so closing one tab does not interrupt code intelligence in another.

Closing a desktop window or browser tab, switching folders, or hiding the split detaches terminal views without stopping their runs. The desktop saves both local and remote terminal tabs. After a reload or relaunch, restored tabs reattach by run ID without rerunning commands. Both show a reconnecting state when the connection drops. Restart closes the run and starts a new one in the same tab. You can attach to the same terminal from multiple clients; the last resize wins.

**Stop** ends execution for every attached client but keeps the finished run in its tab and in the **Machines** applet. **Close Tab** (including × and middle-click) stops a live run and releases it; dismissing a finished row with × does the same for a finished run. If the run's host is unreachable, Stop and Close fail and the tab stays; reconnect and try again. Each service, local or remote, keeps a rolling output tail for at most 200 finished runs for seven days. Exit records remain discoverable until dismissed even after the tail expires; opening one shows **Terminal output expired**.

If a finished shell or task’s folder was moved or deleted, opening its row shows the retained output in a read-only viewer. You can select and copy text. Axome doesn’t change folders, recreate the old folder or start a process. Dismissing the viewer leaves the row; choose **Close** to remove it, even if the output expired. Permission and connection errors still need fixing.

### Allow other machines to connect

A **machine ID** is the machine’s Ed25519 public key: 64 lowercase hex characters. Run `axome-server id` to print it, or `axome-server id FILE` to check a specific key file. The service creates `~/.config/axome/server.pem` on first use. To supply your own key, run `axome-server keygen FILE` (writes a new private key in PKCS#8 PEM format and prints the ID) and set `identityFile` in `server.jsonc` to its absolute path. Share the ID, never the private key.

1. On the computer you want to reach, turn on **Settings → Machines → This computer → Allow other machines to connect**. For direct access allow the listening UDP port (default 7420) through the firewall on trusted networks. Otherwise [set up a shared relay](#reaching-another-network).
2. Choose **Pair a device** and send the link privately. For a headless install, set `"network": true`, start the service and run `axome-server pair` as the service user. Add `--host hostname` to include a hostname with the listening port. Pairing needs the running service; the command exits with status 2 if it’s stopped.
3. Paste the link in **Settings → Machines** on the other computer, verify the machine ID and confirm the name. Links are single-use and expire after 10 minutes.

This **direct link** grants access in one direction, regardless of whether traffic uses a relay. It never changes relay settings. Paste a workstation’s link on a laptop and the workstation appears under **Machines** on the laptop. The laptop becomes a **Paired device** on the workstation. Pair in reverse for access both ways. Renaming changes only the label. Removing a direct pairing forgets that outgoing connection (a shared list can still supply one); to revoke access and disconnect a device, remove it under **Paired devices** on the computer it can open.

Use **Rename** for a different name, not another direct entry for the same ID. **Re-pair** can replace the machine under that name; check the new ID first. If you give the same ID two names in `settings.jsonc`, correct the conflict there. A direct pairing takes precedence over a shared entry for the same ID. Different machines can end up with the same name after sync. Pick by the displayed ID suffix or use the **full ID** in `axome://<id>/…`; ambiguous typed names are rejected.

Links start with `axome-pair://<id>/<token>`. The optional query contains a bare `join` flag for shared lists, repeated `a=` hints (percent-encoded `host:port`, e.g. `a=workstation%3A7420`) and, for join and share links, repeated `r=` entries (relay JSON encoded as unpadded base64url). Pairing fails immediately if there are no usable address hints and no relays.

Direct outgoing connections live in the global `settings.jsonc`, keyed by name. Use `"addresses": []` if both machines share a relay and you have no direct hints:

```json
{
  "machines": {
    "workstation": { "id": "<64 lowercase hex digits>", "addresses": ["workstation.lan:7420"] }
  }
}
```

Incoming access is separate. Axome stores direct grants in `~/.config/axome/authorized_keys`, one `<id> [name]` per line. Pairing and removal replace this file atomically, so it must be a regular file, not a symlink. For operator-managed keys, set `authorizedKeysFile` in `server.jsonc` to an absolute path for an additional list in the same format. Its entries are read-only in the app. A shared list can also grant access. Removing one grant won’t disconnect a device that still has another.

#### Share a machine list

Choose one computer as the **coordinator**. Turn on **Keep my machine list on this computer** under **This computer**, or set both `"network": true` and `"coordinator": true` in `server.jsonc` and restart.

- Choose **Add a machine to my list** (`axome-server pair --join`) for a **join link**. Paste it on the joining computer and review the relays it adds. Tick **Let my other machines open this computer** to enable incoming access as you join (off by default). On a headless host, accept a pairing, join, or `axome-share` link with `axome-server join [LINK] --name <name>` (omit `LINK` or pass `-` to read it from stdin; add `--network` to turn on incoming access, `--replace` to re-pair, or `--share-with-fleet` to share a paired `axome-share` host from a coordinator), leave a list with `axome-server leave`, and inspect the current identity, membership, machines, share hosts and roster with `axome-server machines`. **Pair a device** still grants access only to the coordinator, not its list.
- **Keep join links private even after use.** They include the coordinator’s relay settings, including the actual tokens even when read from `tokenFile`. Encoding doesn’t hide them, and link expiry doesn’t revoke a relay token. Members keep their own relays plus the coordinator’s, updated on sync. Local settings win for the same URL. Edit shared relays on the coordinator.
- Join only a coordinator you trust: it decides which machines can connect to yours. All members can open listening peers directly, including members that don’t accept incoming connections themselves. Only listeners appear as shared destinations. Turning off incoming access doesn’t disable outgoing connections or erase direct settings. Members use the last synced list while the coordinator is offline.
- Joining pairs you with the coordinator. If it can’t save the roster, you get no new access but the link may be spent; ask for a fresh one. If it accepted you but your computer couldn’t save its settings or list, access may already be granted. Check **List members** on the coordinator before trying again with a new link.
- **Hide** only hides a row. **Leave list** drops the shared list and relays but keeps direct pairings, including the coordinator. If the coordinator was unreachable, check its roster: leaving locally can’t guarantee removal there. A machine can belong to only one list, and a coordinator can’t join another.
- To revoke access, remove the member on the coordinator under **List members**. Unlike leaving, removal also revokes writable pairing grants there. Check **Paired devices** and the roster after any error and retry incomplete removals. Declared keys must be managed at their source. Other members apply removals on sync, even if refreshing relays fails. The removed member drops its cached list when it reaches the coordinator again.
- Switching coordinator mode off pauses sync but keeps the pairings and cached lists. A running coordinator with an empty roster tells former members they’re no longer listed. Don’t delete `members.json` to troubleshoot a connection.

#### Service configuration

To manage settings without installing the desktop, use `homeManagerModules.axome` with `programs.axome.enable = true` and `programs.axome.desktop.enable = false`. Enable `programs.axome.cli.enable` for the terminal client, or `programs.axome.service.enable` for just the user service. To give a NixOS server its own configuration, point `services.axome-server.xdgConfigHome` elsewhere.

Set `"supervision": "processGroup"` (the default) or `"supervision": "cgroup"` in
`~/.config/axome/server.jsonc` to choose command process supervision. Cgroup mode
requires delegated cgroup access; without it, command execution fails with
`Command supervision unavailable:` rather than falling back.

The NixOS module exposes `services.axome-server.supervision`, defaulting to
`"cgroup"`, and enables systemd delegation for that mode. Set it to `"processGroup"`
to disable delegation. Supported cgroup deployments are the NixOS module and
direct binaries with delegated cgroups.

The NixOS module turns the browser interface on with `services.axome-server.web.enable`.
Behind a reverse proxy, list its public origin in `services.axome-server.web.allowedOrigins`.

#### Declaring machines with Nix

You can grant access in both directions without pairing links or a coordinator. Run `axome-server keygen server.pem` once per machine, in separate private directories. Record each printed ID. Deploy each machine’s own key as a secret outside the Nix store, owned by the service user with mode `0600` or stricter. Never put the key or a relay token in a Nix expression.

Deploy the relay separately (for example, `iroh-relay` from nixpkgs; check the version). For the [self-signed bare-IP relay](#example-a-self-signed-relay), set `pin` to its certificate hash and put the shared token in a private file on each machine. Alternatively, use `access.allowlist` on the relay with both machine IDs instead of `access.shared_token` and omit `tokenFile`. Relay access does not grant Axome access.

For example, share this `machines.nix` between a NixOS host named `studio` and a Home Manager desktop named `laptop`. Replace the placeholders and IP. With a shared relay, neither needs a fixed address:

```nix
{
  ids = {
    studio = "<studio ID>";
    laptop = "<laptop ID>";
  };
  relays = [{
    url = "https://192.0.2.10:8443";
    pin = "<64 hex digits from sha256sum>";
    tokenFile = "/run/secrets/axome-relay-token";
  }];
}
```

On **studio**, import the flake’s `nixosModules.default` (or `nixosModules.axome-server`) and, for the existing user `alice`, `homeManagerModules.axome` through the NixOS Home Manager module. The system service always accepts connections; Home Manager supplies just the outgoing list:

```nix
let inherit (import ./machines.nix) ids relays; in {
  services.axome-server = {
    enable = true;
    user = "alice";
    identityFile = "/run/secrets/axome-studio";
    authorizedKeys.laptop = ids.laptop;
    inherit relays;
    openFirewall = true;
  };
  home-manager.users.alice.programs.axome = {
    enable = true;
    desktop.enable = false;
    service.enable = false;
    settings.machines.laptop = { id = ids.laptop; addresses = []; };
  };
}
```

On **laptop**, import `homeManagerModules.axome` in the desktop user’s Home Manager configuration. `service.identityFile` links the secret to `~/.config/axome/server.pem` without locking `server.jsonc`:

```nix
let inherit (import ./machines.nix) ids relays; in {
  programs.axome = {
    enable = true;
    service = {
      enable = true;
      identityFile = "/run/secrets/axome-laptop";
      network = true;
      authorizedKeys.studio = ids.studio;
      inherit relays;
    };
    settings.machines.studio = { id = ids.studio; addresses = []; };
  };
}
```

Home Manager defaults to `network = false`. Open the listening UDP port yourself for direct incoming connections; NixOS’s `openFirewall` does that on studio. Both modules support `identityFile`, `listen`, `advertiseAddress`, `portMapping`, `coordinator.{enable, members}`, `follow`, `shareHosts`, `authorizedKeys`, `relays`, `tray`, `supervision`, `restartOnSwitch` (default `false`) and `web`. Home Manager requires `network = true` for `coordinator.enable = true`. To manage a shared coordinator list declaratively with no pairing links, set `coordinator = { enable = true; members = { name = "<id>"; }; }` (and optionally `shareHosts = { name = { id = "<share-id>"; baseDomain = "share.example.org"; addresses = [ ... ]; }; }`) on the coordinator, and `follow = { name = "coordinator"; id = "<id>"; addresses = [ ... ]; }` on each member (and on `services.axome-share.follow` using the same attrset); declared members, memberships and share hosts are read-only in the app and merge alongside dynamically joined entries, and declared `shareHosts` on a coordinator are automatically authorized for `axome-share` publisher sync and distributed to members. To invite a machine not managed by Nix, issue a join link (`axome-server pair --join`) and accept it in the desktop app or via `axome-server join`. Declared `authorizedKeys` peers aren’t automatically list members.

Nix-generated service configuration is read-only in the app. Home Manager leaves `server.jsonc` alone unless both `programs.axome.enable` and `programs.axome.service.enable` are true and there’s configuration to write (for example, `network = true`, `follow`, `tray = false`, `web.enable = true` or a nonempty relay list). Defaults, `identityFile`, `startAtLogin`, `restartOnSwitch` and `listen` without `network` don’t generate a file. Relays received from a coordinator still work because Axome saves them with membership data. Changes to `programs.axome.settings` replace `settings.jsonc`, so include any settings you want to keep.

### Sharing configuration across machines

A remote chat uses its host’s providers, roles, definitions, tools, memory and folder environment. Appearance, window preferences, shortcuts and direct pairings come from the service you connect to.

- **Share selected files** by symlink or network path, not the whole Axome directory. Point `memory.banks.<name>.path` at shared Markdown notes; each machine keeps its own index. Avoid editing the same note concurrently. Definitions under `~/.config/axome/axo/` (agents, modes, skills, keywords, prompts and `AGENTS.md`) and extension sources can be shared for reading. Changes from another machine may need a new chat or reload.
- **Prefer local copies of `settings.jsonc` and `models.jsonc`.** Symlinks work, but file watchers can miss remote edits and simultaneous saves can overwrite each other. Settings also contain device preferences.
- **Keep private per machine:** data and cache directories, SQLite databases, chat journals, credentials, installed extensions and their data, service discovery files, and all pairing keys and identities (including the machine key `server.pem` in the config directory and the local client key `local-client.pem` in the data directory). Network filesystem locks aren’t a safe way to share live state.

### Sharing artifacts (`axome-share`)

Agents can publish interactive HTML mockups (including `<meta name="axome-kit">` and `<meta name="axome-theme">` pages, baked with your dark and light theme tokens at publish time), static web apps, JS/CSS/WASM bundles, SVGs, and assets to real `https://<slug>.<baseDomain>` links through **`axome-share`**, a lightweight standalone Rust daemon with no dependency on `axome-core` or `axo`.

Each artifact gets its own subdomain origin, strict default Content Security Policy (`connect-src 'none'`, `form-action 'none'`) plus `Referrer-Policy: no-referrer` and `X-Robots-Tag: noindex, nofollow, noarchive` headers, BLAKE3-deduplicated immutable versions with configurable retention (`0` for overwrite-only, last `N`, or unlimited), atomic in-place updates and rollback, and optional server-side Argon2id password protection with host-only `HttpOnly` unlock cookies. Bare requests to `<baseDomain>` return `404`.

#### Running `axome-share`

Run `axome-share` on a VPS (or any host behind a wildcard TLS reverse proxy) with a `share.jsonc` config in `~/.config/axome-share/share.jsonc`:

```jsonc
{
  "baseDomain": "share.example.com",
  "httpListen": "127.0.0.1:7425",
  "listen": "0.0.0.0:7424",
  "relays": [{ "url": "https://relay.example.com" }],
  "trustedProxies": ["127.0.0.1/8", "::1/128"],
  "limits": {
    "maxArtifactBytes": 26214400,
    "maxFilesPerArtifact": 500,
    "maxTotalBytes": 1073741824,
    "maxVersionsPerArtifact": 10,
    "allowNeverExpire": true,
    "unlockAttemptsPerMinute": 10
  }
}
```

Start it with `axome-share serve`, then generate a single-use 10-minute pairing link:

```sh
axome-share pair --host share.example.com
# Prints: axome-pair://<id>/<token>?share&u=share.example.com&a=...&r=...
```

Other CLI commands: `axome-share id [FILE]`, `axome-share keygen <FILE>`, `axome-share list`, `axome-share revoke <ID>`, and `axome-share gc`.

On NixOS, import the flake's `nixosModules.default` (or `nixosModules.axome-share`), or run `packages.<system>.axome-share`; the module runs under a dedicated static system user (`services.axome-share.user`, default `axome-share`) with runtime state in `/var/lib/axome-share`:

```nix
services.axome-share = {
  enable = true;
  baseDomain = "share.example.com";
  listen = "0.0.0.0:7424";
  openFirewall = true; # opens UDP for iroh
  http = {
    listen = "127.0.0.1:7425";
    trustedProxies = [ "127.0.0.1/8" "::1/128" ];
  };
  relays = [{ url = "https://relay.example.com"; }];
  # follow = { id = "<coordinator ID>"; name = "nimbus"; addresses = [ "nimbus.lan:7420" ]; };
  limits.maxVersionsPerArtifact = 10;
};
```

#### Wildcard reverse proxy (Pangolin or Caddy)

Point `*.share.example.com` at your reverse proxy with a DNS-01 wildcard TLS certificate so individual artifact slugs are never leaked to Certificate Transparency logs, and forward all traffic to `httpListen` (`127.0.0.1:7425`) preserving the original `Host` header:

- **Pangolin (1.18+):** create a **Wildcard Resource** for `*.share.example.com` targeting `http://127.0.0.1:7425` (or your Newt tunnel target). Make sure Pangolin preserves the `Host` header and add Pangolin's proxy subnet to `trustedProxies` in `share.jsonc` so `X-Forwarded-Proto` and `X-Forwarded-For` are honored for `Secure` cookies and unlock rate-limiting.
- **Caddy:**
  ```caddyfile
  *.share.example.com {
      tls {
          dns <your-dns-provider> <token>
      }
      reverse_proxy 127.0.0.1:7425
  }
  ```

#### Pairing and coordinator sync

Paste the `axome-pair://...?share&u=...` link into **Settings → Sharing** (or click it to open **Settings → Sharing** via deep link). On a coordinator machine, tick **Share with fleet (coordinator)** to advertise the share host to your fleet: `axome-share` mirrors authorized publisher IDs from the coordinator over a strict one-way read-only permission (`SharePublishersSync` + `MachinesChanged` events only). `axome-share` is never added to `members.json` and cannot access chats, files, or terminals on any machine.

#### Publishing, referencing, and managing artifacts

- **Agent workflow:** when at least one share host is configured, sessions register the read-only `artifact://` scheme (`read("artifact://")`, `read("artifact://<id>")`, `read("artifact://<id>/<path>")`) and the deferred `artifact` tool (`pull` into `local://artifacts/<id>/`, `publish` from `local://` or workspace files) on the root chat; spawned subagents inherit `artifact://` and `artifact` (`pull`), while `ArtifactPolicy` blocks subagent `publish` so subagents draft files in `local://` for the root chat to publish.
- **Approval & auto-approve:** unless `secretPolicy` is set to `"hardBlock"` and secrets are detected (which fails the publish immediately without prompting), every publish pauses on an inline **ArtifactCard** showing the file manifest, secret/path audit status, local preview, optional custom slug, expiry, and password. Check **Auto-approve safe updates in this chat** to skip prompting on subsequent safe versions; secret findings, relaxed CSP, or files outside `local://` always pause for approval. In `axome-cli --print`, pending publishes fail closed and decline immediately.
- **Referencing in chat (`@@`):** type `@@` in the composer (strictly separate from `@` files) to attach a live `artifact://<id>` chip, paste a live share URL from a paired host, or click **Attach to Chat** from the artifact's detail view. Clicking an `artifact://<id>` chip or link opens **Settings → Sharing** on that artifact; `artifact://<id>/<path>` opens that file read-only in a tab.
- **Managing live shares:** the left sidebar footer shows the **Shares** applet whenever hosts or live artifacts exist for quick copy/revoke, and **Settings → Sharing** (also in the Command Palette as **Shared Artifacts**) lists all live artifacts above your hosts and defaults. Click any artifact row to open its inner detail view (`Sharing / <Title>`) to inspect files, roll back or drop versions, rename slugs, set/change/remove passwords, change expiry, lock relaxed CSP back to self-contained, download bundles, or revoke.
- **Publish defaults:** configure `defaultExpiry`, `scrubLocalPaths`, `secretPolicy` (`"warnConfirm"` or `"hardBlock"`), and `allowAutoApprove` in **Settings → Sharing** (stored under global `sharing` in `~/.config/axome/settings.jsonc`; repo `.axome/settings.jsonc` cannot override `sharing`).

## Worth knowing

- **Active development, Linux-first.** Expect rough edges and changes as the project grows. I do daily-drive it however, so it's stable enough.
- **Sessions in the same folder share its working tree.** Multiple chats or terminals in one folder do not create isolated worktrees; create a separate worktree for independent edits.
- **Where Axome keeps things.** Config lives in `~/.config/axome`, data in `~/.local/share/axome`, cache in `~/.cache/axome` (override with `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME`). The service stores `server.db`, `service.lock`, `service.json` and its private local client identity `local-client.pem` in the data directory. Local clients must see that same directory. The desktop keeps `desktop/windows.json` and `webview/` there (`desktop/windows-dev.json` and `webview-dev/` for debug builds). The server accepts `--config-dir`, `--data-dir` and `--cache-dir`; the NixOS module sets the XDG variables via `xdgConfigHome`, `xdgDataHome` and `xdgCacheHome`. Config files use `camelCase`; old `snake_case` keys are reported as unknown settings.
- **Integrations.** Language support and formatters are bundled as integrations. Additional packages use `<data dir>/integrations/<id>/integration.json`; the old package directory is not read. Run **Reload Integrations** from the command palette to reload the active host's catalog.
- **Coming from Sworm?** Global settings, app-owned state (the cached session index, Nix env cache) and server state start fresh under the Axome names; nothing in `~/.config/sworm`, `~/.local/share/dev.sworm` or `~/.cache/sworm` is read or migrated. Only repository settings and data carry over: rename each repo's `.sworm/` to `.axome/` (its old `issues.db` is no longer read), then update `.sworm/` paths and `dev.sworm.*` integration IDs in its settings and tasks. Every machine must run an Axome build; the wire protocol is `axome/2`.

## Development

Nix provides the development toolchain and Linux desktop dependencies:

```sh
git clone https://github.com/tophc7/Axome.git
cd Axome
nix develop
bun install
bun run app:dev
```

`bun run app:dev` builds and starts a private service with config, data and cache under `$XDG_STATE_HOME/axome-dev/` (default `~/.local/state/axome-dev/`, kept off the checkout in case it is a network share). The desktop finds it through `service.json` on a temporary loopback port. The script stops its service on exit. Development modes disable client autostart (`AXOME_NO_AUTOSTART=1`).

- `bun run app:dev -- --real` stops your installed user service and runs the development service **on your real data**. Close installed clients first. Afterwards, restart it with `systemctl --user start axome-server.service`.
- `bun run app:dev -- --no-service` uses an already running service in your current XDG environment.
- `.axome/scripts/dev-remote.fish` starts an isolated local service and a second machine named `dev`. Both the desktop and the live web frontend use the local service to reach `dev`. Use `--web-only` to skip the desktop. `AXOME_DEV_PORT` and `AXOME_DEV_WEB_PORT` override the simulated remote and web ports. The script allows the Vite origin in `web.allowedOrigins`.

The shell pins a Rust nightly so rustc can type-check a large crate on several threads. Dev builds keep incremental compilation, line numbers and optimized local inference, but skip optimization for most dependencies.

The dev shell provides AWS-LC, SQLite and Zstandard through `pkg-config` so Cargo need not compile their C sources. This doesn’t add a system-library requirement to the release packages.

Build and run from the checkout (stable Rust, release optimizations, embedded UI). The default `axome` package includes the desktop, service and systemd user unit. Home Manager uses `axome-desktop-unwrapped` and supplies its own unit. If you haven’t installed a unit, run `./result/bin/axome-server serve --desktop ./result/bin/axome` in another terminal after building. `--desktop` tells the tray which executable to launch; otherwise it looks for `axome` on `PATH`.

```sh
nix build
nix run .
```

Axome uses [Tauri v2](https://tauri.app/) and Rust for the desktop runtime, with the system Git CLI and SQLite. The interface is built with Svelte 5, SvelteKit, and Tailwind CSS v4; editing uses Monaco, CodeMirror and Shiki, and terminals use xterm.js. Nix defines the development environment and the Nix packages; the `.deb`, `.rpm` and tarball release builds are compiled natively on Ubuntu 24.04 by GitHub Actions.

Typography is bundled: [Paper Mono](https://paper.design/mono) (OFL) is the default for the interface, editor, and terminal. The interface face enables all of its stylistic sets, including duospace and narrow spaces; code surfaces keep a fixed grid with only ligatures, small arrows, single-story a, and slashed zero. [Symbols Nerd Font Mono](https://www.nerdfonts.com/) supplies icon glyphs as a fallback. Override either family under **Settings → Appearance → Typography**.

### Theming

Axome supports **System**, **Light**, and **Dark** modes (`window.theme` in `~/.config/axome/settings.jsonc`, configurable under **Settings → Appearance → Theme**). Each polarity is defined by just three colors (`background`, `foreground`, and `accent`), from which every UI surface, border, syntax token, diff wash, editor chrome, and terminal ANSI palette is derived in OKLCH.

Palettes live in their own `~/.config/axome/theme.jsonc` file so Nix, Home Manager, Stylix, or dynamic wallpaper generators like Matugen can manage colors without touching `settings.jsonc`. Every field is optional and falls back to Axome's defaults, and changes written to `theme.jsonc` (including symlink swaps) reload live without restarting:

```jsonc
{
  "light": {
    "background": "#f4efeb",
    "foreground": "#1e1815",
    "accent": "#a64b2a"
  },
  "dark": {
    "background": "#131313",
    "foreground": "#e2e2e2",
    "accent": "#ffb59f"
  }
}
```

When `theme.jsonc` is read-only (such as a Home Manager symlink into `/nix/store`), Axome displays the active palette in Appearance settings and locks the color pickers while keeping the System / Light / Dark toggle working.

### Chat backgrounds

Each chat renders a live ambient canvas behind the transcript, configured under **Settings → Appearance → Chat background** (`window.background` and `window.backgroundOpacity` in `~/.config/axome/settings.jsonc`):

- **Bundled effects**: **Tidal Stipple** (`"tidal-stipple"`, default), **Alpine Firewatch** (`"alpine-firewatch"`), **Conservatory Atrium** (`"botanical-glasshouse"`), **Harbor Lanterns** (`"harbor-lanterns"`), **Rain & Koi Pond** (`"rain-koi-pond"`), and **Starfall Astrolabe** (`"starfall-astrolabe"`).
- **Random** (`"random"`): picks one deterministic effect per chat across all bundled backgrounds plus every valid custom `.html` file.
- **None** (`"none"`): solid theme ground with no animated layer.
- **Custom HTML** (`"<name>.html"`): drop any self-contained `.html` file (up to 512 KiB) into `~/.config/axome/backgrounds/` (symlinks from Nix / Home Manager are supported and reload live on save). Use **Create with Axo** in Appearance settings to open a Space chat pre-loaded with the background authoring guide.

Bundled and custom HTML backgrounds run inside a sandboxed `<iframe sandbox="allow-scripts">` with `pointer-events: none`, an opaque `null` origin, and a strict CSP (`default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:;`) so external network requests and parent access are blocked. Axome automatically injects live theme and chat state into every background:

- **CSS variables on `:root`**:
  - Theme tokens (`--color-ground`, `--color-surface`, `--color-raised`, `--color-edge`, `--color-edge-strong`, `--color-fg`, `--color-muted`, `--color-subtle`, `--color-bright`, `--color-accent`, `--color-accent-dim`, `--color-accent-bright`, `--color-accent-bg`, `--color-warm`, and semantic tokens `--color-danger`, `--color-success`, `--color-warning`, `--color-info`, `--color-teal`, `--color-purple`, `--color-pink`).
  - Live chat layout geometry (`--chat-left`, `--chat-right`, `--chat-width`, `--chat-gutter-left`, `--chat-gutter-right`, `--chat-header-height`, `--chat-composer-height`) and `--chat-turns`, plus `data-theme`, `data-phase` (`empty` / `idle` / `working` / `waiting` / `error`), `data-active`, `data-working`, `data-scrolled`, `data-mode`, and `data-reduced-motion` on `<html>`, so pure CSS/SVG backgrounds work with zero JavaScript.
- **JavaScript bridge**: `window.axome` (`{ polarity, active, working, phase, turnCount, scrolled, mode, reducedMotion, layout, colors, onPointer }`) and live `axome:change` events on `window` for Canvas 2D and WebGL2 effects.
- **Optional pointer bridge**: call `const stop = window.axome.onPointer((p) => { ... })` to receive rAF-throttled, chat-pane-scoped pointer events (`type`: `pointermove`, `pointerdown`, `pointerup`, `pointercancel`, or `pointerleave`, with background-relative `x`/`y`, `inside`, `buttons`, `pointerId`, and `pointerType`), and call `stop()` to unsubscribe. The background iframe stays `pointer-events: none` and never intercepts clicks or blocks the chat UI.

## Feedback

If you try Axome, I'd like to hear what works for you and what gets in the way. [Open an issue](https://github.com/tophc7/Axome/issues) with bugs, ideas, or how you use coding agents.

## Credits

- [Emdash](https://github.com/generalaction/emdash) was an early architectural inspiration for Axome's agent-focused workspace.
- [VS Code](https://code.visualstudio.com/) shaped the workflow and UI familiarity I wanted to keep. Axome also uses Microsoft's [Monaco Editor](https://microsoft.github.io/monaco-editor/), the editor behind VS Code.
- Memory is provided by `axo-memory` (Axo-Extras, in [axo's `extras/`](https://git.ryot.foo/toph/axo/src/branch/main/extras)), a port of the core of [Basic Memory](https://github.com/basicmachines-co/basic-memory) (AGPL-3.0-or-later): its note format, index, link resolution and hybrid search.

## License

[AGPL-3.0-or-later](./LICENSE)
