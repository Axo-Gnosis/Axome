#!/usr/bin/env fish

function refuse
    echo "$argv" >&2
    exit 1
end

argparse -X 0 dry-run -- $argv; or refuse 'Usage: migrate-machine-ids.fish [--dry-run]'

set -l config_home "$XDG_CONFIG_HOME"
test -n "$config_home"; or set config_home ~/.config
set -l settings $config_home/axome/settings.jsonc
set -l data_home "$XDG_DATA_HOME"
test -n "$data_home"; or set data_home ~/.local/share
set -l data $data_home/axome

pgrep -u (id -u) -x 'axome-server|axome' >/dev/null
switch $status
    case 0
        refuse 'Stop axome and axome-server before migrating.'
    case 1
        # No running instances.
    case '*'
        refuse 'Could not check for running Axome processes.'
end

if not test -f "$data/server.db"
    echo "No $data/server.db; nothing to migrate."
    exit 0
end

umask 077
begin
    flock -n 9; or refuse "Cannot acquire $data/service.lock; stop the service before migrating."
    test -f "$settings" -a -r "$settings"; or refuse "Cannot read $settings."

    # SQLite 3.42+ reads JSON5, including JSONC comments and trailing commas.
    # Quote each field as JSON so embedded newlines cannot forge another entry.
    set -l path (string replace -a "'" "''" -- "$settings")
    set -l remotes (sqlite3 -init /dev/null -bail :memory: "
        SELECT json_quote(key), json_quote(value ->> 'fingerprint')
        FROM json_each(CAST(readfile('$path') AS TEXT), '\$.remotes');")
    or refuse "Cannot parse remotes in $settings."

    set -l matches
    set -l updates
    set -l names
    set -l ids
    for remote in $remotes
        # Paired names match [A-Za-z0-9_-]+. Location keys use them literally;
        # only the path of an external deep link is percent-decoded.
        set -l fields (string match -rg '^"([A-Za-z0-9_-]+)"\|(.*)$' -- "$remote")
        or refuse "Invalid remote name in $settings."
        set -l name $fields[1]
        set -l hex (string match -rg '^"SHA256:([0-9a-fA-F]{64})"$' -- "$fields[2]")
        or begin
            echo "Warning: skipping $name (missing or invalid fingerprint)." >&2
            continue
        end
        set -l id (string lower -- "$hex")
        test "$name" = "$id"; and continue
        set -a names $name
        set -a ids $id
        set -l old axome://$name/
        set -l new axome://$id/
        set -l where "instr(key, '$old') OR instr(value_json, '$old')"
        set -a matches "$where"
        set -a updates "UPDATE app_state SET key = replace(key, '$old', '$new'),
            value_json = replace(value_json, '$old', '$new') WHERE $where;"
    end
    for name in $names
        contains -- "$name" $ids; and refuse "Ambiguous remote: $name is also a target machine ID."
    end
    if not set -q matches[1]
        echo 'No remote aliases to migrate.'
        exit 0
    end

    cd -- "$data"; or refuse "Cannot enter $data."
    set -l where (string join ' OR ' $matches)
    set -l rows (sqlite3 -init /dev/null -bail -readonly server.db "SELECT count(*) FROM app_state WHERE $where;")
    or refuse 'Cannot inspect server.db.'
    if set -q _flag_dry_run
        echo "Dry run: would update $rows app_state rows in $data/server.db."
        exit 0
    end
    if test "$rows" = 0
        echo 'No matching app_state rows; nothing to migrate.'
        exit 0
    end

    # SQLite's backup includes committed WAL data. Never reuse a backup or its sidecars.
    set -l backup server.db.pre-machine-ids
    for suffix in '' -wal -shm -journal
        if test -e "$backup$suffix"; or test -L "$backup$suffix"
            refuse "Backup already exists: $data/$backup$suffix"
        end
    end
    sqlite3 -init /dev/null -bail -readonly server.db ".backup $backup"; or refuse 'Backup failed; server.db was not changed.'
    echo "Backed up server.db to $data/$backup."

    # A primary-key collision must roll back every remote, not discard preferences.
    sqlite3 -init /dev/null -bail server.db "BEGIN IMMEDIATE; $updates COMMIT;"
    or refuse 'Migration failed; no app_state changes committed.'
    echo "Updated $rows app_state rows in $data/server.db."
end 9>>"$data/service.lock"
