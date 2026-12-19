#!/usr/bin/env fish

# Bun may forward the separator in 'bun run app:dev -- --real'.
if test "$argv[1]" = --
    set -e argv[1]
end
set -l mode isolated
while set -q argv[1]
    switch $argv[1]
        case -h --help
            echo 'Usage: bun run app:dev [--real | --no-service] [tauri dev arguments...]'
            echo 'Default: run a private service under ~/.local/state/axome-dev.'
            echo '--real: stop the installed service and use your real Axome data.'
            echo '--no-service: attach to an existing service without starting one.'
            exit 0
        case --real --no-service
            if test $mode != isolated
                echo 'Choose only one of --real and --no-service.' >&2
                exit 2
            end
            set mode $argv[1]
            set -e argv[1]
        case '*'
            break
    end
end

cd (status dirname)/../..; or exit 1
set -gx AXOME_NO_AUTOSTART 1
if test $mode = --no-service
    exec bun run tauri -- dev $argv
end

source .axome/scripts/lib/dev-service.fish; or exit 1
build_dev_service; or exit 1
if test $mode = --real
    set -l message (LC_ALL=C systemctl --user stop axome-server.service 2>&1)
    if test $status -ne 0; and not string match -q '*not loaded*' -- $message
        echo "Failed to stop axome-server.service: $message" >&2
        exit 1
    end
    function restart_hint --on-event fish_exit
        echo 'To restart the installed service: systemctl --user start axome-server.service' >&2
    end
else
    prepare_dev_root (dev_state_root axome-dev) 127.0.0.1:7440; or exit 1
end

set -l data_home "$XDG_DATA_HOME"
test -n "$data_home"; or set data_home ~/.local/share
set -l data $data_home/axome
if test $mode = --real; and test -e $data/service.lock
    if not flock -n $data/service.lock true
        echo "Cannot acquire $data/service.lock. Stop any running Axome service before using --real." >&2
        exit 1
    end
end

start_dev_service $data serve; or exit 1
bun run tauri -- dev $argv
