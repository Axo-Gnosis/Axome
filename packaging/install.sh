#!/bin/sh
# Install this portable bundle under $PREFIX (default /usr/local); rerun to update.
set -e
src="$(cd "$(dirname "$0")" && pwd)"
name="$(ls "$src/bin")"
prefix="${PREFIX:-/usr/local}"
dest="$prefix/lib/$name"

mkdir -p "$dest" "$prefix/bin"
for dir in bin libexec lib share; do
  if [ -d "$src/$dir" ]; then cp -r "$src/$dir" "$dest/"; fi
done
ln -sf "$dest/bin/$name" "$prefix/bin/$name"
echo "Installed $prefix/bin/$name"

unit="$src/$name.service"
if [ -f "$unit" ]; then
  if [ "$(id -u)" -eq 0 ] && [ "$prefix" = "/usr" ]; then
    unit_dir="/usr/lib/systemd/user"
  else
    unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
  fi
  if mkdir -p "$unit_dir" 2>/dev/null && sed "s|/usr/bin/$name|$prefix/bin/$name|g" "$unit" >"$unit_dir/$name.service" 2>/dev/null; then
    echo "Installed systemd user unit $unit_dir/$name.service"
  else
    echo "Skipped the systemd user unit: cannot write to $unit_dir"
  fi
fi
