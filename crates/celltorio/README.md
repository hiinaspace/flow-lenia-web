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

## Results, 200x120 tiles, lab wants 2 packs/s, 40 min

| Seed | Packs/s | Machines | Vein / MST | Items rotted |
|--:|--:|--:|--:|--:|
| 1 | 1.24 | 96 | 1.44 | 18% |
| 2 | 1.31 | 88 | 1.87 | 26% |
| 3 | 1.38 | 83 | 1.61 | 21% |
| 4 | 1.48 | 111 | 1.75 | 11% |
| 5 | 1.52 | 117 | 1.54 | 8% |
| 6 | 1.57 | 137 | 1.63 | 10% |

Physarum's tuned networks reach 1.05-1.56 x MST (Tero 2010), for scale.

Machine counts overshoot the recipe ratio: coal drills are about 5x what the rate needs, gears 1.5-9x, and
furnaces 1-2x. Science and iron and copper drills land closer. Nothing kills coal drills, as coal is always wanted
somewhere, so surplus rots instead of clogging. This is the main known fault.

Disturbances at 30 min, two seeds each, read from the check output:

| Scene | Seed | What happens | At the end of the run |
|---|--:|---|---|
| `lab-shut` for 5 min | 1 | 40 clog deaths run up the chain | 0.97 packs/s and climbing |
| `lab-shut` for 5 min | 2 | 34 clog deaths | 1.64 packs/s |
| `lab-move` | 1 | Output dips to 0.76, about 12 min to recover | 1.25 packs/s |
| `lab-move` | 2 | Was in a slump at the move; recovers | 1.36 packs/s |
| `iron-out` | 1 | Falls to 0.26, then drills arrive at the far patch | 1.23 packs/s |
| `iron-out` | 2 | Doesn't recover in 20 min | 0.04 packs/s |

Speed, one core, no rendering: about 1.3 ms/tick at 25 min with 79 machines and 2445 items, so about 13x realtime.
