# Real-game reference for celltorio

`dump/` logs entities, statuses and production from a loaded save. `rigs/` builds the
unit scenes inside Factorio on its own surface and writes one JSON line per second.
Both run with no graphics or audio files, using a tarball extract in the gitignored
`runs/factorio` (`--exclude` png, ogg, jpg, webp is enough):

    steam-run factorio/bin/x64/factorio --config config.ini --mod-directory mods \
      --benchmark <any menu-simulation save>.zip --benchmark-ticks 110000 --disable-audio

`config.ini` points read-data at the extract and write-data at the run folder; output goes
to `script-output/`. `rigs_summary.py` prints what `crates/celltorio` checks against.

## Slime colony

`slime/` grows a red-science colony in the real game. `brain.py` runs outside Factorio and
talks to a headless server over RCON; Factorio owns items, crafting and research. Every op is
logged with the tick it ran on, and `render.py` replays that log in the graphical client.

    slime/run.sh runs/factorio/slime/a 1            # new map and server, map seed 1
    python3 -I slime/brain.py runs/factorio/slime/a --seed 1 --minutes 40
    kill $(cat runs/factorio/slime/a/server.pid)
    python3 -I slime/render.py runs/factorio/slime/a a.mp4 --seconds 60

These need the full tarball with graphics, by default at `~/.cache/factorio-dev/factorio`
(`FACTORIO` overrides it). The headless parts need no graphics.

Each machine input grows a hypha of belts backwards from itself until it can connect: a drill
on ore, a splitter or filter inserter tapping a belt with the item, or a producer it buds at
its tip. A starved machine whose supply is already working flat out side-loads a new hypha
into its branch, which buds another producer. Machines use void energy, so there are no poles.

Three engine rules that shaped this:

- A belt side-loading an underground entrance only passes one lane, and an inserter's items may
  be on the other, so the path looks connected but never flows. Hyphae run straight behind
  every entrance.
- Drills mine everything in reach, and coal under iron jams an ore branch, so drills filter.
- The server overwrites its save on exit, so replays load `start.zip`, not `map.zip`.
