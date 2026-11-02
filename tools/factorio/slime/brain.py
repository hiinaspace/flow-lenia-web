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
        self.output_tile = None
        self.missing_since = None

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
        self.dormant = False  # torn back, waiting for its sink to need it again
        self.wake_at = 0
        self.tide = None
        self.stubs = []
        self.clogs = 0
        self.clog_at = 0
        self.seen = set()
        self.fill = 0  # how many of the three sampled tiles hold anything
        self.after_hop = None  # an underground entrance only takes both lanes from straight behind


class Brain:
    def __init__(self, rcon, rng, log, opts):
        self.r, self.rng, self.log, self.opts = rcon, rng, log, opts
        self.stock = opts.budget
        self.waiting = 0
        self.outlets = {}  # free tile -> (item, source, how, splitter direction) left by a torn hypha
        self.tides = []
        self.turned = []
        self.last_used, self.last_used_at = 0, 0
        self.calm = True  # until research flows, and whenever it stalls: no sloshing or mixing
        self.links = []
        self.peek_owner = {}
        self.mixed = 0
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
        return (c and c.get("hypha") and c["kind"] == "belt" and not c.get("stub")
                and (c["hypha"].item == item or item in c["hypha"].seen))

    # ---- fields: BFS distance to whatever a tip of this item should reach
    def field(self, item, force=False):
        if not force and item in self.fields and self.tick - self.fields_at[item] < 240:
            return self.fields[item]
        seeds = set()
        ore = ORE_OF[item]
        if item.endswith("-ore"):
            seeds.update(t for t, o in self.ore.items() if o == item and t not in self.occ)
            seeds.update(t for t, o in self.outlets.items() if o[0] == item and self.free(t))
        else:
            for h in self.hyphae:
                if h.item == item and h.done and not h.tide:
                    seeds.update(self.tap_spots(h))
            seeds.update(t for t, o in self.outlets.items() if o[0] == item and self.free(t))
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
            if not c or c["kind"] != "belt" or c.get("turned") is not None:
                continue
            flow = VEC[c["dir"]]
            for perp in ((-flow[1], flow[0]), (flow[1], -flow[0])):
                side = add(b, perp)
                if not self.free(side):
                    continue
                up = add(b, flow, -1)
                cu = self.occ.get(up)
                if cu and cu["kind"] == "belt" and cu["hypha"] is h and cu["dir"] == c["dir"] and cu.get("turned") is None and self.free(add(up, perp)):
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
        self.stock -= 1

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
                m.output_tile = ins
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
            if not (c and c["kind"] == "belt" and not c.get("stub") and c.get("turned") is None and not c["hypha"].tide and c["hypha"].item == h.item
                    and c["hypha"] not in self.family(h)):
                continue
            flow = VEC[c["dir"]]
            perp = (-v[0], -v[1])  # from trunk towards tip
            if flow[0] * perp[0] + flow[1] * perp[1] != 0:
                continue
            up = add(b, flow, -1)
            cu = self.occ.get(up)
            other = add(up, perp)
            if not (cu and cu["kind"] == "belt" and cu.get("turned") is None and cu["hypha"] is c["hypha"] and cu["dir"] == c["dir"] and self.free(other)):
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
            self.stock -= 2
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

    def remove_stub(self, h, stub):
        h.stubs.remove(stub)
        for t in reversed(stub["tiles"]):
            c = self.occ.pop(t, None)
            if c:
                self.op("x", c["id"])
                self.stock += 1

    def pop_tile(self, h):
        t = h.tiles.pop()
        for stub in [x for x in h.stubs if x["at"] == t]:
            self.remove_stub(h, stub)
        c = self.occ.pop(t, None)
        if c:
            self.op("x", c["id"])
            self.stock += 1

    def tear(self):
        """Pool empty and a tip waiting: rip back a full branch nobody is short of. Its items spill."""
        options = []
        for h in self.hyphae:
            if not h.done or h.tide or h.children or len(h.tiles) < 12 or not isinstance(h.sink, Machine):
                continue
            if h.fill >= 2 and h.sink.share(STARVED) < 0.5:
                options.append(h)
        if not options:
            return False
        h = max(options, key=lambda x: len(x.tiles) + self.rng.uniform(0, 30))
        n = self.rng.randint(8, len(h.tiles) - 3)
        keep = len(h.tiles) - n
        # the new tip has to be a plain belt
        while keep < len(h.tiles) and self.occ.get(h.tiles[keep - 1], {}).get("kind") != "belt":
            keep += 1
        kinds = [self.occ.get(t, {}).get("kind") for t in h.tiles[keep:]]
        if not kinds or "splitter" in kinds or kinds.count("under") % 2:
            return False
        tip = h.tiles[-1]
        flow = VEC[self.occ[tip]["dir"]]
        self.outlets[tip] = (h.item, h.source, h.how, flow)
        while len(h.tiles) > keep:
            self.pop_tile(h)
        h.done, h.source, h.how, h.after_hop = False, None, None, None
        h.dormant, h.wake_at = True, self.tick + self.rng.randint(1800, 7200)
        self.counts["tear"] += 1
        return True

    def breaks(self, h):
        """Places where a finished path doesn't actually feed the next tile towards its sink."""
        out = []
        for i in range(1, len(h.tiles)):
            a, b = h.tiles[i], h.tiles[i - 1]
            c = self.occ.get(a)
            if h.tide or (c and c.get("turned") is not None):
                continue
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

    def reconnect(self, h):
        """A regrowing tip on a torn hypha's old end takes over that outlet."""
        tip = h.tiles[-1]
        o = self.outlets.get(tip)
        if not (o and o[0] == h.item):
            return False
        if o[3] and self.flow_of(tip) == (-o[3][0], -o[3][1]) and o[2] == "splitter":
            return False
        del self.outlets[tip]
        h.source, h.how, h.done, h.completed = o[1], o[2], True, self.tick
        self.counts["reconnect"] += 1
        return True

    def step_tip(self, h):
        tip = h.tiles[-1]
        if self.stock < 3:
            self.waiting += 1
            return
        if self.reconnect(h):
            return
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
        for v in VEC.values():
            q = add(tip, v)
            o = self.outlets.get(q)
            if o and o[0] == h.item and self.free(q):
                self.place_belt(h, q, DIR[(-v[0], -v[1])])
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
            if not c or c["kind"] != "belt" or c.get("turned") is not None:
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
        growing = sum(1 for h in self.hyphae if not h.done and not h.dormant)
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
                    self.unclog(h, head, item)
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
        out, self.peek_owner = [], {}
        for h in self.hyphae:
            if not h.tiles:
                continue
            for t in {h.tiles[0], h.tiles[len(h.tiles) // 2], h.tiles[-1]}:
                c = self.occ.get(t)
                if c and "id" in c:
                    out.append(c["id"])
                    self.peek_owner[c["id"]] = h
        return out

    def note_contents(self, peek):
        self.mixed = 0
        for h in self.hyphae:
            h.fill = 0
        for pid, content in peek.items():
            h = self.peek_owner.get(pid)
            if not h:
                continue
            if content:
                h.fill += 1
            foreign = [k for k in content if k != h.item]
            if foreign:
                self.mixed += 1
                h.seen.update(foreign)

    # ---- sloshing
    def plain(self, h, i):
        c = self.occ.get(h.tiles[i])
        return c and c["kind"] == "belt" and c.get("turned") is None

    def start_tide(self, h, i, j, ticks, sump):
        """Run tiles i..j backwards for a while, keeping their items. With a sump, into a side stub."""
        if h.tide or j >= len(h.tiles) - 1 or not all(self.plain(h, k) for k in range(i, j + 1)):
            return False
        saved = {}
        for k in range(i, j + 1):
            t, nxt = h.tiles[k], h.tiles[k + 1]
            saved[t] = self.occ[t]["dir"]
            flow = DIR.get((nxt[0] - t[0], nxt[1] - t[1]))
            if flow is None:
                return self.undo_saved(saved)
            self.set_dir(t, flow)
        stub = None
        if sump:
            stub = next((x for x in h.stubs if x["at"] == h.tiles[j]), None) or self.make_stub(h, h.tiles[j])
            if stub:
                self.point_stub(stub, True)
                self.set_dir(h.tiles[j], DIR[stub["out"]])
        h.tide = {"saved": saved, "end": self.tick + ticks, "stub": stub}
        self.tides.append(h)
        self.counts["tide"] += 1
        return True

    def undo_saved(self, saved):
        for t, flow in saved.items():
            self.set_dir(t, flow)
        return False

    def set_dir(self, t, flow):
        c = self.occ[t]
        if c["dir"] != flow:
            c["dir"] = flow
            self.op("d", c["id"], flow)

    def make_stub(self, h, at):
        if self.stock < 8:
            return None
        options = list(VEC.values())
        self.rng.shuffle(options)
        for v in options:
            run = []
            t = add(at, v)
            while len(run) < self.rng.randint(2, 7) and self.free(t):
                run.append(t)
                t = add(t, v)
            if len(run) < 2:
                continue
            stub = {"at": at, "tiles": run, "out": v}
            for t in run:
                bid = self.new_id()
                self.op("b", bid, t[0] + 0.5, t[1] + 0.5, DIR[v])
                self.occ[t] = {"kind": "belt", "id": bid, "hypha": h, "dir": DIR[v], "stub": True}
                self.stock -= 1
            h.stubs.append(stub)
            self.counts["stub"] += 1
            return stub
        return None

    def point_stub(self, stub, inward):
        v = stub["out"]
        flow = DIR[v] if inward else DIR[(-v[0], -v[1])]
        for t in stub["tiles"]:
            if t in self.occ:
                self.set_dir(t, flow)

    def end_tides(self):
        for h in list(self.tides):
            if self.tick < h.tide["end"]:
                continue
            for t, flow in h.tide["saved"].items():
                if t in self.occ:
                    self.set_dir(t, flow)
            if h.tide["stub"] and h.tide["stub"] in h.stubs:
                self.point_stub(h.tide["stub"], False)  # now it feeds back into the branch
            h.tide = None
            self.tides.remove(h)

    def unclog(self, h, head, item):
        """Wrong items at a dead end: wash them back into a stub, and after that throw them out."""
        for link in [x for x in self.links if x["end"] and x["b"] is h]:
            self.remove_link(link)
        if h.tide:
            return
        if h.clogs >= 2:
            # washing didn't help: throw items off the head until it's clean
            for _ in range(2):
                self.op("spit", head["id"], item)
            self.counts["spit"] += 2
            for stub in list(h.stubs):
                self.remove_stub(h, stub)
                self.counts["stub_spilled"] += 1
            if self.tick >= h.clog_at:
                h.clogs, h.clog_at = 0, self.tick + 1800
            return
        if self.tick < h.clog_at:
            return
        h.clog_at = self.tick + 900
        h.clogs += 1
        self.counts["clog"] += 1
        j = min(len(h.tiles) - 2, self.rng.randint(4, 16))
        if j >= 1:
            self.start_tide(h, 0, j, self.rng.randint(180, 480), True)

    def slosh(self, peek):
        self.end_tides()
        if self.calm or self.opts.slosh <= 0 or len(self.tides) >= 8 or self.rng.random() > 0.12 * self.opts.slosh:
            return
        full = [h for h in self.hyphae if h.done and not h.tide and len(h.tiles) >= 10]
        full = [h for h in full if h.fill >= 2]
        if not full:
            return
        h = self.rng.choice(full)
        size = self.rng.randint(5, min(30, len(h.tiles) - 2))
        i = self.rng.randint(0, len(h.tiles) - 2 - size)
        self.start_tide(h, i, i + size, self.rng.randint(90, 420), self.rng.random() < 0.3)

    # ---- turning single belts
    def turn_options(self, h):
        """(kind, tile, neighbour): belts on h that could side-load a neighbour instead of their next tile."""
        out = []
        for k in self.rng.sample(range(1, len(h.tiles) - 1), min(30, len(h.tiles) - 2)):
            t = h.tiles[k]
            c = self.occ.get(t)
            if not c or c["kind"] != "belt" or c.get("turned") is not None:
                continue
            flow = VEC[c["dir"]]
            for v in VEC.values():
                if v == flow or v == (-flow[0], -flow[1]):
                    continue
                n = add(t, v)
                cn = self.occ.get(n)
                if not cn or cn["kind"] != "belt" or cn.get("turned") is not None or add(n, VEC[cn["dir"]]) == t:
                    continue
                other = cn["hypha"]
                if other is h and not cn.get("stub"):
                    j = h.tiles.index(n)
                    if abs(j - k) < 3:
                        continue
                    out.append(("cycle" if j > k else "shortcut", t, v))
                elif other is not h and (other.item == h.item or self.rng.random() < self.opts.sushi):
                    out.append(("across" if other.item == h.item else "sushi_turn", t, v))
        return out

    def turn_belts(self):
        for entry in list(self.turned):
            t, c, end = entry
            if self.occ.get(t) is not c:
                self.turned.remove(entry)
            elif self.tick >= end:
                saved = c.pop("turned")
                self.set_dir(t, saved)
                self.turned.remove(entry)
        if self.calm or self.opts.turn <= 0 or len(self.turned) >= 16 or self.rng.random() > 0.3 * self.opts.turn:
            return
        ready = [h for h in self.hyphae if h.done and not h.tide and len(h.tiles) >= 6 and h.fill >= 1]
        if not ready:
            return
        options = self.turn_options(self.rng.choice(ready))
        self.counts["turn_looked"] += 1
        if not options:
            return
        cycles = [o for o in options if o[0] == "cycle"]
        kind, t, v = self.rng.choice(cycles) if cycles and self.rng.random() < 0.6 else self.rng.choice(options)
        c = self.occ[t]
        c["turned"] = c["dir"]
        self.set_dir(t, DIR[v])
        long_turn = self.rng.random() < 0.15
        self.turned.append((t, c, self.tick + (self.rng.randint(900, 2400) if long_turn else self.rng.randint(60, 300))))
        self.counts["turn_" + kind] += 1

    # ---- moving items between branches
    def cross(self):
        self.turn_links()
        if self.calm or self.opts.cross <= 0:
            return
        roll = self.rng.random()
        if roll < 0.05 * self.opts.cross:
            self.add_link()
        elif roll < 0.09 * self.opts.cross:
            self.add_inline_splitter()

    def blocked_full(self, h):
        src = self.root_source(h)
        return h.fill >= 2 or (isinstance(src, Machine) and src.share(BLOCKED) > 0.25)

    def wants_more(self, h):
        return h.done and isinstance(h.sink, Machine) and h.sink.share(STARVED) > 0.3 and h.fill <= 1

    def mix_ok(self, a, b):
        return a.item == b.item or self.rng.random() < self.opts.sushi

    def add_link(self):
        """Inserter from a full branch across a one-tile gap to a hungry one."""
        full = [h for h in self.hyphae if h.done and not h.tide and self.blocked_full(h) and len(h.tiles) > 4]
        self.rng.shuffle(full)
        for a in full[:6]:
            for t in self.rng.sample(a.tiles[1:], min(24, len(a.tiles) - 1)):
                for v in VEC.values():
                    gap, far = add(t, v), add(t, v, 2)
                    c = self.occ.get(far)
                    ct = self.occ.get(t)
                    if not (ct and ct["kind"] == "belt" and self.free(gap) and c and c["kind"] == "belt" and not c.get("stub")):
                        continue
                    b = c["hypha"]
                    if b is a or not self.wants_more(b) or not self.mix_ok(a, b):
                        continue
                    back = DIR[(-v[0], -v[1])]
                    iid = self.place_inserter(gap, back)  # picks up from a, drops on b
                    # mixing is a pulse: left running, it pours in faster than a clog can clear
                    end = self.tick + 3600 if a.item != b.item else None
                    self.links.append({"id": iid, "tile": gap, "a": a, "b": b, "pick": back, "turn": self.tick + 1200, "end": end})
                    self.counts["link"] += 1
                    if a.item != b.item:
                        self.counts["sushi_link"] += 1
                    return True
        return False

    def turn_links(self):
        """Turn an inserter around when the flow it was built for has reversed."""
        for link in list(self.links):
            if link["end"] and self.tick >= link["end"]:
                self.remove_link(link)
                continue
            if self.tick < link["turn"]:
                continue
            link["turn"] = self.tick + 1200
            c = self.occ.get(link["tile"])
            if c and self.blocked_full(link["b"]) and self.wants_more(link["a"]):
                v = VEC[link["pick"]]
                link["pick"] = DIR[(-v[0], -v[1])]
                link["a"], link["b"] = link["b"], link["a"]
                self.set_dir(link["tile"], link["pick"])
                self.counts["link_turn"] += 1

    def remove_link(self, link):
        self.links.remove(link)
        c = self.occ.get(link["tile"])
        if c and c.get("id") == link["id"]:
            del self.occ[link["tile"]]
            self.op("x", link["id"])

    def add_inline_splitter(self):
        """Two branches running side by side the same way get a splitter across them."""
        done = [h for h in self.hyphae if h.done and not h.tide and len(h.tiles) > 6]
        self.rng.shuffle(done)
        for a in done[:8]:
            for k in self.rng.sample(range(2, len(a.tiles) - 2), min(20, len(a.tiles) - 4)):
                t = a.tiles[k]
                ca = self.occ.get(t)
                if not ca or ca["kind"] != "belt" or ca.get("stub") or ca.get("turned") is not None:
                    continue
                flow = VEC[ca["dir"]]
                for perp in ((-flow[1], flow[0]), (flow[1], -flow[0])):
                    q = add(t, perp)
                    cb = self.occ.get(q)
                    if not (cb and cb["kind"] == "belt" and not cb.get("stub") and cb.get("turned") is None and cb["dir"] == ca["dir"]):
                        continue
                    b = cb["hypha"]
                    # a splitter between different items never stops mixing, so same item only
                    if b is a or b.tide or not b.done or a.item != b.item:
                        continue
                    if self.side_fed(t, flow) or self.side_fed(q, flow):
                        continue
                    if not self.flows_on(t, flow) or not self.flows_on(q, flow):
                        continue
                    sid = self.new_id()
                    cx, cy = (t[0] + q[0]) / 2 + 0.5, (t[1] + q[1]) / 2 + 0.5
                    self.op("sp2", sid, ca["id"], cb["id"], cx, cy, ca["dir"])
                    self.occ[t] = {"kind": "splitter", "id": sid, "hypha": a, "dir": ca["dir"]}
                    self.occ[q] = {"kind": "splitter", "id": sid, "hypha": b, "dir": ca["dir"]}
                    self.counts["inline_splitter"] += 1
                    if a.item != b.item:
                        self.counts["sushi_splitter"] += 1
                    return True
        return False

    def side_fed(self, t, flow):
        return any(self.points_at(add(t, v), t) for v in VEC.values() if v not in (flow, (-flow[0], -flow[1])))

    def flows_on(self, t, flow):
        c = self.occ.get(add(t, flow))
        return c and c["kind"] in ("belt", "splitter", "under")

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
        self.stock += self.opts.income * CYCLE / 60
        self.note_contents(peek)
        self.waiting = 0
        for h in list(self.hyphae):
            if h.done:
                continue
            if h.dormant:
                head = self.occ.get(h.tiles[0])
                empty = isinstance(h.sink, Machine) and head and not peek.get(head["id"]) and h.sink.share(STARVED) > 0.4
                if not empty and self.tick < h.wake_at:
                    continue
                h.dormant = False
            if h.fails > 3:
                self.abandon(h)
                continue
            for _ in range(2):
                if not h.done:
                    self.step_tip(h)
        self.retry_inputs()
        self.demand(peek)
        if self.waiting and self.stock < 5:
            self.tear()
        if state["used"] > self.last_used:
            self.last_used, self.last_used_at = state["used"], self.tick
        self.calm = state["used"] == 0 or self.tick - self.last_used_at > 18000
        self.counts["calm_cycles"] += self.calm
        self.slosh(peek)
        self.turn_belts()
        self.cross()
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
        for m in list(self.machines.values()):
            if m.name == "slime-drill":
                continue
            needs = ["automation-science-pack"] if m.name == "slime-lab" else RECIPE[m.item][1]
            for item in needs:
                if item not in m.inputs and self.tick >= m.retry.get(item, 0):
                    self.grow_input(m, item)
            if all(item in m.inputs for item in needs):
                m.missing_since = None
            elif m.missing_since is None:
                m.missing_since = self.tick
            elif self.tick - m.missing_since > 7200 and m.name != "slime-lab":
                self.kill_machine(m)

    def kill_machine(self, m):
        """A cell that can't reach an input dies. Whatever it fed goes back to foraging."""
        for h in list(m.inputs.values()):
            h.children = [c for c in h.children if c in self.hyphae]
            for child in h.children:
                child.source = None
            h.children = []
            self.abandon(h)
        for t in m.tiles:
            self.occ.pop(t, None)
        self.op("x", m.id)
        if m.output_tile:
            c = self.occ.pop(m.output_tile, None)
            if c:
                self.op("x", c["id"])
        del self.machines[m.id]
        for h in self.hyphae:
            if h.source is m:
                h.source, h.how, h.done = None, None, False
                h.bud_at = len(h.tiles) + self.rng.randint(1, 8)
        self.counts["machine_died"] += 1

    def stats(self, state):
        by = collections.Counter(m.name for m in self.machines.values())
        status = collections.Counter(s for _, s, _ in state["machines"])
        return {"tick": state["tick"], "belts": sum(1 for c in self.occ.values() if c["kind"] == "belt"),
                "machines": dict(by), "status": dict(status), "tips": sum(1 for h in self.hyphae if not h.done),
                "made": state["made"], "used": state["used"], "research": state.get("research"),
                "progress": state.get("progress"), "automation": state["automation"], "researched": state["researched"],
                "ground": state["ground"], "spat": state["spat"], "stock": round(self.stock), "mixed": self.mixed,
                "peeked": len(state["peek"]), "tides": len(self.tides), "counts": dict(self.counts)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("run")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--minutes", type=float, default=40)
    ap.add_argument("--port", type=int, default=27015)
    ap.add_argument("--budget", type=float, default=150, help="belts in the pool at the start")
    ap.add_argument("--income", type=float, default=0.3, help="new belts per game second")
    ap.add_argument("--slosh", type=float, default=1, help="how often full branches run backwards")
    ap.add_argument("--turn", type=float, default=1, help="how often single belts turn to side-load a neighbour")
    ap.add_argument("--cross", type=float, default=1, help="how often branches get inserters or splitters between them")
    ap.add_argument("--sushi", type=float, default=0.3, help="chance those are allowed between different items")
    args = ap.parse_args()
    rng = random.Random(args.seed)
    r = Rcon(args.port, "p")
    log = open(os.path.join(args.run, "ops.jsonl"), "w")
    stats = open(os.path.join(args.run, "stats.jsonl"), "w")
    b = Brain(r, rng, log, args)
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
                  "res", s["researched"], s["research"], "ground", s["ground"], "stock", s["stock"], "mixed", s["mixed"], flush=True)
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
