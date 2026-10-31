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
