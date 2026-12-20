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
    cargo build -p axome-server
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
