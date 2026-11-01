# Celltorio greybox

Hand-authored early Factorio, off-grid, with evolution and randomness off. The question
is whether the concepts hold before anything is searched or evolved.

    nix-shell --run 'cargo run --release -p celltorio -- check'      # all gates
    nix-shell --run 'cargo run --release -p viewer --bin celltorio-view'
    nix-shell -p ffmpeg --run './target/release/celltorio video out.mp4 coal-cut'

Scenes: `baseline`, `coal-cut`, `lab-shut`, `carrier-stop`. Other commands: `sweep` (physical
belt across softness), `swap` (physical belt in the city), `bench`, `poll`.

## What's in it

Integer inventories, a ledger that must balance, fixed 60 Hz ticks, belts as lane queues,
72-tick inserters, burner fuel, an electric network, depleting ore patches, pollution on
2-tile cells, and one motile carrier whose deliveries are real. Any belt can be swapped
for 2D discs in a prescribed flow. `soft` and `render` read the world and can't change it, so
the machine and organism views show one trace.

## Reference: the real game

`tools/factorio` runs title-screen saves and unit rigs headless in Factorio 2.1.24.

| Title save | Player entities | Belts | Items on belts | Inserters | Assemblers | Furnaces | Drills |
|---|--:|--:|--:|--:|--:|--:|--:|
| burner-city | 100 | 50 | 17 | 15 | 0 | 10 | 16 |
| early-smelting | 623 | 379 | 1235 | 52 | 5 | 16 | 40 |
| mining-defense | 1133 | 520 | 933 | 142 | 3 | 52 | 57 |
| lab | 2644 | 1131 | 4717 | 271 | 62 | 47 | 111 |

Rigs gave rules that recipe arithmetic can't: a blocked furnace fills to 100 plates, assemblers
stop at 3-4 items, a machine with full output takes no more ingredients, and only pollution
above the floor diffuses. Rates agreed before these were added; transients didn't.

| Check | Real game | Greybox |
|---|--:|--:|
| Chain packs/s; iron furnace at half speed | 0.1; 0.078125 | same |
| Packs by 1340 s | 132 | 133 |
| Science fires for this long after copper is cut | 175 s | 179 s |
| Plates made before a blocked chain stops | 122 | 128 |
| 1 drill, 2 furnaces: plates by 300 s (first furnace) | 143 (91) | 143 (91) |
| Inserter-fed dead-end belt: stuck at, items held | 91 s, 79 | 95 s, 80 |
| Pollution total at 30 min, 100 PU/min, 32-tile cells | 1279 | 1226 |

## Physical belt

100 settings of width, stiffness and drag, against the discrete belt's fill, release and stall:
14 pass, in a band around stiffness >= 0.3 with drag 0.1-0.3. In the city, with the lab shut:

| Copper belt | Packs/s | Items when full | Smelter stops after |
|---|--:|--:|--:|
| Discrete | 0.4 | 157 | 759 s |
| In band | 0.4 | 169 | 783 s |
| Mushy | 0.4 | 841 | 2840 s |
| Wide | 0.4 | 781 | 2972 s |

Normal running can't tell these apart, since these belts run well below capacity. Back-pressure can.

## Scale, single CPU core

| Cities | Entities | Field cells | Logistics ms/tick | Soft bodies ms/tick | Times realtime |
|--:|--:|--:|--:|--:|--:|
| 1 | 62 | 3150 | 0.006 | 0.001 | 2890 |
| 100 | 6200 | 72504 | 0.26 | 0.14 | 65 |
| 1024 | 63488 | 622592 | 2.5 | 1.4 | 6.7 |

40,396 jammed items: 0.19 ms/tick discrete, 0.54 physical. These cities don't interact, and rendering
isn't included. A 2644-entity Factorio save ran at 0.088 ms/tick, for comparison.

## Design review

