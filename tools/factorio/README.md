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

Belts come from a shared pool (`--budget`, `--income`) that tear-downs refund, standing in for an
engineer's inventory. When a tip is waiting and the pool is empty, a full branch nobody is short
of tears back and spills its items. It regrows when its machine starves, reconnecting to its old
outlet, and any belt built over the spill picks those items up.

Items also move without new paths:

- `--slosh`: a section of a full branch runs backwards for a few seconds, sometimes into a side
  stub that later feeds back in.
- `--turn`: a single belt turns to side-load a neighbour, usually a fold of its own path, which
  makes a cycle. These last seconds, or occasionally half a minute.
- `--cross`: inserters between neighbouring branches, turned around when the flow reverses, and
  splitters across parallel branches of the same item.
- `--sushi`: the chance those turns and inserters may join different items. Mixed-item inserters
  remove themselves after a minute or when they clog the target; left running, they pour in
  faster than a clog clears, which killed colonies. Splitters never mix for the same reason.

Wrong items at a dead end get washed back by a slosh, and after two tries thrown onto the ground.
All of this pauses until the first pack and whenever research stalls for 5 minutes, because chaos
during bootstrap often killed a colony before it started.

Three engine rules that shaped this:

- A belt side-loading an underground entrance only passes one lane, and an inserter's items may
  be on the other, so the path looks connected but never flows. Hyphae run straight behind
  every entrance.
- Drills mine everything in reach, and coal under iron jams an ore branch, so drills filter.
- The server overwrites its save on exit, so replays load `start.zip`, not `map.zip`.

## Loop colony

`slime/loops.py` replaces the tree of paths with closed belt loops. Every belt is always on a
cycle, so nothing dead-ends and a wrong item rides past until something takes it. A loop grows
by rerouting one edge a->b into a bulge a->a'->b'->b and shrinks by undoing one; a bulge can
tunnel under obstacles with undergrounds. Inserters take only what their machine needs. Output
inserters and drills are wired by script to one belt reading the whole loop, and run only while
the loop holds less than its quota of their item, so the back-pressure is in the engine.

    python3 -I slime/sweep.py runs/factorio/slime/sweepN/runs --seeds 1-8 --minutes 60
    python3 -I slime/summary.py runs/factorio/slime/sweepN/runs

`sweep.py` lists the variants; each is one flag on `loops.py` against the defaults. A run ends
by checking every belt's existence and direction against the game.

First sweep (8 maps, 60 min, after fixing the bugs two reviewers found):

- All loop variants kept all 8 colonies producing; median 530-830 packs against 308 for the
  hypha brain, which lost to base on all 8 maps.
- Upgrading a crowded loop to fast belts beat base on all 8 maps (median +192 packs).
- Splitting a long loop into loops joined by timed valves gained 350-700 packs on the 3 maps
  where it happened, and never triggered on the others.
- A tight belt budget lost on 7 of 8. Splitters never found a place to go.
- Variants that change random choices diverge by about ±300 packs per map even when the change
  never fires, so smaller differences mean nothing at 8 maps.

## Space platform

`slime/space.py` grows the loop colony on a Space Age platform parked in Nauvis orbit, making
space science with no void-powered buildings. It reuses `loops.py` (loops, bulges, gates, budding
and death) and changes the ground and the chain:

- **Floor.** There is none beyond the hub's starter square until the colony lays it: every tile
  it builds on gets foundation. As in the game, the floor stays one piece with no holes: a
  piece that would be cut off gets the shortest joining path, and enclosed empty tiles are filled
  (a collector facing into one goes first). A tile left empty for 30 s goes back to space if it's
  on the edge and taking it keeps the floor whole, dropping whatever lies on it. Floor stays
  under every underground's span, and is laid there before the undergrounds go down.
- **Food.** Collectors sit on the rim facing out, one chunk kind each, and seek open sky that no
  collector of their kind already sweeps. Their gated output inserters put chunks on the loop.
  Chunks only drift in from open space, so a collector goes once the platform has built over
  30% of the area in front of it.
