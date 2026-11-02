#!/usr/bin/env python3
"""A loop colony on a space platform parked in Nauvis orbit.

The loop brain at heart: closed belt loops, outputs gated by a circuit read of the loop, machines
budding where an item is short. What changes is the ground. There is none until the colony lays it:
every tile it builds on gets platform foundation, kept as one piece with no holes as the game
requires, and an empty edge tile is taken back after a while, dropping whatever lies on it into space. Collectors sit on the rim and catch the asteroid chunks
drifting past; crushers turn chunks into iron ore, carbon and ice; furnaces and assemblers make space
science, and inserters feed it into the hub, which the mod empties. Power is real: solar panels, added as
the machines need them; a platform is one electric network, so there are no poles.

    space.py <run dir> [--seed N] [--minutes M] [--port P] [flags]
"""
import collections
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from loops import CYCLE, DIR, N, VEC, Colony, Loop, Machine, add, parser, run  # noqa: E402

PACK = "space-science-pack"
CHUNKS = ["metallic-asteroid-chunk", "carbonic-asteroid-chunk", "oxide-asteroid-chunk"]
FURNACE, ASM, CRUSHER, COLLECTOR, SINK = "electric-furnace", "assembling-machine-2", "crusher", "asteroid-collector", "hub-sink"
RECIPE = {
    PACK: (ASM, ["iron-plate", "carbon", "ice"]),
    "iron-plate": (FURNACE, ["iron-ore"]),
    "iron-ore": (CRUSHER, ["metallic-asteroid-chunk"]),
    "carbon": (CRUSHER, ["carbonic-asteroid-chunk"]),
    "ice": (CRUSHER, ["oxide-asteroid-chunk"]),
}
CRUSHING = {"iron-ore": "metallic-asteroid-crushing", "carbon": "carbonic-asteroid-crushing", "ice": "oxide-asteroid-crushing"}
KW = {CRUSHER: 540, FURNACE: 180, ASM: 150, COLLECTOR: 72}
MACHINE_COST, PANEL_COST = 20, 10  # in iron plates, with --cost; a belt is 1 and a tile of floor --cost
PANEL_KW = 60  # the platform's solar-power property is 100 in Nauvis orbit
INSERTER_KW = 15
FLOOR, SPACE = "space-platform-foundation", "empty-space"


