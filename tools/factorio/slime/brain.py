#!/usr/bin/env python3
"""Grow a red-science colony in real Factorio.

Every machine input grows a hypha of belts backwards from itself until it reaches a source:
an ore patch, a belt carrying the item (splitter or filter inserter), or a machine it buds on
the way. Factorio owns items and crafting; this only reads statuses and writes build ops.

    brain.py <run dir> [--seed N] [--minutes M] [--port P]
"""
import argparse
import collections
import json
import math
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from rcon import Rcon

N, E, S, W = 0, 4, 8, 12
VEC = {N: (0, -1), E: (1, 0), S: (0, 1), W: (-1, 0)}
DIR = {v: k for k, v in VEC.items()}
RADIUS = 160
CYCLE = 30  # ticks between brain decisions
RECIPE = {
    "automation-science-pack": ("slime-assembler", ["copper-plate", "iron-gear-wheel"]),
    "iron-gear-wheel": ("slime-assembler", ["iron-plate"]),
    "iron-plate": ("slime-furnace", ["iron-ore"]),
    "copper-plate": ("slime-furnace", ["copper-ore"]),
}
ORE_OF = {"automation-science-pack": "copper-ore", "iron-gear-wheel": "iron-ore", "iron-plate": "iron-ore",
          "copper-plate": "copper-ore", "iron-ore": "iron-ore", "copper-ore": "copper-ore"}
SIZE = {"slime-assembler": 3, "slime-furnace": 2, "slime-drill": 3, "slime-lab": 3}
STARVED = {"no_ingredients", "item_ingredient_shortage", "missing_science_packs", "no_research_in_progress"}
BLOCKED = {"full_output", "waiting_for_space_in_destination"}


def add(a, b, k=1):
    return (a[0] + b[0] * k, a[1] + b[1] * k)


def centre(t):
    return (t[0] + 0.5, t[1] + 0.5)


class Machine:
    def __init__(self, mid, name, corner, item):
        self.id, self.name, self.corner, self.item = mid, name, corner, item
        size = SIZE[name]
        self.tiles = [(corner[0] + x, corner[1] + y) for x in range(size) for y in range(size)]
        self.inputs = {}  # item -> Hypha
        self.history = collections.deque(maxlen=40)
        self.born = 0
        self.outputs = 0
        self.retry = {}

    def share(self, states):
        return sum(1 for s in self.history if s in states) / max(1, len(self.history))


class Hypha:
    """A belt path, flowing towards anchor. tiles[0] is next to the anchor; tiles[-1] is the tip."""

    def __init__(self, item, anchor, sink, born, rng):
        self.item, self.anchor, self.sink, self.born = item, anchor, sink, born
        self.tiles = []
        self.done = False
        self.source = None  # Machine, Hypha, or "drill" machine
        self.bud_at = rng.randint(5, 26)
        self.phase = [rng.uniform(0, 6.28) for _ in range(3)]
        self.noise = rng.uniform(0.3, 1.2)
        self.fails = 0
        self.cooldown = 0
        self.completed = None
        self.children = []
        self.force_producer = False
        self.how = None
        self.after_hop = None  # an underground entrance only takes both lanes from straight behind