| Recommendation | From | Disposition |
|---|---|---|
| Don't build two full backends first; one engine, then swap one belt | Astra | Adopted |
| Pass criteria live in transients and blocking, not steady rates | Fable, Astra | Adopted; the rigs proved it |
| Real-game traces only if needed | Both | Rejected once S supplied the build: cheap, and it found the buffer rules |
| Unit scenes U1-U6 with worked numbers | Fable | Adopted |
| Back-pressure runs up a compressed belt as a 16 s wave | Fable | Rejected: a compressed lane stops at once, in the game too |
| Fixed ticks independent of rendering | Astra | Adopted |
| Same trace in machine and organism views; real carrier | Astra | Adopted |
| Scripted perturbations for a lively scene | Fable | Adapted: separate labelled runs plus an unscripted baseline |
| Pollution on 2-tile cells, D matched | Fable | Adopted; floor rule measured from the game |
| Biters out of the first vignette | Fable | Adopted |
| Kill the mod idea | Fable | Rejected: `local_effect` works; it's S's call |

# Sprawl

The same chain with nothing placed: the recipes and rates above, on a world where
machines arrive as seeds and veins grow from traffic. It's a separate module, so the
checks above still describe the greybox. Same integer ledger, checked at every report.

    nix-shell --run 'cargo run --release -p viewer --bin sprawl-view'
    nix-shell --run 'cargo run --release -p celltorio -- sprawl check'
    nix-shell -p ffmpeg --run './target/release/celltorio sprawl video out.mp4 grow 1'

Scenes: `grow`, `lab-shut`, `lab-move`, `iron-out`.

| Rule | How it works | Borrowed from |
|---|---|---|
| Routing | Items walk down a travel-time map to whoever is hungry, re-solved about once a second | Avoids stale trails, the main pheromone failure |
| Veins | Full tube is 4-20x faster than bare ground, depending on how rough the ground is; items prefer it, so flows merge | Desire paths (Foundation), Physarum |
| Thickening | Traffic adds tube, saturating; tube decays; thin tube loses a flat amount too | Tero 2010; mycelial recycling |
| Piles | Stuck items push tube towards where they want to go and send out tips | S's rule; hyphal tips |
| Settling | A seed burns a reserve; it accepts worse sites as the reserve falls, then cures and is fixed | Barnacle larvae (Elkin 2007) |
| Site quality | Travel time to each input, so a vein makes a far source close | |
| Budding | A queue at the mouth fills a larder; a full larder leaves as a seed carrying those items | S's rule |
| Overproduction | Nobody buds while their product lies unused, anywhere | Systemic repression in roots (Lima 2010) |
| Death | Output stuck 90 s, or starved 150 s; the body returns to the ground as items | S's rule |
| Back-pressure | With no taker anywhere, a machine holds its output | Factorio |

Notes on sources are in `research_notes/Organic logistics/` (local, untracked).

Items are solid. An item queues behind its own kind and jostles past others, so one
queue can't gridlock the rest. Routing maps also read recent traffic: another item's
stream slows a route and an item's own stream speeds it, so a shared corridor sorts
into lanes.

## Results, 200x120 tiles, lab wants 2 packs/s, 40 min

| Seed | Packs/s | Machines | Vein / MST | Items rotted |
|--:|--:|--:|--:|--:|
| 1 | 0.95 | 89 | 2.09 | 15% |
| 2 | 0.40 | 122 | 2.38 | 12% |
| 3 | 1.09 | 116 | 2.04 | 10% |
| 4 | 1.26 | 106 | 2.45 | 10% |
| 5 | 1.49 | 125 | 1.79 | 14% |
| 6 | 0.48 | 78 | 2.11 | 25% |

Before items were solid the same seeds gave 1.24-1.57 packs/s at 1.44-1.87 x MST, so
solid items cost throughput, reliability and network length. Physarum's tuned networks
reach 1.05-1.56 x MST (Tero 2010), for scale.

Lanes at 25 min, four seeds: the share of traffic belonging to the main item of its
cell is 0.92-0.96 with streams repelling. With them ignoring each other it is 0.82-0.95
in the three colonies that survived. The share of traffic with another stream within
1.5 tiles falls from 0.78-0.88 to 0.45-0.56: streams mostly separate rather than run
alongside each other. Corridors with parallel lanes do appear, but this is not a main
bus.

