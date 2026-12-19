#!/usr/bin/env fish

# Dev desktop + a local hub service + a second "remote" service + live web frontend,
# sandboxed under ~/.local/state/axome-dev-remote. The hub already lists the remote
# as machine "dev" and the remote already trusts the hub's key, so there is no pairing
# step and no ~/.config change. Both the desktop and the web page talk to the hub;
# the hub forwards to "dev". `--web-only` skips the desktop app.

set -l repo_root (realpath (status dirname)/../..)
cd $repo_root; or exit 1
source .axome/scripts/lib/dev-service.fish; or exit 1

set -l root (dev_state_root axome-dev-remote)
set -l remote_config $root/config
set -l remote_data $root/data
set -l remote_cache $root/cache
set -l hub_config $root/desktop/config/axome

set -q AXOME_DEV_PORT; or set -l AXOME_DEV_PORT 7430
set -q AXOME_DEV_WEB_PORT; or set -l AXOME_DEV_WEB_PORT 7431
set -q AXOME_DEV_HUB_PORT; or set -l AXOME_DEV_HUB_PORT 7441

mkdir -p -m 700 $remote_config $remote_data $hub_config $root/web; or exit 1

# Vite serves the live web UI on :1430 and its sockets reach the hub's web port
# directly (trusted via web.allowedOrigins), so the hub's own web page only
# forwards there; no bundle to rebuild or go stale.
echo '<!doctype html><script>location.replace("http://127.0.0.1:1430" + location.pathname + location.search)</script>' >$root/web/index.html

build_dev_service; or exit 1

# The hub dials other machines with its own machine key (server.pem).
printf '{
  "listen": "127.0.0.1:%s",
  "web": {
    "listen": "127.0.0.1:%s",
    "assetsDir": "%s",
    "allowedOrigins": ["http://127.0.0.1:1430"]
  }
}\n' $AXOME_DEV_HUB_PORT $AXOME_DEV_WEB_PORT $root/web >$hub_config/server.jsonc
$dev_server --config-dir $hub_config fingerprint >$root/authorized_keys; or exit 1

printf '{ "authorizedKeysFile": "%s" }\n' $root/authorized_keys >$remote_config/server.jsonc
set -l remote_fingerprint ($dev_server --config-dir $remote_config fingerprint); or exit 1

set -l hub_settings $hub_config/settings.jsonc
if not test -f $hub_settings
    printf '{
  "remotes": { "dev": { "address": "127.0.0.1:%s", "fingerprint": "%s" } }
}\n' $AXOME_DEV_PORT $remote_fingerprint >$hub_settings
else
    bun -e '
      // An ES import, not require(): under CommonJS `bun -e` exits 0 on an uncaught throw.
      import fs from "node:fs";
      const [path, port, fp] = process.argv.slice(1);
      const text = fs.readFileSync(path, "utf-8");
      const settings = Bun.JSONC.parse(text);
      const dev = { address: "127.0.0.1:" + port, fingerprint: fp };
      const current = settings.remotes?.dev;
      if (current?.address === dev.address && current?.fingerprint === dev.fingerprint) process.exit(0);
      try { JSON.parse(text); } catch {
        console.error(`dev-remote: set remotes.dev to ${JSON.stringify(dev)} in ${path}; it has comments a rewrite would drop`);
        process.exit(1);
      }
      settings.remotes = { ...settings.remotes, dev };
      fs.writeFileSync(path, JSON.stringify(settings, null, 2) + "\n");
    ' $hub_settings $AXOME_DEV_PORT $remote_fingerprint; or exit 1
end

start_dev_service $remote_data \
    --config-dir $remote_config \
    --data-dir $remote_data \
    --cache-dir $remote_cache \
    serve --listen 127.0.0.1:$AXOME_DEV_PORT; or exit 1
set -l remote_pid $dev_service_pid

prepare_dev_root $root/desktop 127.0.0.1:$AXOME_DEV_HUB_PORT; or exit 1
start_dev_service $XDG_DATA_HOME/axome serve; or exit 1
set -l hub_pid $dev_service_pid

# Through bun: the devshell has no node for vite's shebang, and running the
# file in-process keeps --pdeathsig on vite itself.
VITE_AXOME_ORIGIN="http://127.0.0.1:$AXOME_DEV_WEB_PORT" AXOME_TARGET=web setpriv --pdeathsig TERM bun ./node_modules/.bin/vite dev &
set -l vite_pid $last_pid

if contains -- --web-only $argv
    while kill -0 $remote_pid 2>/dev/null; and kill -0 $hub_pid 2>/dev/null; and kill -0 $vite_pid 2>/dev/null
        sleep 1
    end
    kill $remote_pid $hub_pid $vite_pid 2>/dev/null
    wait
else
    # Keep this PID so closing the app fires --pdeathsig on both services and Vite.
    exec bun app:dev --no-service
end
