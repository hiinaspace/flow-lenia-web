#!/usr/bin/env python3
"""A loop colony on a space platform parked in Nauvis orbit.

The loop brain at heart: closed belt loops, outputs gated by a circuit read of the loop, machines
budding where an item is short. What changes is the ground. There is none until the colony lays it:
every tile it builds on gets platform foundation, and a tile left empty for a while is taken back,
dropping whatever lies on it into space. Collectors sit on the rim and catch the asteroid chunks
drifting past; crushers turn chunks into iron ore, carbon and ice; furnaces and assemblers make space
science, and inserters feed it into the hub, which the mod empties. Power is real: solar panels and
poles, added as the machines need them.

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
        self.poles, self.covered = [], set()
        self.panels = []
        self.tosses = {}
        self.open_at, self.open_dist = -1e9, {}

    # ---- the ground
    def sync_floor(self):
        """Foundation under everything built; empty tiles go back to space after a while."""
        want = {t for t, c in self.occ.items() if c["kind"] != "void" and not c.get("nofloor")} | self.base_floor
        new = sorted(want - self.floor)
        if new:
            self.op("tile", FLOOR, *[v for t in new for v in t])
            self.floor |= set(new)
            self.counts["floor_laid"] += len(new)
        gone = []
        for t in self.floor - want:
            since = self.idle_floor.setdefault(t, self.tick)
            if self.tick - since >= self.opts.retract:
                gone.append(t)
        for t in want:
            self.idle_floor.pop(t, None)
        if gone:
            gone.sort()
            self.op("tile", SPACE, *[v for t in gone for v in t])
            for t in gone:
                self.floor.discard(t)
                del self.idle_floor[t]
            self.counts["floor_taken"] += len(gone)

    def sky_free(self, t):
        return self.free(t) and t not in self.floor

    def floored(self, t):
        c = self.occ.get(t)
        return (t in self.floor or c is not None) and not (c and (c["kind"] == "void" or c.get("nofloor")))

    def hop_ok(self, a, n, gap):
        """Undergrounds don't pair across empty space, so a hop only tunnels under floor."""
        if not super().hop_ok(a, n, gap):
            return False
        b = self.nxt[a]
        return all(self.floored(add(t, n, k)) for t in (a, b) for k in range(2, gap + 2))

    # ---- power
    def add_pole(self, t):
        pid = self.new_id()
        self.op("e", pid, "medium-electric-pole", t[0] + 0.5, t[1] + 0.5, N)
        self.occ[t] = {"kind": "pole", "id": pid}
        self.poles.append(t)
        self.covered |= {(t[0] + x, t[1] + y) for x in range(-3, 4) for y in range(-3, 4)}
        self.counts["pole"] += 1

    def reach(self, t):
        return min((math.dist(t, p) for p in self.poles), default=0)

    def power_for(self, tiles):
        """A pole within supply reach of these tiles, with relays back to the grid if it's far."""
        if any(t in self.covered for t in tiles):
            return True
        spots = {(t[0] + x, t[1] + y) for t in tiles for x in range(-3, 4) for y in range(-3, 4)}
        spots = [q for q in spots if self.free(q)]
        if not spots:
            self.counts["no_pole_spot"] += 1
            return False
        best = min(spots, key=self.reach)
        for _ in range(8):
            if self.reach(best) <= 9:
                self.add_pole(best)
                return True
            near = min(self.poles, key=lambda p: math.dist(p, best))
            hops = [(near[0] + x, near[1] + y) for x in range(-6, 7) for y in range(-6, 7)]
            hops = [q for q in hops if self.free(q) and math.dist(q, near) <= 9]
            if not hops:
                break
            self.add_pole(min(hops, key=lambda q: math.dist(q, best)))
        self.counts["no_pole_path"] += 1
        return False

    def wire_power(self):
        for m in list(self.machines.values()):
            if m.tiles:
                self.power_for(m.tiles)
            for t, _ in m.inserters:
                self.power_for([t])
        for ts in self.tosses.values():
            self.power_for([ts["tile"]])
        for box in self.panels:
            self.power_for(box)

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
        boxes = []
        for p in self.rng.sample(self.poles, min(12, len(self.poles))):
            for x in range(-5, 4):
                for y in range(-5, 4):
                    box = [(p[0] + x + i, p[1] + y + j) for i in range(3) for j in range(3)]
                    if not any(t in self.covered for t in box) or not all(self.free(t) for t in box):
                        continue
                    ring = [(box[0][0] + i, box[0][1] + j) for i in range(-1, 4) for j in range(-1, 4)]
                    belts = sum(1 for t in ring if self.occ.get(t, {}).get("kind") in ("belt", "under"))
                    cells = sum(1 for t in ring if self.occ.get(t, {}).get("kind") == "panel")
                    boxes.append((3 * belts - cells + self.rng.uniform(0, 3), box))
        if not boxes:
            self.counts["no_panel_site"] += 1
            self.room_wanted += 2
            return False
        _, box = min(boxes, key=lambda b: b[0])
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
                m.center, m.sky = c, sky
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

    def bud(self, loop, item):
        return self.place_sink(loop) if item is None else super().bud(loop, item)

    def place_sink(self, loop):
        """An inserter from the loop into the hub, taking only science."""
        tiles = [t for t in self.loop_tiles(loop.start) if self.plain(t)]
        self.rng.shuffle(tiles)
        for t in tiles:
            for v in VEC.values():
                i1 = add(t, v)
                if self.free(i1) and self.occ.get(add(t, v, 2), {}).get("kind") == "hub":
                    m = Machine(self.new_id(), SINK, i1, None, 0)
                    self.op("i", m.id, i1[0] + 0.5, i1[1] + 0.5, DIR[(-v[0], -v[1])], PACK, self.inserter(PACK))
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
        if busy and len(makers) < self.opts.max_asm and self.ready(("asm", id(loop)), 5400):
            self.bud(loop, PACK)
        sinks = [m for m in self.labs if m.loop is loop]
        if loop.counts.get(PACK, 0) > 20 and len(sinks) < 4 and self.ready(("sink", id(loop)), 1800):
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
                    self.tosses[(id(loop), item)] = {"id": iid, "tile": i1}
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
        self.wire_power()
        self.sync_floor()

    def think(self, state):
        super().think(state)
        for loop in self.loops:
            if self.rng.random() < 0.05:
                self.toss(loop)
        self.power()
        self.after()

    def stats(self, state):
        s = super().stats(state)
        s.update(floor=len(self.floor), panels=len(self.panels), poles=len(self.poles), demand_kw=round(self.demand_kw()),
                 tosses=len(self.tosses), hub=state.get("hub"))
        return s


def main():
    ap = parser()
    ap.set_defaults(radius=80, minutes=60)
    ap.add_argument("--spacing", type=float, default=9, help="closest two collectors of one kind may sit")
    ap.add_argument("--load", type=float, default=0.5, help="share of machines' rated power the panels are sized for")
    ap.add_argument("--panel-every", type=int, default=120, help="ticks between panels")
    ap.add_argument("--retract", type=int, default=1800, help="ticks an empty tile keeps its floor")
    ap.add_argument("--max-asm", type=int, default=8, help="most science assemblers per loop")
    run(Platform, ap.parse_args())


if __name__ == "__main__":
    main()