Machine counts overshoot the recipe ratio. Coal drills are 5-20x what the rate needs,
and gears and furnaces are often several times over. This is the main known fault.

Disturbances at 30 min, two seeds each, read from the check output:

| Scene | Seed | Packs/s before | Lowest after | At 48 min |
|---|--:|--:|--:|--:|
| `lab-shut` for 5 min | 1 | 1.04 | 0 | 1.28 |
| `lab-shut` for 5 min | 2 | 1.41 | 0 | 1.67 |
| `lab-move` | 1 | 1.04 | 0.66 | 1.00 |
| `lab-move` | 2 | 1.41 | 0.17 | 0.17, not recovered |
| `iron-out` | 1 | 1.04 | 0.03 | 0.03, not recovered |
| `iron-out` | 2 | 1.41 | 0.85 | 1.84 |

## Speed

0.8-1.8 ms per tick with up to about 8,800 items on one core, without rendering.

# Frontier

Open ground with no lab and no machines, and one constructor cell. It mines ore by hand,
calls items to itself, crafts, and throws spores out of its own inventory. It can build
labs. Packs in labs buy research.

    nix-shell --run 'cargo run --release -p viewer --bin sprawl-view -- --brain planner'
    nix-shell --run './target/release/celltorio sprawl frontier run 2400 planner 1 6'
    nix-shell -p ffmpeg --run './target/release/celltorio sprawl frontier video out.mp4 2400 planner 3'

Brains are `planner`, `chemotaxis`, `both` and, in the viewer, `keys`. They live in
`brain.rs`, outside the sim, and all they can do is send `Orders`, so an outside AI can
take the same seat. The planner reads the whole map and works down a build order. The
chemotaxis brain only knows what's within 40 tiles, ore it can smell, and the gradients
of the item maps, and it plants wherever it happens to be.

| Tech | Packs | Gives |
|---|--:|---|
| automation | 10 | gear and science cells; until then packs are crafted by hand |
| spore casting | 30 | labs spend 2 packs to throw a spore of whatever is shortest |
| phagocytes | 50 | labs spend a pack on a killer, sent at the least busy maker of the item rotting fastest |
| logistics | 40 | items run faster in veins |
| mining speed | 100 x level | drills 10% faster, repeats |

Automation costs what it does in Factorio; the other costs are chosen. A lab takes a
pack every 5 s, and a chain short of something casts upstream on its own: an idle lab
asks for science, starving science asks for gears, and so on.

## Results, 6 seeds unless noted, 40 min

| Run | Automation | Packs/s | Labs | Items rotted | Reached |
|---|--:|--:|--:|--:|---|
| planner | 9-15 min | 0.83-1.27 | 15-24 | 10-19% | everything, mining speed 1-2+ |
| planner, no killers | | 0.94-1.19 | 24 | 10-19% | the same |
| planner and chemotaxis together | | 1.12-1.54 in 5 seeds, 0.04 in one | 24, 3 in the failure | 10-12%, 46% | everything, 2 techs in the failure |
| chemotaxis alone, 4 seeds, 30 min | 12-20 min | 0.10-0.32 | 1-3 | 11-15% | spore casting or phagocytes |

Killers make no measurable difference to waste or output, and coal drills still reach
20-30. They look right but don't yet do the job.

## Tuning

`sprawl tune` searches 29 settings with the cross-entropy method, playing each candidate
through 45 minutes under the planner. The score is authored, not measured from the game:
2 packs/s, machine counts in the recipe's ratios, automation by 8 min, four techs by
25 min, 45 s from an item being made to being used, little rot, and output that survives
losing the starter iron at 40 min. It is judged halfway from the mean to the worst seed.

Six generations of 16 candidates on 2 seeds each. Two seeds is mostly noise: the same
settings scored 0.25 and 1.27 packs/s in one generation. The search's own winner lost to
the starting settings on its held-out seeds because one seed fell to 0.13 packs/s. The
centre of the final distribution was steadier, so `Params::tuned()` uses that, picked on
12 further seeds and then tested on 12 unseen seeds to 60 min. `frontier()` uses it;
gardens keep `Params::default()`.

