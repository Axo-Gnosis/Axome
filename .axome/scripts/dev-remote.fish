#!/usr/bin/env fish

# Dev desktop + local and remote services + live web frontend, sandboxed under
# ~/.local/state/axome-dev-remote and trusting each other up front, so no pairing step and
# no ~/.config remotes. `--web-only` skips the desktop app.

set -l repo_root (realpath (status dirname)/../..)
cd $repo_root; or exit 1
source .axome/scripts/lib/dev-service.fish; or exit 1

set -l root (dev_state_root axome-dev-remote)
set -l server_config_dir $root/config
set -l server_data_dir $root/data
set -l server_cache_dir $root/cache
set -l desktop_config $root/desktop/config/axome
set -l client_key $desktop_config/client.pem
set -l desktop_settings $desktop_config/settings.jsonc

set -q AXOME_DEV_PORT; or set -l AXOME_DEV_PORT 7430
set -q AXOME_DEV_WEB_PORT; or set -l AXOME_DEV_WEB_PORT 7431

mkdir -p -m 700 $server_config_dir $server_data_dir $desktop_config $root/web; or exit 1

# Vite serves the live web UI on :1430 and its sockets reach the daemon's web port
# directly (trusted via web.allowedOrigins), so the daemon's own web page only
# forwards there; no bundle to rebuild or go stale.
echo '<!doctype html><script>location.replace("http://127.0.0.1:1430" + location.pathname + location.search)</script>' >$root/web/index.html

build_dev_service; or exit 1

if not test -f $client_key
    $dev_server keygen $client_key >/dev/null; or exit 1
end
$dev_server fingerprint $client_key >$root/authorized_keys; or exit 1

printf '{
  "authorizedKeysFile": "%s",
  "web": {
    "listen": "127.0.0.1:%s",
    "assetsDir": "%s",
    "allowedOrigins": ["http://127.0.0.1:1430"]
  }
}\n' $root/authorized_keys $AXOME_DEV_WEB_PORT $root/web >$server_config_dir/server.jsonc

set -l server_fingerprint ($dev_server --config-dir $server_config_dir fingerprint); or exit 1
if not test -f $desktop_settings
    printf '{
  "remotes": { "dev": { "address": "127.0.0.1:%s", "fingerprint": "%s" } }
}\n' $AXOME_DEV_PORT $server_fingerprint >$desktop_settings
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
    ' $desktop_settings $AXOME_DEV_PORT $server_fingerprint; or exit 1
end

start_dev_service $server_data_dir \
    --config-dir $server_config_dir \
    --data-dir $server_data_dir \
    --cache-dir $server_cache_dir \
    serve --listen 127.0.0.1:$AXOME_DEV_PORT; or exit 1
set -l server_pid $dev_service_pid

# Through bun: the devshell has no node for vite's shebang, and running the
# file in-process keeps --pdeathsig on vite itself.
VITE_AXOME_ORIGIN="http://127.0.0.1:$AXOME_DEV_WEB_PORT" AXOME_TARGET=web setpriv --pdeathsig TERM bun ./node_modules/.bin/vite dev &
set -l vite_pid $last_pid

if contains -- --web-only $argv
    while kill -0 $server_pid 2>/dev/null; and kill -0 $vite_pid 2>/dev/null
        sleep 1
    end
    kill $server_pid $vite_pid 2>/dev/null
    wait
else
    prepare_dev_root $root/desktop 127.0.0.1:7441; or exit 1
    start_dev_service $XDG_DATA_HOME/axome serve; or exit 1
    # Keep this PID so closing the app fires --pdeathsig on both services and Vite.
    exec bun app:dev --no-service
end
