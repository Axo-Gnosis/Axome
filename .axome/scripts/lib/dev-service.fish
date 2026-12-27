# Run from the repo root in the development shell (nix develop).
set -g dev_server ./target/debug/axome-server

# Dev data lives on this machine, never in the repo: the checkout may be an NFS
# share (SQLite and locks misbehave there, and other machines see the same dir).
function dev_state_root --argument-names name
    set -l state "$XDG_STATE_HOME"
    test -n "$state"; or set state ~/.local/state
    echo $state/$name
end

function build_dev_service
    cargo build -p axome-server; or return 1
    build_dev_agy_hook
end

function build_dev_agy_hook
    set -l manifest (cargo metadata --format-version 1 --offline | jq -r '.packages[] | select(.name == "axo-agy") | .manifest_path' | head -n 1)
    if test -z "$manifest"
        echo "Could not locate axo-agy package in cargo metadata" >&2
        return 1
    end
    set -l hook_src (path dirname -- "$manifest")/src/bin/axo-agy-hook.rs
    if not test -f "$hook_src"
        echo "Could not locate $hook_src" >&2
        return 1
    end

    set -l hook_bin (path dirname -- $dev_server)/axo-agy-hook
    set -l hook_tmp "$hook_bin.tmp.$fish_pid"
    set -l linker_flags
    if type -q clang; and type -q mold
        set linker_flags -C linker=clang -C link-arg=-fuse-ld=mold
    end
    rustc --edition 2024 -C opt-level=3 $linker_flags -o "$hook_tmp" "$hook_src"; or begin
        rm -f "$hook_tmp"
        return 1
    end
    mv -f "$hook_tmp" "$hook_bin"
end

function prepare_dev_root --argument-names root
    set -gx XDG_CONFIG_HOME $root/config
    set -gx XDG_DATA_HOME $root/data
    set -gx XDG_CACHE_HOME $root/cache
    mkdir -p -m 700 $XDG_CONFIG_HOME/axome $XDG_DATA_HOME/axome $XDG_CACHE_HOME/axome; or return 1

    set -l config $XDG_CONFIG_HOME/axome/server.jsonc
    if not test -e $config
        # Sandbox services must not add a second tray icon next to the real one.
        echo '{ "tray": false }' >$config; or return 1
    end
end

function start_dev_service --argument-names data
    set -e argv[1]
    setpriv --pdeathsig TERM $dev_server $argv &
    set -g dev_service_pid $last_pid

    # A crashed service may have left an endpoint behind. Wait for ours.
    set -l endpoint $data/service.json
    for attempt in (seq 300)
        if not kill -0 $dev_service_pid 2>/dev/null
            echo "axome-server exited before publishing $endpoint" >&2
            return 1
        end
        if test -f $endpoint; and jq -e --argjson pid $dev_service_pid '.pid == $pid' $endpoint >/dev/null 2>&1
            return 0
        end
        sleep 0.1
    end
    echo "Timed out after 30s waiting for axome-server (pid $dev_service_pid) to publish $endpoint" >&2
    return 1
end