- **Chain.** Crushers make iron ore, carbon and ice, an electric furnace makes plates, and
  assemblers make space science. Filtered inserters from the first loop, which rings the hub, feed
  science into the hub. The mod empties it every second and counts what arrived.
- **Power.** Solar panels, real. A panel gives 60 kW here, so a crusher needs about nine. A
  platform is one electric network, so there are no poles. Panels go anywhere they fit, rather
  inside than on the rim, and keep a tile clear of belts.
- **Cost (`--cost N`, off by default).** Growth is paid in iron plates: N per floor tile, 1 per
  belt, 20 per machine, 10 per panel, refunded when taken back. A filtered inserter stocks spare
  plates into the hub while the stock is under 300, and a low stock makes plates short, so
  furnaces and their supply grow.
- **Excess.** A loop holding twice its quota of something gets a filtered inserter that throws
  the surplus off the edge while the count stays high.

    SPACE=1 slime/run.sh runs/factorio/slime/space/a 1 60
    python3 -I slime/space.py runs/factorio/slime/space/a --port 27075 --minutes 60

First runs (3 seeds, 60 min): 4,300-4,600 packs delivered each, first pack at about 4 min, and
the game agreed with the model on every belt. Each colony ended with 27-31 collectors, 8
assemblers (the cap), 3 crushers, 1 furnace, about 57 panels and 1,450-1,800 floor tiles. Output
was capped by the assembler limit and four hub inserters, so it saturated much as the Nauvis
loops did; late in each run plates ran short and ice piled up. The caps are now 40 and 12.

With islands, boxed-in collectors retiring, no poles and the caps lifted (3 seeds, 60 min):
3,800-4,900 packs, every belt and underground intact. Colonies are smaller (680-1,320 floor tiles)
and churn more: 9-28 collectors per run were retired as the platform grew round them, and 0-2
islands sprouted per run. They still stop at 3 crushers and 1 furnace, with 10-12 assemblers
waiting on ingredients. Islands broke the game's rule that a platform is one piece and are gone.

With the floor whole and hole-free (3 seeds, 60 min, `game_floor` checked against the model):
3,200-4,170 packs, 850-1,490 floor tiles, 9-23 collectors. With `--cost 1`: 2,450-3,510 packs and
the stock held between 100 and 300 plates; furnaces grew to 3 on one seed of three.

Engine rules learned on the way:

- The collector's back two rows need floor and the four rows in front of it must be open space,
  so it always overhangs the rim.
- Chunks aren't entities; `LuaSpacePlatform.find_asteroid_chunks_filtered` lists them. A parked
  collector caught about 3 a minute, roughly 45% metallic, 35% carbonic and 20% oxide.
- An underground pair doesn't connect across empty space, so hops only tunnel under floor.
  `verify` also counts undergrounds without a partner, since directions alone miss that break.
- Scripted entities ignore floor and surface conditions (a stone furnace goes down fine), and
  scripted poles connect themselves. An inserter dropping over space destroys the item.
- Laying floor under an underground pair that was placed over empty space trips an engine
  assertion (`UndergroundBelt.cpp:1093`) and the server crashes. The brain writes each batch to
  `ops.jsonl.pending` before sending it, so a crash leaves the batch that caused it.
- `render.py` runs the client in a private headless Weston (`--desktop` to show it), so no
  window appears on S's desktop.
- Replays: `slime/replaycheck.py` replays a run's log on a headless server and matches the live
  pack counts exactly. A replay with any player in the game, single-player client or a client
  connected to the server, drifts on a platform: one crusher runs a tick behind from about tick
  2,460, and it compounds to a few percent of packs. Not screenshots, game speed, map generation
  or the character. Nauvis replays never showed it. So clips build exactly what the run built,
  but their production is only close. The mod logs `trace.txt` every 10 s during a replay to
  compare runs. A server overwrites the save it started from when it exits; give it a copy.
- Console commands run in the scenario, not the mod; `/colony {"c":"lua","src":...}` runs Lua with
  the colony's own storage.
