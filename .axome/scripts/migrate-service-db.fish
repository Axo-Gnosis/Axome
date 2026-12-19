#!/usr/bin/env fish

set -l data_home "$XDG_DATA_HOME"
test -n "$data_home"; or set data_home ~/.local/share
set -l data $data_home/axome

function refuse
    echo "$argv" >&2
    exit 1
end

function move_database --argument-names source target
    for suffix in '' -wal -shm
        if test -f "$source$suffix"
            echo "Moving $source$suffix to $target$suffix"
            mv -- "$source$suffix" "$target$suffix"; or exit 1
        end
    end
end

pgrep -u (id -u) -x 'axome-server|axome' >/dev/null
switch $status
    case 0
        refuse 'Stop axome and axome-server before migrating.'
    case 1
        # No running instances.
    case '*'
        refuse 'Could not check for running Axome processes.'
end

if not test -d "$data"
    echo "No data directory at $data; nothing to migrate."
    exit 0
end

# Hold the service lock across both moves, including the WAL and shared memory.
begin
    flock -n 9; or refuse "Cannot acquire $data/service.lock; stop the service before migrating."

    set -l desktop $data/axome.db
    set -l server $data/server.db
    set -l backup $server.pre-service
    if not test -f "$desktop"
        echo "No $desktop; nothing to migrate."
        exit 0
    end

    # Never overwrite a previous backup or attach stale sidecars to the desktop DB.
    for suffix in '' -wal -shm
        if test -f "$server"
            test -e "$backup$suffix"; and refuse "Backup already exists: $backup$suffix"
        else
            test -e "$server$suffix"; and refuse "Unexpected existing file: $server$suffix"
        end
    end
    if test -f "$server"
        move_database "$server" "$backup"
    end
    move_database "$desktop" "$server"
end 9>>"$data/service.lock"