| 12 unseen seeds | Start | Tuned |
|---|--:|--:|
| Packs/s, 30-40 min, median (worst-best) | 0.80 (0.38-1.29) | 1.27 (1.03-1.43) |
| Packs/s, 42-60 min, starter iron gone | 1.14 (0.84-1.59) | 1.48 (1.18-1.85) |
| Automation, median | 640 s | 551 s |
| Four techs, median | 1542 s | 1340 s |
| Items rotted | 16% | 10% |
| Seconds an item is on the ground | 162 | 126 |
| Machine counts against ratios, mean log error | 1.35 | 1.41 |
| Vein length against spanning tree | 1.49 | 1.98 |

Tuned beats start on packs in all 12. The values rounded for `tuned()` made 1.03-1.74
packs/s at 40-45 min on 12 more seeds. A further 6 seeds that had collapsed one candidate
gave 1.04-1.77.

What it didn't fix is more useful than what it did:

- **Sloshing is not a throughput setting.** Items still wait about 2 min against a 45 s
  target, and no setting got near it.
- **Machine ratios don't respond to these settings at all.** At 1.27 packs/s tuned
  colonies run about 2x the science cells, 3-5x the drills, 5x the furnaces and 13x
  the gears the recipes need. That points at the planner's `shortage()`, which reads a
  machine waiting on delivery as a shortage of machines, rather than at the veins.
- **No main bus, though `crowd` gets partway.** It is how much streams repel each other.

| `crowd`, otherwise tuned | Packs/s | Streams alongside another | Cell's items all one kind | On the ground |
|---|--:|--:|--:|--:|
| 0 | 1.00 | 90% | 80% | 142 s |
| 2.6 | 1.27 | 56% | 93% | 126 s |
| 8 | 1.23 | 39% | 96% | 148 s |

Without repulsion, streams do bundle, but they mix rather than run as lanes, and it costs
a fifth of the output.

The search also nearly switched off `stick` and `ridge`, the traffic memory added to make
lanes. Faster budding (`bud_every`, rank correlation with packs -0.52), keeping more
`kin_max` and `drill_keep`, and longer `rot` went with better colonies, but these
correlations share 90 noisy candidates and the search's own drift, so treat them as hints.

# Nests

A prototype, off unless asked for. Four nests at fixed sites on the frontier map eat
pollution and send biters at whatever is polluting. `src/sprawl/biters.rs` lists which
numbers come from the game's data and which don't.

    nix-shell --run './target/release/celltorio sprawl frontier biters 2400 fringe 1 4'
    SPRAWL_BITERS=fringe nix-shell -p ffmpeg --run './target/release/celltorio sprawl frontier video out.mp4 2400 planner 1'

Settings are `weather`, `fringe`, `kill`, `fringe-notrail`, `fringe-guards` and
`kill-guards`. They differ in how many bites a biter lands before it's spent: 1, 4 or 40.

| 40 min, seeds 1-4 | Packs/s, 30-40 min | Packs in all | Machines lost | Spawned per min |
|---|--:|--:|--:|--:|
| no nests | 1.24, 1.48, 0.74, 1.36 | 1217, 1812, 571, 1711 | 0 | |
| weather | 1.43, 1.27, 0.46, 1.29 | 1404, 1578, 399, 1524 | 23, 23, 26, 21 | 33-35 |
| fringe | 1.24, 1.48, 0.38, 1.45 | 1295, 1790, 353, 1394 | 138, 143, 57, 105 | 22-34 |
| kill | 0.15, 0.15, 0.05, 0.07 | 121, 118, 38, 205 | 158, 179, 107, 216 | 5-12 |
| fringe, killers hunt biters | 1.32, 1.40, 0.48, 1.08 | 1240, 1493, 412, 1038 | 93, 80, 64, 64 | 22-34 |
| kill, killers hunt biters | 0.16, 0.15, 0.05, 0.21 | 124, 118, 38, 304 | 149, 177, 107, 173 | 5-21 |
| fringe, trail ignored | 0.79, 1.52, 1.75, 1.34 | 891, 1725, 1566, 1399 | 116, 132, 136, 123 | 31-34 |

