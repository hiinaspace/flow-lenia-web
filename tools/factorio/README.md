# Real-game reference for celltorio

`dump/` logs entities, statuses and production from a loaded save. `rigs/` builds the
unit scenes inside Factorio on its own surface and writes one JSON line per second.
Both run with no graphics or audio files, using a tarball extract in the gitignored
`runs/factorio` (`--exclude` png, ogg, jpg, webp is enough):

    steam-run factorio/bin/x64/factorio --config config.ini --mod-directory mods \
      --benchmark <any menu-simulation save>.zip --benchmark-ticks 110000 --disable-audio

`config.ini` points read-data at the extract and write-data at the run folder; output goes
to `script-output/`. `rigs_summary.py` prints what `crates/celltorio` checks against.