class Platform(Colony):
    PACK, RECIPE, ORE_OF = PACK, RECIPE, {}
    ITEMS = CHUNKS + ["iron-ore", "iron-plate", "carbon", "ice", PACK]
    SIZE = {ASM: 3, FURNACE: 3, CRUSHER: 3, COLLECTOR: 3, SINK: 0}
    RAW = set(CHUNKS)
    LAB, DRILL = SINK, COLLECTOR

    def __init__(self, *a):
        super().__init__(*a)
        self.floor, self.base_floor = set(), set()
        self.idle_floor = {}
        self.panels = []
        self.tosses = {}
        self.exterior = set()
        self.open_at, self.open_dist = -1e9, {}

    # ---- the ground
    def sync_floor(self):
        """Foundation under everything built, kept as one piece with no holes, as the game requires.
        A tile left empty for a while goes back to space if it's on the edge and the floor stays whole."""
        want = {t for t, c in self.occ.items() if c["kind"] != "void" and not c.get("nofloor")} | self.base_floor
        # an underground pair stops connecting if the floor under its span goes
        for t, c in self.occ.items():
            if c["kind"] == "under" and t in self.nxt:
                u = self.nxt[t]
                d = abs(u[0] - t[0]) + abs(u[1] - t[1])
                if d > 1:
                    step = ((u[0] - t[0]) // d, (u[1] - t[1]) // d)
                    want |= {add(t, step, k) for k in range(1, d)}
        new = want - self.floor
        new |= self.bridges_to(self.floor | new)
        whole = self.floor | new
        outside = self.outside(whole)
        holes = set()
        for x in range(min(t[0] for t in whole), max(t[0] for t in whole) + 1):
            for y in range(min(t[1] for t in whole), max(t[1] for t in whole) + 1):
                if (x, y) not in whole and (x, y) not in outside:
                    holes.add((x, y))
        for t in holes:
            c = self.occ.get(t)
            if c and (c["kind"] == "void" or c.get("nofloor")):
                self.clear_sky(t)  # its owner faces enclosed space now; it goes, and the hole fills next time
            else:
                new.add(t)
        if new:
            new = sorted(new)
            self.op("tile", FLOOR, *[v for t in new for v in t])
            self.floor |= set(new)
            self.stock -= self.opts.cost * len(new)
            self.counts["floor_laid"] += len(new)
            outside = self.outside(self.floor)
        for t in want:
            self.idle_floor.pop(t, None)
        gone = []
        for t in sorted(self.floor - want):
            since = self.idle_floor.setdefault(t, self.tick)
            if self.tick - since < self.opts.retract or not any(add(t, v) in outside for v in VEC.values()):
                continue
            if self.simple(t):
                self.floor.discard(t)
                outside.add(t)
                gone.append(t)
                del self.idle_floor[t]
        if gone:
            self.op("tile", SPACE, *[v for t in gone for v in t])
            self.stock += self.opts.cost * len(gone)
            self.counts["floor_taken"] += len(gone)
        self.exterior = outside

    def outside(self, floor):
        """Empty tiles joined to the space beyond the platform's bounding box."""
        x0, x1 = min(t[0] for t in floor) - 1, max(t[0] for t in floor) + 1
        y0, y1 = min(t[1] for t in floor) - 1, max(t[1] for t in floor) + 1
        seeds = [(x, y) for x in range(x0, x1 + 1) for y in (y0, y1)] + [(x, y) for x in (x0, x1) for y in range(y0, y1 + 1)]
        seen = set(seeds)
        queue = collections.deque(seeds)
        while queue:
            t = queue.popleft()
            for v in VEC.values():
                q = add(t, v)
                if q not in seen and q not in floor and x0 <= q[0] <= x1 and y0 <= q[1] <= y1:
                    seen.add(q)
                    queue.append(q)
        return seen

    def simple(self, t):
        """Taking t away leaves its floor neighbours joined within the 3 by 3 around it."""
        near = [add(t, v) for v in VEC.values() if add(t, v) in self.floor]
        if not near:
            return False
        window = {(t[0] + x, t[1] + y) for x in (-1, 0, 1) for y in (-1, 0, 1)} & self.floor - {t}
        seen, queue = {near[0]}, [near[0]]
        while queue:
            q = queue.pop()
            for v in VEC.values():
                r = add(q, v)
                if r in window and r not in seen:
                    seen.add(r)
                    queue.append(r)
        return all(q in seen for q in near)

    def bridges_to(self, whole):
        """Floor paths joining any piece that isn't connected to the hub's, the shortest way."""
        start = next(iter(self.base_floor))
        seen, queue = {start}, collections.deque([start])
        while queue:
            t = queue.popleft()
            for v in VEC.values():
                q = add(t, v)
                if q in whole and q not in seen:
                    seen.add(q)
                    queue.append(q)
        extra = set()
        for t in sorted(whole - seen):
            if t in seen or t in extra:
                continue
            # breadth-first out from this piece until it meets the main floor
            prev, queue, hit = {t: None}, collections.deque([t]), None
            while queue and hit is None:
                q = queue.popleft()
                for v in VEC.values():
                    r = add(q, v)
                    if r in prev or not self.floored(r) or abs(r[0]) >= self.opts.radius or abs(r[1]) >= self.opts.radius:
                        continue
                    prev[r] = q
                    if r in seen:
                        hit = r
                        break
                    queue.append(r)
            q = prev.get(hit) if hit else None
            while q is not None:
                if q not in whole:
                    extra.add(q)
                q = prev[q]
            # the whole piece is joined now
            piece, stack = {t}, [t]
            while stack:
                q = stack.pop()
                for v in VEC.values():
                    r = add(q, v)
                    if (r in whole or r in extra) and r not in seen and r not in piece:
                        piece.add(r)
                        stack.append(r)
            seen |= piece
        self.counts["floor_bridged"] += len(extra)
        return extra

    def clear_sky(self, t):
        for m in list(self.machines.values()):
            if m.name == COLLECTOR and (t in m.sky or t in m.tiles):
                self.kill(m)
                self.counts["enclosed"] += 1
                return
        for key, ts in list(self.tosses.items()):
            if ts["drop"] == t:
                self.op("x", ts["id"])
                self.occ.pop(ts["tile"], None)
                self.occ.pop(t, None)
                self.attached[ts["belt"]] -= 1
                del self.tosses[key]
                return

    def sky_free(self, t):
        return self.free(t) and t not in self.floor

    def floored(self, t):
        """Floor here now or once built: anything but open sky kept for a collector or a toss."""
        c = self.occ.get(t)
        return not (c and (c["kind"] == "void" or c.get("nofloor")))

    def hop_ok(self, a, n, gap):
        """Undergrounds don't pair across empty space, so a hop never tunnels under open sky that has to stay open."""
        if not super().hop_ok(a, n, gap):
            return False
        b = self.nxt[a]
        return all(self.floored(add(t, n, k)) for t in (a, b) for k in range(2, gap + 2))

    def hop(self, a, n, gap):
        """Floor first: floor appearing under an unpaired underground pair crashes the game."""
        if not self.hop_ok(a, n, gap):
            return False
        b = self.nxt[a]
        span = sorted({add(t, n, k) for t in (a, b) for k in range(1, gap + 4)} - self.floor)
        if span:
            self.op("tile", FLOOR, *[v for t in span for v in t])
            self.floor |= set(span)
            self.stock -= self.opts.cost * len(span)
            self.counts["floor_laid"] += len(span)
        return super().hop(a, n, gap)

    # ---- power: a platform is one electric network, no poles needed
    def demand_kw(self):
        kw = sum(KW.get(m.name, 0) for m in self.machines.values()) * self.opts.load
        ins = sum(len(m.inserters) for m in self.machines.values()) + len(self.tosses)
        return kw + ins * INSERTER_KW

    def power(self):
        """More panels while the estimate says short, or machines report low power."""
        hist = [m.history[-1] for m in self.machines.values() if m.history]
        low = sum(1 for s in hist if s in ("low_power", "no_power")) / max(1, len(hist))
        if (PANEL_KW * len(self.panels) < self.demand_kw() or low > 0.2) and self.ready("panel", self.opts.panel_every):
            self.add_panel()

    def add_panel(self):
        """Wherever a panel fits on or beside the platform, rather inside it, leaving the rim to collectors."""
        if self.opts.cost and self.stock < PANEL_COST:
            self.counts["cant_afford"] += 1
            return False
        boxes = []
        floor = list(self.floor)
        for p in self.rng.sample(floor, min(60, len(floor))):
            x, y = p[0] + self.rng.randint(-4, 2), p[1] + self.rng.randint(-4, 2)
            box = [(x + i, y + j) for i in range(3) for j in range(3)]
            if not all(self.free(t) for t in box):
                continue
            ring = [(x + i, y + j) for i in range(-1, 4) for j in range(-1, 4)]
            belts = sum(1 for t in ring if self.occ.get(t, {}).get("kind") in ("belt", "under"))
            edge = sum(1 for i in range(-3, 6) for j in range(-3, 6) if (x + i, y + j) in self.exterior)
            if belts:
                continue  # a panel against the loop blocks its bulges, machines and collectors
            boxes.append((self.rng.uniform(0, 6) + 0.3 * edge, box))
        if not boxes:
            self.counts["no_panel_site"] += 1
            return False
        _, box = min(boxes, key=lambda b: b[0])
        if self.opts.cost:
            self.stock -= PANEL_COST
        pid = self.new_id()
        self.op("e", pid, "solar-panel", box[0][0] + 1.5, box[0][1] + 1.5, N)
        for t in box:
            self.occ[t] = {"kind": "panel", "id": pid}
        self.panels.append(box)
        self.counts["panel"] += 1
        return True

    # ---- collectors, on the rim
    def openness(self):
        """Distance from anything built, so collectors can be steered to open sky."""
        if self.tick - self.open_at < 600:
            return self.open_dist
        r = self.opts.radius
        seeds = [t for t in self.occ] + list(self.floor)
        dist = {t: 0 for t in seeds}
        queue = collections.deque(seeds)
        while queue:
            t = queue.popleft()
            if dist[t] >= 6:
                continue
            for v in VEC.values():
                q = add(t, v)
                if q not in dist and abs(q[0]) < r and abs(q[1]) < r:
                    dist[q] = dist[t] + 1
                    queue.append(q)
        self.open_at, self.open_dist = self.tick, dist
        return dist

    def field(self, item):
        """Distance to open sky that no collector of this kind already sweeps."""
        if item not in CHUNKS:
            return {}
        if item in self.fields and self.tick - self.fields_at[item] < 600:
            return self.fields[item]
        open_ = self.openness()
        mine = [m.center for m in self.machines.values() if m.name == COLLECTOR and m.item == item]
        r = self.opts.radius
        seeds = [(x, y) for x in range(-r + 1, r) for y in range(-r + 1, r)
                 if open_.get((x, y), 99) >= 4 and all(math.dist((x, y), c) >= self.opts.spacing + 3 for c in mine)]
        dist = {t: 0 for t in seeds}
        queue = collections.deque(seeds)
        while queue:
            t = queue.popleft()
            d = dist[t] + 1
            for v in VEC.values():
                q = add(t, v)
                if q in dist or abs(q[0]) >= r or abs(q[1]) >= r:
                    continue
                dist[q] = d
                queue.append(q)
        self.fields[item], self.fields_at[item] = dist, self.tick
        return dist

    def place_drill(self, loop, item):
        if self.opts.cost and self.stock < MACHINE_COST:
            self.counts["cant_afford"] += 1
            return False
        if not self.collector(loop, item):
            return False
        if self.opts.cost:
            self.stock -= MACHINE_COST
        return True

    def collector(self, loop, item):
        """A collector facing out from the loop: its back on the floor, its front and arm's reach over space."""
        mine = [m.center for m in self.machines.values() if m.name == COLLECTOR and m.item == item]
        tiles = [t for t in self.loop_tiles(loop.start) if self.plain(t)]
        self.rng.shuffle(tiles)
        for t in tiles[:80]:
            for d, v in VEC.items():
                c = add(t, v, 3)
                if any(math.dist(c, q) < self.opts.spacing for q in mine):
                    continue
                side = (-v[1], v[0])
                body = [add(add(t, v, k), side, s) for k in (2, 3, 4) for s in (-1, 0, 1)]
                sky = [add(add(t, v, k), side, s) for k in (5, 6, 7) for s in (-1, 0, 1)]
                ins = add(t, v)
                front = body[6:]
                if not (self.free(ins) and all(self.free(q) for q in body[:6]) and all(self.sky_free(q) for q in front + sky)):
                    continue
                corner = (min(q[0] for q in body), min(q[1] for q in body))
                m = Machine(self.new_id(), COLLECTOR, corner, item, 3)
                m.center, m.sky, m.facing = c, sky, v
                self.op("m", m.id, COLLECTOR, c[0] + 0.5, c[1] + 0.5, d, item)
                for q in body:
                    self.occ[q] = {"kind": "machine", "machine": m, "nofloor": q in front}
                for q in sky:
                    self.occ[q] = {"kind": "void"}
                iid = self.new_id()
                self.op("i", iid, ins[0] + 0.5, ins[1] + 0.5, DIR[v], None, self.inserter(None))
                self.occ[ins] = {"kind": "inserter", "id": iid}
                m.inserters.append((ins, iid))
                m.loop, m.born, m.gated = loop, self.tick, iid
                m.touches.append(t)
                self.attached[t] += 1
                self.wire_gate(m, item, loop)
                self.machines[m.id] = m
                self.fields.pop(item, None)
                self.counts[COLLECTOR] += 1
                return True
        return False

    def kill(self, m):
        super().kill(m)
        for q in getattr(m, "sky", []):
            self.occ.pop(q, None)
        self.fields.clear()

    def retire_boxed(self):
        """Chunks only drift in from open space; a collector the platform has grown round goes."""
        for m in [m for m in self.machines.values() if m.name == COLLECTOR]:
            v, side = m.facing, (-m.facing[1], m.facing[0])
            region = [add(add(m.center, v, k), side, s) for k in range(5, 12) for s in range(-6, 7)]
            blocked = sum(1 for q in region if q in self.floor or self.occ.get(q, {}).get("kind", "void") != "void")
            if blocked > self.opts.boxed * len(region):
                self.kill(m)
                self.counts["boxed"] += 1

    # ---- machines
    def machine_op(self, m, v, along):
        x0, y0 = m.corner
        if m.name == CRUSHER:
            # 3 by 2: lie along the loop, on the two rows next to the inserters
            if along[1] == 0:
                self.op("m", m.id, CRUSHER, x0 + 1.5, y0 + (1 if v[1] > 0 else 2), DIR[(1, 0)], CRUSHING[m.item])
            else:
                self.op("m", m.id, CRUSHER, x0 + (1 if v[0] > 0 else 2), y0 + 1.5, N, CRUSHING[m.item])
        else:
            self.op("m", m.id, m.name, x0 + 1.5, y0 + 1.5, N, m.item if m.name == ASM else None)

    def typed(self, name, item):
        return self.RECIPE[item][1][0] if name == FURNACE else None

    def inserter(self, filt):
        return "fast-inserter" if filt else "inserter"

    def afford(self, n):
        """With --cost, building waits for plates in the hub."""
        if self.opts.cost and self.stock < n:
            self.counts["cant_afford"] += 1
            return False
        if self.opts.cost:
            self.stock -= n
        return True

    def bud(self, loop, item):
        if item is None:
            return self.place_sink(loop)
        if not self.afford(MACHINE_COST):
            return False
        if super().bud(loop, item):
            return True
        if self.opts.cost:
            self.stock += MACHINE_COST
        return False

    def place_sink(self, loop, item=PACK):
        """An inserter from the loop into the hub, taking only science, or with --cost only spare plates."""
        tiles = [t for t in self.loop_tiles(loop.start) if self.plain(t)]
        self.rng.shuffle(tiles)
        for t in tiles:
            for v in VEC.values():
                i1 = add(t, v)
                if self.free(i1) and self.occ.get(add(t, v, 2), {}).get("kind") == "hub":
                    m = Machine(self.new_id(), SINK, i1, None, 0)
                    self.op("i", m.id, i1[0] + 0.5, i1[1] + 0.5, DIR[(-v[0], -v[1])], item, self.inserter(item))
                    if item != PACK:
                        # only what the loop can spare
                        self.op("w", loop.reader, m.id)
                        self.op("g", m.id, item, self.quota(loop, item) // 2, ">")
                        m.stocks = item
                    self.occ[i1] = {"kind": "inserter", "id": m.id}
                    m.inserters.append((i1, m.id))
                    m.touches.append(t)
                    self.attached[t] += 1
                    m.loop, m.born = loop, self.tick
                    self.machines[m.id] = m
                    self.labs.append(m)
                    self.counts[SINK] += 1
                    return True
        return False

    def needs(self, loop):
        """With --cost, a low building stock makes plates short too, so furnaces and their supply grow."""
        short = super().needs(loop)
        if self.opts.cost and self.stock < 100 and loop.counts.get("iron-plate", 0) < self.quota(loop, "iron-plate") / 2:
            short.add("iron-plate")
        return short

    def grow_labs(self, loop):
        """Science makers instead of labs: a first one, then more while they all keep busy."""
        if not any(m.loop is loop for m in self.labs):
            return
        makers = self.makers(PACK, loop)
        if not makers:
            if self.ready(("asm", id(loop)), 600):
                self.bud(loop, PACK)
            return
        busy = all(m.share({"working"}) > 0.7 for m in makers)
        if busy and len(makers) < self.opts.max_asm and self.ready(("asm", id(loop)), 3600):
            self.bud(loop, PACK)
        if self.opts.cost and not any(getattr(m, "stocks", None) for m in self.labs) and self.ready("plate-sink", 600):
            self.place_sink(loop, "iron-plate")
        sinks = [m for m in self.labs if m.loop is loop and not getattr(m, "stocks", None)]
        if loop.counts.get(PACK, 0) > 20 and len(sinks) < self.opts.max_sinks and self.ready(("sink", id(loop)), 1800):
            self.place_sink(loop)

    def toss(self, loop):
        """Too much of something: an inserter throws it off the edge while the loop holds more than it should."""
        for item, n in loop.counts.items():
            if item not in self.ITEMS or (id(loop), item) in self.tosses or n < 2 * self.quota(loop, item):
                continue
            tiles = [t for t in self.loop_tiles(loop.start) if self.plain(t)]
            self.rng.shuffle(tiles)
            for t in tiles[:80]:
                for v in VEC.values():
                    i1, drop = add(t, v), add(t, v, 2)
                    if not (self.free(i1) and self.sky_free(drop)):
                        continue
                    iid = self.new_id()
                    self.op("i", iid, i1[0] + 0.5, i1[1] + 0.5, DIR[(-v[0], -v[1])], item, self.inserter(item))
                    self.occ[i1] = {"kind": "inserter", "id": iid}
                    self.occ[drop] = {"kind": "void"}
                    self.attached[t] += 1
                    self.op("w", loop.reader, iid)
                    self.op("g", iid, item, int(1.5 * self.quota(loop, item)), ">")
                    self.tosses[(id(loop), item)] = {"id": iid, "tile": i1, "drop": drop, "belt": t}
                    self.counts["toss"] += 1
                    return True
        return False

    # ---- loop
    def begin(self):
        self.op("space")
        self.flush_and_step(2)
        data = self.r.call(c="floor")
        f = data["floor"]
        self.floor = {(int(f[i]), int(f[i + 1])) for i in range(0, len(f), 2)}
        self.base_floor = set(self.floor)
        x0, y0, x1, y1 = data["hub"]
        for x in range(x0, x1):
            for y in range(y0, y1):
                self.occ[(x, y)] = {"kind": "hub"}
        self.tick = self.r.call(c="results")["tick"]
        # the first loop rings the hub, one tile out, so inserters fit between
        lo, hi = (x0 - 2, y0 - 2), (x1 + 1, y1 + 1)
        ring = [(x, lo[1]) for x in range(lo[0], hi[0] + 1)] + [(hi[0], y) for y in range(lo[1] + 1, hi[1] + 1)]
        ring += [(x, hi[1]) for x in range(hi[0] - 1, lo[0] - 1, -1)] + [(lo[0], y) for y in range(hi[1] - 1, lo[1], -1)]
        loop = Loop(None, ring[0])
        for i, t in enumerate(ring):
            nxt = ring[(i + 1) % len(ring)]
            bid = self.put_belt(t, DIR[(nxt[0] - t[0], nxt[1] - t[1])], loop)
            loop.reader = loop.reader or bid
        self.link(ring + ring[:1])
        loop.length = len(ring)
        self.op("r", loop.reader)
        self.attached[ring[0]] += 1
        self.loops.append(loop)
        print("hub", data["hub"], "floor", len(self.floor), "ring", len(ring), flush=True)
        self.after()

    def after(self):
        self.sync_floor()

    def think(self, state):
        if self.opts.cost:
            self.opts.income = 0
            have = state.get("hub_plates", 0)
            if have:
                self.op("pay", "iron-plate", have)
                self.stock += have
                self.counts["plates_in"] += have
            # stock up only while low, so plates aren't hoarded away from science
            want = self.stock < self.opts.stock_target
            for m in self.labs:
                if getattr(m, "stocks", None) and getattr(m, "stocking", True) != want:
                    m.stocking = want
                    self.op("g", m.id, "iron-plate", self.quota(m.loop, "iron-plate") // 2 if want else 10 ** 9, ">")
        super().think(state)
        for loop in self.loops:
            if self.rng.random() < 0.05:
                self.toss(loop)
        self.power()
        if self.tick % 600 < CYCLE:
            self.retire_boxed()
        self.after()

    def floor_shape(self):
        """Pieces of floor and enclosed holes, from the game's own tiles: should be 1 and 0."""
        f = self.r.call(c="floor")["floor"]
        floor = {(int(f[i]), int(f[i + 1])) for i in range(0, len(f), 2)}
        pieces, seen = 0, set()
        for t in floor:
            if t in seen:
                continue
            pieces += 1
            stack = [t]
            seen.add(t)
            while stack:
                q = stack.pop()
                for v in VEC.values():
                    r = add(q, v)
                    if r in floor and r not in seen:
                        seen.add(r)
                        stack.append(r)
        out = self.outside(floor)
        xs, ys = [t[0] for t in floor], [t[1] for t in floor]
        holes = sum(1 for x in range(min(xs), max(xs) + 1) for y in range(min(ys), max(ys) + 1) if (x, y) not in floor and (x, y) not in out)
        return {"pieces": pieces, "holes": holes, "game_floor": len(floor), "model_floor": len(self.floor)}

    def stats(self, state):
        s = super().stats(state)
        s.update(floor=len(self.floor), panels=len(self.panels), demand_kw=round(self.demand_kw()),
                 tosses=len(self.tosses), hub=state.get("hub"))
        return s


def main():
    ap = parser()
    ap.set_defaults(radius=80, minutes=60)
    ap.add_argument("--spacing", type=float, default=9, help="closest two collectors of one kind may sit")
    ap.add_argument("--load", type=float, default=0.5, help="share of machines' rated power the panels are sized for")
    ap.add_argument("--panel-every", type=int, default=120, help="ticks between panels")
    ap.add_argument("--retract", type=int, default=1800, help="ticks an empty tile keeps its floor")
    ap.add_argument("--max-asm", type=int, default=40, help="most science assemblers per loop")
    ap.add_argument("--boxed", type=float, default=0.3, help="share of a collector's view built over before it goes")
    ap.add_argument("--cost", type=float, default=0, help="plates per floor tile; also makes belts, machines and panels cost plates from the hub")
    ap.add_argument("--stock-target", type=int, default=300, help="with --cost, plates kept in stock for building")
    ap.add_argument("--max-sinks", type=int, default=12, help="most inserters into the hub")
    args = ap.parse_args()
    if args.cost and args.budget == ap.get_default("budget"):
        args.budget = 800  # enough to build the first chain before plates come back
    run(Platform, args)


if __name__ == "__main__":
    main()