- **The setting does what it says.** Weather and fringe cost nothing that four seeds can
  resolve. Kill leaves colonies with 13-37 machines at 40 min, and one seed hit zero. They can't
  die for good, because labs and the constructor can't be bitten.
- **It is raids, not flicker.** Under fringe, machines fall in bursts with quiet minutes
  between them, as groups leave after gathering for 1 to 10 min. Variance over mean of
  losses per minute is 5-9, about 2 under weather, 7-29 under kill.
- **Damage lands on the edge.** Under fringe the machine that dies is further from the
  colony's centre than 62-68% of the others on average, and about half are in the outer
  quarter. Killers move that to 70-85% and 60-81%.
- **The trail changes nothing measurable.** Biters that ignore it lose the colony as many
  machines, and trail is no more concentrated. It's a record of the routes, though a
  legible one. Smell picks the route.
- **Killers have a job here.** They shoot 180-536 biters for 23-41 packs, but packs are
  lower in 3 of 4 seeds. Under kill they only help if research reaches them before the
  first big raid, and only 1 seed in 4 did.
- **Pollution barely sets the pressure.** A working colony feeds nests all they can spend:
  they use about 160 of the 460-900 pollution a minute it makes, so the game's spawn
  cooldown sets the rate. Pollution only limits nests once a colony is nearly dead.

Seed 3 made 353 packs under fringe and 1566 when the trail was ignored, on no change that
should matter, so differences this size between settings say little. Raids also start at
10-15 min, when a colony has 30 machines, far sooner than in the game: the map is small,
so pollution reaches nests quickly.
## Laid belts (experiment)

The constructor can pay for trunks instead of leaving all transport to item pressure.
`brain_belts.rs` wraps the planner: a machine short of an input or backing up gets a
4-connected tile route, from a uniform-cost search (A* with no heuristic, because the
goal is a set of tiles) to the nearest maker, taker or trunk of that item. The cell gathers
the plates and throws a spore that lays the route. Trunks are one tile wide, don't spread
or thicken with use, and fade over about 20 min with no traffic. Other items see a trunk
only as something slow to cross, so streams keep to their own. Off unless asked for.

    nix-shell --run './target/release/celltorio sprawl belts 2400 trunks-thin 1 4 out/'
    nix-shell -p ffmpeg --run './target/release/celltorio sprawl frontier video out.mp4 2400 trunks-thin 3'

Modes are `trunks` (full pressure growth), `trunks-thin` (0.35x), `trunks-only` (0.1x),
and the same with `tunnels`.

From the game's data: 1.5 iron plates a tile (1 plate + 1 gear for 2 belts), 17.5 plates
an underground pair, ends up to 5 tiles apart, and the 10-tile reach a cell has into a
furnace. Hand-set: trunk level, fade, turn and crossing preferences, 30% of plates as the
most belts may take, and time spent gathering.

40 min, seeds 1-4, per seed. Items on trunk is the share of moving items on their own.

| | Plain | `trunks` | `trunks-thin` | `trunks-only` |
|---|--:|--:|--:|--:|
| Packs/s, 30-40 min | 1.24 1.48 0.74 1.36 | 1.28 1.18 1.11 0.83 | 0.76 1.00 1.05 0.52 | 0.04 0.77 0.02 0.82 |
| Items on trunk | - | 3 16 10 5% | 19 6 11 19% | 10 36 0 23% |
| Vein width, tiles | 19 18 20 19 | 14 16 17 12 | 8 11 9 7 | 3 4 2 6 |
| Vein length / spanning tree | 2.1 2.0 2.3 2.4 | 3.1 3.1 3.5 3.0 | 3.2 2.7 3.1 2.7 | 1.5 2.5 2.1 3.1 |
| Mixed-stream area, tiles | 802 662 1054 867 | 562 819 713 608 | 589 575 425 446 | 179 408 52 870 |
| Purity | .95 .97 .92 .93 | .96 .96 .95 .94 | .92 .94 .95 .93 | .95 .95 .98 .92 |
| Seconds on the ground (stock / rate) | 120 174 149 155 | 148 182 187 99 | 123 157 147 111 | 104 106 187 155 |
| Age when eaten, s | 58 78 119 83 | 76 103 114 52 | 66 87 77 90 | 74 59 133 106 |
| Plates on belts | - | 23 20 21 24% | 20 12 18 28% | 30 27 35 20% |