class Brain:
    def __init__(self, rcon, rng, log):
        self.r, self.rng, self.log = rcon, rng, log
        self.next_id = 1
        self.pending = []
        self.occ = {}  # tile -> dict(kind, id, hypha, dir)
        self.water = set()
        self.ore = {}
        self.machines = {}
        self.hyphae = []
        self.fields = {}
        self.fields_at = {}
        self.tick = 0
        self.counts = collections.Counter()
        self.labs = []
        self.next_lab = 0
        self.last = {}

    def new_id(self):
        self.next_id += 1
        return self.next_id

    def op(self, *args):
        self.pending.append(list(args))

    # ---- world queries
    def free(self, t):
        return abs(t[0]) < RADIUS and abs(t[1]) < RADIUS and t not in self.occ and t not in self.water

    def box_free(self, tiles):
        return all(self.free(t) for t in tiles)

    def carrying(self, t, item):
        c = self.occ.get(t)
        return c and c.get("hypha") and c["kind"] == "belt" and c["hypha"].item == item

    # ---- fields: BFS distance to whatever a tip of this item should reach
    def field(self, item, force=False):
        if not force and item in self.fields and self.tick - self.fields_at[item] < 240:
            return self.fields[item]
        seeds = set()
        ore = ORE_OF[item]
        if item.endswith("-ore"):
            seeds.update(t for t, o in self.ore.items() if o == item and t not in self.occ)
        else:
            for h in self.hyphae:
                if h.item == item and h.done:
                    seeds.update(self.tap_spots(h))
            if not seeds:
                seeds.update(t for t, o in self.ore.items() if o == ore and t not in self.occ)
        dist = {t: 0 for t in seeds}
        queue = collections.deque(seeds)
        while queue:
            t = queue.popleft()
            d = dist[t] + 1
            for v in VEC.values():
                q = add(t, v)
                if q in dist or q in self.water or abs(q[0]) >= RADIUS or abs(q[1]) >= RADIUS:
                    continue
                c = self.occ.get(q)
                if c and c["kind"] == "machine":
                    continue
                dist[q] = d
                queue.append(q)
        self.fields[item], self.fields_at[item] = dist, self.tick
        return dist

    # ---- building
    def tap_spots(self, h):
        """Free tiles a tip could stop on and connect to h: a splitter's side, or an inserter's far end."""
        spots, gaps = set(), set()
        for b in h.tiles:
            c = self.occ.get(b)
            if not c or c["kind"] != "belt":
                continue
            flow = VEC[c["dir"]]
            for perp in ((-flow[1], flow[0]), (flow[1], -flow[0])):
                side = add(b, perp)
                if not self.free(side):
                    continue
                up = add(b, flow, -1)
                cu = self.occ.get(up)
                if cu and cu["kind"] == "belt" and cu["hypha"] is h and cu["dir"] == c["dir"] and self.free(add(up, perp)):
                    spots.add(side)
                far = add(side, perp)
                if self.free(far):
                    gaps.add(far)
        return spots or gaps

    # ---- building
    def place_belt(self, h, t, flow):
        bid = self.new_id()
        self.op("b", bid, t[0] + 0.5, t[1] + 0.5, flow)
        self.occ[t] = {"kind": "belt", "id": bid, "hypha": h, "dir": flow}
        h.tiles.append(t)

    def place_inserter(self, t, pickup_dir, item=None):
        iid = self.new_id()
        self.op("i", iid, t[0] + 0.5, t[1] + 0.5, pickup_dir, item)
        self.occ[t] = {"kind": "inserter", "id": iid, "dir": pickup_dir}
        return iid

    def place_machine(self, name, corner, item, direction=N):
        m = Machine(self.new_id(), name, corner, item)
        size = SIZE[name]
        cx, cy = corner[0] + size / 2, corner[1] + size / 2
        recipe = item if name == "slime-assembler" else None
        self.op("m", m.id, name, cx, cy, direction, recipe or (item if name == "slime-drill" else None))
        for t in m.tiles:
            self.occ[t] = {"kind": "machine", "machine": m}
        self.machines[m.id] = m
        m.born = self.tick
        self.counts[name] += 1
        return m

    def perimeter(self, m):
        """(inserter tile, outward vector) around a machine, both it and the belt tile beyond free."""
        tiles = set(m.tiles)
        out = []
        for t in m.tiles:
            for v in VEC.values():
                p = add(t, v)
                if p not in tiles and self.free(p) and self.free(add(p, v)):
                    out.append((p, v))
        return out

    def grow_input(self, m, item):
        """Attach an input inserter to a machine and start a hypha from it."""
        field = self.field(item)
        spots = self.perimeter(m)
        used = [t for t in self.occ if self.occ[t]["kind"] == "inserter"]
        spots = [s for s in spots if not any(abs(s[0][0] - u[0]) + abs(s[0][1] - u[1]) == 1 for u in used)]
        if not spots:
            return False
        spot = min(spots, key=lambda s: field.get(add(s[0], s[1]), 1e9) + self.rng.uniform(0, 8))
        p, v = spot
        self.place_inserter(p, DIR[v])
        h = Hypha(item, p, m, self.tick, self.rng)
        self.place_belt(h, add(p, v), DIR[(-v[0], -v[1])])
        self.hyphae.append(h)
        m.inputs[item] = h
        return True

    def bud(self, h):
        """Build the producer of h.item at the tip, feeding the tip through an output inserter."""
        name, ingredients = RECIPE[h.item]
        tip = h.tiles[-1]
        size = SIZE[name]
        options = list(VEC.values())
        self.rng.shuffle(options)
        for v in options:
            ins = add(tip, v)
            if not self.free(ins):
                continue
            for shift in range(size):
                # machine box touching the inserter on its far side
                far = add(ins, v)
                perp = (-v[1], v[0])
                base = add(far, perp, -shift)
                xs = [base[0] + v[0] * a + perp[0] * b for a in range(size) for b in range(size)]
                ys = [base[1] + v[1] * a + perp[1] * b for a in range(size) for b in range(size)]
                tiles = list(zip(xs, ys))
                if not self.box_free(tiles):
                    continue
                m = self.place_machine(name, (min(xs), min(ys)), h.item)
                self.place_inserter(ins, DIR[v])
                m.outputs += 1
                h.how = "bud"
                h.source, h.done, h.completed = m, True, self.tick
                self.counts["bud"] += 1
                for ing in ingredients:
                    self.grow_input(m, ing)
                return True
        return False

    def drill(self, h):
        tip = h.tiles[-1]
        best = None
        for d, v in VEC.items():
            c = add(tip, v, -2)  # drill centre tile; its output lands on the tip
            tiles = [(c[0] + x, c[1] + y) for x in (-1, 0, 1) for y in (-1, 0, 1)]
            if not self.box_free(tiles):
                continue
            n = sum(1 for x in range(-2, 3) for y in range(-2, 3) if self.ore.get((c[0] + x, c[1] + y)) == h.item)
            if n >= 6 and (best is None or n > best[0]):
                best = (n, d, c)
        if not best:
            return False
        _, d, c = best
        m = self.place_machine("slime-drill", (c[0] - 1, c[1] - 1), h.item, d)
        h.how = "drill"
        h.source, h.done, h.completed = m, True, self.tick
        self.counts["drill"] += 1
        return True

    def tap_splitter(self, h):
        """Splice a splitter into a neighbouring belt so one output feeds this tip."""
        tip = h.tiles[-1]
        for v in VEC.values():
            b = add(tip, v)
            c = self.occ.get(b)
            if not (c and c["kind"] == "belt" and c["hypha"].item == h.item and c["hypha"] not in self.family(h)):
                continue
            flow = VEC[c["dir"]]
            perp = (-v[0], -v[1])  # from trunk towards tip
            if flow[0] * perp[0] + flow[1] * perp[1] != 0:
                continue
            up = add(b, flow, -1)
            cu = self.occ.get(up)
            other = add(up, perp)
            if not (cu and cu["kind"] == "belt" and cu["hypha"] is c["hypha"] and cu["dir"] == c["dir"] and self.free(other)):
                continue
            if self.flow_of(tip) == (-flow[0], -flow[1]):
                continue
            if any(self.points_at(add(up, w), up) for w in VEC.values() if w != (-flow[0], -flow[1])):
                continue
            sid = self.new_id()
            cx = (up[0] + other[0]) / 2 + 0.5
            cy = (up[1] + other[1]) / 2 + 0.5
            self.op("sp", sid, cu["id"], cx, cy, c["dir"])
            parent = c["hypha"]
            self.occ[up] = {"kind": "splitter", "id": sid, "hypha": parent, "dir": c["dir"]}
            self.occ[other] = {"kind": "splitter", "id": sid, "hypha": parent, "dir": c["dir"]}
            h.how = "splitter"
            h.source, h.done, h.completed = parent, True, self.tick
            parent.children.append(h)
            self.counts["splitter"] += 1
            return True
        return False

    def tap_inserter(self, h):
        """One tile short of a belt with the item: a filter inserter bridges the gap."""
        tip = h.tiles[-1]
        for v in VEC.values():
            gap, b = add(tip, v), add(tip, v, 2)
            if self.free(gap) and self.carrying(b, h.item) and self.occ[b]["hypha"] not in self.family(h):
                self.place_inserter(gap, DIR[v], h.item)
                parent = self.occ[b]["hypha"]
                h.how = "inserter"
                h.source, h.done, h.completed = parent, True, self.tick
                parent.children.append(h)
                self.counts["tap_inserter"] += 1
                return True
        return False

    def flow_of(self, t):
        c = self.occ.get(t)
        return VEC[c["dir"]] if c and "dir" in c else None

    def points_at(self, a, b):
        c = self.occ.get(a)
        return c and c["kind"] in ("belt", "splitter") and add(a, VEC[c["dir"]]) == b

    def family(self, h):
        """Hyphae that feed h or are fed by it, which it must not tap."""
        seen, stack = set(), [h]
        while stack:
            x = stack.pop()
            if x in seen:
                continue
            seen.add(x)
            stack.extend(x.children)
            if isinstance(x.sink, Hypha):
                stack.append(x.sink)
        return seen

    def hop(self, h, v):
        """Underground under whatever blocks the way. Flow runs back towards the tip."""
        tip = h.tiles[-1]
        back = DIR[(-v[0], -v[1])]
        exit_t = add(tip, v)
        if not self.free(exit_t):
            return False
        for k in range(2, 6):
            t = add(exit_t, v, k)
            if not self.free(t):
                continue
            mid = [add(exit_t, v, i) for i in range(1, k)]
            # another underground on this line would steal the pairing
            line = [add(exit_t, v, i) for i in range(-1, k + 2)]
            if any(self.occ.get(m, {}).get("under") is not None and self.occ[m]["axis"] == (v[0] != 0) for m in line):
                continue
            exit_id, in_id = self.new_id(), self.new_id()
            self.op("u", exit_id, exit_t[0] + 0.5, exit_t[1] + 0.5, back, "output")
            self.op("u", in_id, t[0] + 0.5, t[1] + 0.5, back, "input")
            axis = v[0] != 0
            self.occ[exit_t] = {"kind": "under", "id": exit_id, "hypha": h, "dir": back, "under": 1, "axis": axis}
            self.occ[t] = {"kind": "under", "id": in_id, "hypha": h, "dir": back, "under": 1, "axis": axis}
            h.tiles += [exit_t, t]
            h.after_hop = v
            self.counts["underground"] += 1
            return True
        return False

    def retreat(self, h, n):
        """Dissolve the last n tiles. Their items spill on the ground."""
        for _ in range(min(n, len(h.tiles) - 1)):
            self.pop_tile(h)
        # Never stop between the two halves of an underground.
        while len(h.tiles) > 1 and self.occ.get(h.tiles[-1], {}).get("kind") == "under":
            self.pop_tile(h)
        self.counts["retreat"] += 1

    def pop_tile(self, h):
        c = self.occ.pop(h.tiles.pop(), None)
        if c:
            self.op("x", c["id"])

    def breaks(self, h):
        """Places where a finished path doesn't actually feed the next tile towards its sink."""
        out = []
        for i in range(1, len(h.tiles)):
            a, b = h.tiles[i], h.tiles[i - 1]
            c = self.occ.get(a)
            if not c:
                out.append((a, "missing"))
            elif c["kind"] == "belt" and add(a, VEC[c["dir"]]) != b:
                out.append((a, "aim"))
            elif c["kind"] == "under" and add(a, VEC[c["dir"]]) != b and self.occ.get(b, {}).get("kind") != "under":
                out.append((a, "under"))
        return out

    def wobble(self, h, t):
        a, b, c = h.phase
        return 7 * math.sin(t[0] / 9 + a) * math.cos(t[1] / 7 + b) + 4 * math.sin(t[0] / 4 + t[1] / 5 + c)

    def step_tip(self, h):
        tip = h.tiles[-1]
        if h.after_hop:
            v, h.after_hop = h.after_hop, None
            q = add(tip, v)
            if self.free(q):
                self.place_belt(h, q, DIR[(-v[0], -v[1])])
            else:
                h.fails += 1
                self.retreat(h, 2)
            return
        # finish if we can
        if h.item.endswith("-ore"):
            if self.ore.get(tip) == h.item or any(self.ore.get(add(tip, v, 2)) == h.item for v in VEC.values()):
                if self.drill(h):
                    return
        else:
            if not h.force_producer:
                if self.tap_splitter(h):
                    return
                if self.field(h.item).get(tip, 99) == 0 and self.tap_inserter(h):
                    return
                if self.rng.random() < 0.05 and self.tap_inserter(h):
                    return
            if len(h.tiles) >= h.bud_at and (h.force_producer or not self.has_source(h.item, h)) and self.bud(h):
                return
        field = self.field(h.item)
        options = []
        prev = h.tiles[-2] if len(h.tiles) > 1 else None
        heading = (tip[0] - prev[0], tip[1] - prev[1]) if prev else None
        if heading not in DIR:  # just came out of an underground
            heading = None
        for v in VEC.values():
            q = add(tip, v)
            if not self.free(q):
                continue
            score = field.get(q, 1e6) + self.wobble(h, q) + self.rng.gauss(0, h.noise * 2)
            if heading == v:
                score -= 0.5
            options.append((score, q, v))
        if not options:
            if heading and self.hop(h, heading):
                return
            for v in VEC.values():
                if self.hop(h, v):
                    return
            h.fails += 1
            h.phase = [self.rng.uniform(0, 6.28) for _ in range(3)]
            self.retreat(h, 6 + 3 * h.fails)
            return
        _, q, v = min(options)
        # a dumb underground now and then, even when not needed
        if heading == v and self.rng.random() < 0.015 and self.hop(h, v):
            return
        self.place_belt(h, q, DIR[(-v[0], -v[1])])

    def has_source(self, item, h):
        """Any finished branch or machine of this item other than h's own family."""
        family = self.family(h)
        return any(x.item == item and x.done and x not in family for x in self.hyphae)

    # ---- demand
    def reinforce(self, h):
        """Side-load a new hypha into h so another producer can feed it."""
        spots = []
        for t in h.tiles[1:]:
            c = self.occ.get(t)
            if not c or c["kind"] != "belt":
                continue
            flow = VEC[c["dir"]]
            for v in VEC.values():
                if v == flow or v == (-flow[0], -flow[1]):
                    continue
                q = add(t, v)
                if self.free(q) and self.free(add(q, v)):
                    spots.append((t, q, v))
        if not spots:
            return False
        def room(spot):
            q = spot[1]
            return sum(1 for x in range(-5, 6) for y in range(-5, 6) if self.free((q[0] + x, q[1] + y)))
        t, q, v = max(self.rng.sample(spots, min(16, len(spots))), key=room)
        if room((t, q, v)) < 70:
            return False
        child = Hypha(h.item, t, h, self.tick, self.rng)
        child.force_producer = True
        child.bud_at = self.rng.randint(3, 14)
        self.place_belt(child, q, DIR[(-v[0], -v[1])])
        self.hyphae.append(child)
        h.children.append(child)
        self.counts["reinforce"] += 1
        return True

    def demand(self, peek):
        growing = sum(1 for h in self.hyphae if not h.done)
        for m in list(self.machines.values()):
            if self.tick - m.born < 1200:
                continue
            for item, h in list(m.inputs.items()):
                if not h.done or self.tick - (h.completed or 0) < 900 + 40 * len(h.tiles):
                    continue
                head = self.occ.get(h.tiles[0])
                content = peek.get(head["id"], {}) if head else {}
                wrong = [k for k in content if k != item]
                # any wrong item at the head is thrown off
                if wrong and head and m.share(STARVED) > 0.3:
                    self.op("spit", head["id"], item)
                    self.counts["spit"] += 1
                    self.counts["spit_%s_at_%s" % (wrong[0], item)] += 1
                    continue
                if content.get(item) or m.share(STARVED) < 0.6:
                    continue
                if growing >= 8 or self.tick < h.cooldown:
                    continue
                src = self.root_source(h)
                if isinstance(src, Machine) and src.name != "slime-drill" and src.share({"working"}) < 0.75:
                    continue
                if self.reinforce(h):
                    h.cooldown = self.tick + 3600
                    growing += 1

    def root_source(self, h):
        seen = set()
        while isinstance(h, Hypha) and h not in seen:
            seen.add(h)
            h = h.source
        return h

    def want_lab(self):
        limit = 1 + self.tick // 18000
        return len(self.labs) < min(limit, 16) and self.tick >= self.next_lab and all(
            lab.share({"working"}) > 0.7 for lab in self.labs)

    def add_lab(self, near=None):
        cx, cy = near or self.labs[self.rng.randrange(len(self.labs))].corner
        for _ in range(60):
            a = self.rng.uniform(0, 6.28)
            d = self.rng.uniform(6, 22)
            corner = (int(cx + d * math.cos(a)), int(cy + d * math.sin(a)))
            tiles = [(corner[0] + x, corner[1] + y) for x in range(-1, 4) for y in range(-1, 4)]
            if self.box_free(tiles):
                lab = self.place_machine("slime-lab", corner, None)
                self.labs.append(lab)
                self.grow_input(lab, "automation-science-pack")
                self.next_lab = self.tick + 3600
                return True
        return False

    def peek_list(self):
        out = []
        for m in self.machines.values():
            for h in m.inputs.values():
                c = self.occ.get(h.tiles[0]) if h.tiles else None
                if c and h.done:
                    out.append(c["id"])
        return out

    # ---- loop
    def load_map(self):
        data = self.r.call(c="map", r=RADIUS)
        w = data.get("water") or []
        self.water = {(int(w[i]), int(w[i + 1])) for i in range(0, len(w), 2)}
        self.ore = {(x, y): name for name, x, y in data.get("ore") or []}
        return self.spawn_point()

    def spawn_point(self):
        def middle(name):
            ts = [t for t, o in self.ore.items() if o == name]
            ts.sort(key=lambda t: t[0] ** 2 + t[1] ** 2)
            ts = ts[:300]
            return (sum(t[0] for t in ts) / len(ts), sum(t[1] for t in ts) / len(ts))
        i, c = middle("iron-ore"), middle("copper-ore")
        return (int((i[0] + c[0]) / 2), int((i[1] + c[1]) / 2))

    def flush_and_step(self, n):
        ops, self.pending = self.pending, []
        applied = None
        if ops:
            for i in range(0, len(ops), 400):
                self.r.call(c="ops", ops=ops[i:i + 400])
        self.r.call(c="step", n=n)
        while True:
            st = self.r.call(c="results")
            if not st.get("ran"):
                break
        if ops:
            applied = st.get("applied")
            res = st.get("results") or []
            failed = [ops[i] for i, ok in enumerate(res) if not ok]
            self.counts["failed_ops"] += len(failed)
            for op in failed[:3]:
                self.counts["fail_" + op[0]] += 1
            self.log.write(json.dumps({"tick": applied, "ops": ops}, separators=(",", ":")) + "\n")
            self.log.flush()
        return st

    def think(self, state):
        self.tick = state["tick"]
        for mid, status, _ in state["machines"]:
            if mid in self.machines:
                self.machines[mid].history.append(status)
        peek = {pid: c for pid, c in state["peek"]}
        for h in list(self.hyphae):
            if h.done:
                continue
            if h.fails > 3:
                self.abandon(h)
                continue
            for _ in range(2):
                if not h.done:
                    self.step_tip(h)
        self.retry_inputs()
        self.demand(peek)
        if self.want_lab():
            self.add_lab()

    def abandon(self, h):
        self.retreat(h, len(h.tiles))
        c = self.occ.pop(h.tiles[0], None)
        if c:
            self.op("x", c["id"])
        self.hyphae.remove(h)
        if isinstance(h.sink, Hypha):
            h.sink.children.remove(h)
        if isinstance(h.sink, Machine):
            h.sink.inputs.pop(h.item, None)
            h.sink.retry[h.item] = self.tick + 1800 + self.rng.randint(0, 1800)
            ins = self.occ.pop(h.anchor, None)
            if ins:
                self.op("x", ins["id"])
        self.counts["abandon"] += 1

    def retry_inputs(self):
        for m in self.machines.values():
            if m.name == "slime-drill":
                continue
            needs = ["automation-science-pack"] if m.name == "slime-lab" else RECIPE[m.item][1]
            for item in needs:
                if item not in m.inputs and self.tick >= m.retry.get(item, 0):
                    self.grow_input(m, item)

    def stats(self, state):
        by = collections.Counter(m.name for m in self.machines.values())
        status = collections.Counter(s for _, s, _ in state["machines"])
        return {"tick": state["tick"], "belts": sum(1 for c in self.occ.values() if c["kind"] == "belt"),
                "machines": dict(by), "status": dict(status), "tips": sum(1 for h in self.hyphae if not h.done),
                "made": state["made"], "used": state["used"], "research": state.get("research"),
                "progress": state.get("progress"), "automation": state["automation"], "researched": state["researched"],
                "ground": state["ground"], "spat": state["spat"], "counts": dict(self.counts)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("run")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--minutes", type=float, default=40)
    ap.add_argument("--port", type=int, default=27015)
    args = ap.parse_args()
    rng = random.Random(args.seed)
    r = Rcon(args.port, "p")
    log = open(os.path.join(args.run, "ops.jsonl"), "w")
    stats = open(os.path.join(args.run, "stats.jsonl"), "w")
    b = Brain(r, rng, log)
    r.call(c="pause", v=True)
    r.call(c="speed", v=1000)
    b.op("setup", RADIUS + 32)
    b.flush_and_step(2)
    home = b.load_map()
    print("home", home, "ore tiles", len(b.ore), "water", len(b.water), flush=True)
    b.tick = r.call(c="results")["tick"]
    b.add_lab(near=home)
    end = args.minutes * 3600
    tick, next_print = 0, 0
    while tick < end:
        b.flush_and_step(CYCLE)
        state = r.call(c="read", peek=b.peek_list())
        tick = state["tick"]
        b.think(state)
        if tick >= next_print:
            s = b.stats(state)
            stats.write(json.dumps(s) + "\n")
            stats.flush()
            print(int(tick / 3600), "min belts", s["belts"], s["machines"], "tips", s["tips"], "made", s["made"], "used", s["used"],
                  "res", s["researched"], s["research"], "%.2f" % (s["progress"] or 0), "ground", s["ground"], flush=True)
            next_print = tick + 18000
    s = b.stats(state)
    stats.write(json.dumps(s) + "\n")
    print(json.dumps(s))
    peek = {pid: c for pid, c in state["peek"]}
    with open(os.path.join(args.run, "dump.txt"), "w") as f:
        for m in b.machines.values():
            f.write("%s %s %s work %.2f starved %.2f blocked %.2f at %s\n" % (m.id, m.name, m.item, m.share({"working"}), m.share(STARVED), m.share(BLOCKED), m.corner))
            for item, h in m.inputs.items():
                head = b.occ.get(h.tiles[0]) if h.tiles else None
                src = b.root_source(h)
                bad = b.breaks(h)
                if bad:
                    f.write("   BREAK %s\n" % bad[:4])
                f.write("   in %s len %d done %s src %s head %s kids %d how %s tipat %s\n" % (item, len(h.tiles), h.done, getattr(src, "id", src), peek.get(head["id"]) if head else None, len(h.children), h.how, h.tiles[-1] if h.tiles else None))


if __name__ == "__main__":
    main()
