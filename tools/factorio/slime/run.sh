#!/bin/sh
# run.sh <run dir> <seed> <port offset>: new map and headless server for one colony. Prints the server pid.
set -e
F=${FACTORIO:-$HOME/.cache/factorio-dev/factorio/bin/x64/factorio}
HERE=$(cd "$(dirname "$0")" && pwd)
RUN=$1; SEED=$2; OFF=${3:-0}
mkdir -p "$RUN/mods" "$RUN/data"; RUN=$(cd "$RUN" && pwd)
rm -rf "$RUN/mods/slime_colony" "$RUN/data/saves"; cp -r "$HERE/mod/slime_colony" "$RUN/mods/"
# SPACE=1 turns on the Space Age expansion, for space.py
SA=$([ -n "$SPACE" ] && echo true || echo false)
cat > "$RUN/mods/mod-list.json" <<J
{"mods":[{"name":"base","enabled":true},{"name":"slime_colony","enabled":true},{"name":"space-age","enabled":$SA},{"name":"quality","enabled":$SA},{"name":"elevated-rails","enabled":$SA}]}
J
cat > "$RUN/config.ini" <<J
[path]
read-data=__PATH__executable__/../../data
write-data=$RUN/data
J
cat > "$RUN/mapgen.json" <<J
{"autoplace_controls":{"enemy-base":{"frequency":0,"size":0,"richness":0}},"cliff_settings":{"richness":0},"seed":$SEED}
J
cat > "$RUN/server.json" <<J
{"name":"p","description":"","visibility":{"public":false,"lan":false},"auto_pause":false,"auto_pause_when_players_connect":false,"require_user_verification":false,"autosave_interval":0}
J
"$F" -c "$RUN/config.ini" --mod-directory "$RUN/mods" --map-gen-settings "$RUN/mapgen.json" --create "$RUN/map.zip" >"$RUN/create.log" 2>&1
# The server overwrites its save on exit, and replays need the map as created.
cp "$RUN/map.zip" "$RUN/start.zip"
nohup "$F" -c "$RUN/config.ini" --mod-directory "$RUN/mods" --start-server "$RUN/map.zip" --server-settings "$RUN/server.json" \
  --rcon-password p --rcon-bind 127.0.0.1:$((27015+OFF)) --port $((34300+OFF)) >"$RUN/server.log" 2>&1 </dev/null &
echo $! > "$RUN/server.pid"