- **It looks like a base and costs about a third of the output.** `trunks-thin`
  survives all four seeds and shows ruled ribbons with veins between them, at 0.52-1.05
  packs/s against 0.74-1.48, medians 0.88 and 1.30.
- **Most traffic still isn't on the trunks.** Even at `trunks-thin` it's at most a fifth.
  The ribbons are a drawn overlay on laid tube, so the picture flatters how much of the
  transport they do. Long coal lines stand nearly empty beside a busy vein.
- **Pressure nearly off collapses half the time**: 4 of 8 runs over two variants, on
  different seeds, so starting belts earlier didn't fix it. Why isn't established.
- **Tunnels don't earn their cost yet.** On the two `tunnels-only` seeds that survived
  there were 3 and 15 pairs and 0.67 and 0.61 packs/s, against 0.77 and 0.82 without.
  Crossings were never the limit: 8-25 at-grade tiles in a whole colony.
- **Budding still overbuilds**, and the piles of gears and plates around science remain.

# Slag and holding back

Two more switches, off by default. `slag_every: 4` makes every fourth furnace batch take an
extra ore and leave slag, after Nullius and SeaBlock (`runs/modnets/report.md`, not in git).
A furnace holding four stops until the constructor builds a pit, and a filling pit turns
into firm ground. `mouth`, `cap` and a long `rot` make machines hold output while veins are
full, with nothing spoiling. `sprawl fixture` checks that a jam reaches the drills, loses
nothing and clears. Settings are JSON, passed by `SPRAWL_PARAMS` or `sprawl compare`.

| 12 unseen seeds, 60 min | Packs/s mean | Median | Better than tuned | After iron is gone | Stock / rate | Rot |
|---|--:|--:|--:|--:|--:|--:|
| Tuned | 1.18 | 1.16 | | 1.40 | 129 s | 11% |
| Holding, settings sampled for it (`r02`) | 1.21 | 1.14 | 7 | 1.59 | 178 s | 0 |
| Slag | 1.32 | 1.43 | 6 | 1.66 | 118 s | 9% |
| Holding and slag | 1.26 | 1.43 | 8 | 1.68 | 169 s | 0 |

- **Holding is viable once it has its own settings.** With tuned settings it lost 0.28 packs/s,
  2 of 12 seeds better. 24 random settings on 4 seeds, then the top three on 12 fresh seeds, found
  `r02`. It changes capacity, mouth, clog time, budding and `half` together, so this doesn't
  isolate rot. Differences this size are within noise: comparable, not proven equal. Stock / rate
  is what's on the ground over what's made, not a measured delivery time.
- **Slag has no output cost we can detect, but can go badly.** Seed 405 reaches 40 min with no
  iron drills at all and 76 cells. On seeds 401-406 slag colonies are smaller in all six and made
  fewer packs in five. It may be furnaces stopped by slag backing up ore until drills die of
  clogging, but that's untested.
- **Overbuilding isn't one bug.** Asking machines to be busy before budding, or makers flat out
  before adding more, cuts machines and packs together. The colony sits at about 130 machines per
  pack/s against 36 from the recipes. With budding off, the planner holds near the recipe ratios
  at 0.2 packs/s and 55-75 machines per pack/s, but it builds only about 11 machines. Why large
  colonies are less efficient isn't settled.

Nothing here has been tested against what someone actually likes to watch.
