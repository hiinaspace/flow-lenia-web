#!/usr/bin/env python3
"""Grow a red-science colony out of closed belt loops.

Every belt is always on a cycle, so nothing dead-ends and a wrong item just rides past. A loop
grows by rerouting one edge a->b into a bulge a->a'->b'->b, and shrinks by undoing one. Inserters
take only what their machine wants; outputs and drills are gated in the engine by a circuit read
of the whole loop. The brain only decides where to bulge and what to build.

    loops.py <run dir> [--seed N] [--minutes M] [--port P] [flags]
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
CYCLE = 30
PACK = "automation-science-pack"
ROOM = "room"  # a pseudo-item: seeking it leads to open ground
RECIPE = {
    PACK: ("slime-assembler", ["copper-plate", "iron-gear-wheel"]),
    "iron-gear-wheel": ("slime-assembler", ["iron-plate"]),
    "iron-plate": ("slime-furnace", ["iron-ore"]),
    "copper-plate": ("slime-furnace", ["copper-ore"]),
}
ORE_OF = {PACK: "copper-ore", "iron-gear-wheel": "iron-ore", "iron-plate": "iron-ore", "copper-plate": "copper-ore",
          "iron-ore": "iron-ore", "copper-ore": "copper-ore"}
ITEMS = ["iron-ore", "copper-ore", "iron-plate", "copper-plate", "iron-gear-wheel", PACK]
SIZE = {"slime-assembler": 3, "slime-furnace": 2, "slime-drill": 3, "slime-lab": 3}
STARVED = {"no_ingredients", "item_ingredient_shortage", "missing_science_packs", "no_research_in_progress"}
BLOCKED = {"full_output", "waiting_for_space_in_destination", "disabled_by_control_behavior", "waiting_for_source_items"}
TIERS = [("transport-belt", "underground-belt", 4), ("fast-transport-belt", "fast-underground-belt", 6)]


def entropy(counts):
    """Bits of item mixing on a loop: 0 for one item, log2(kinds) when evenly mixed."""
    total = sum(v for v in counts.values() if v > 0)
    return -sum(v / total * math.log2(v / total) for v in counts.values() if v > 0) if total else 0.0


def add(a, b, k=1):
    return (a[0] + b[0] * k, a[1] + b[1] * k)


def towards(a, b):
    """Direction from a to b when they lie on one line, however far apart."""
    dx, dy = b[0] - a[0], b[1] - a[1]
    return DIR[((dx > 0) - (dx < 0), (dy > 0) - (dy < 0))]


class Machine:
    def __init__(self, mid, name, corner, item, size):
        self.id, self.name, self.corner, self.item = mid, name, corner, item
        self.tiles = [(corner[0] + x, corner[1] + y) for x in range(size) for y in range(size)]
        self.inserters = []  # (tile, id)
        self.gated = None  # the entity id whose output the circuit gates
        self.touches = []  # loop tiles this machine depends on
        self.history = collections.deque(maxlen=60)
        self.gate_history = collections.deque(maxlen=120)
        self.born = 0
        self.loop = None

    def share(self, states):
        return sum(1 for s in self.history if s in states) / max(1, len(self.history))


class Loop:
    def __init__(self, reader, start):
        self.reader, self.start = reader, start  # reader: belt id with the circuit read
        self.counts = {}
        self.tier = 0
        self.length = 0
        self.phase = None
        self.gate_at = 0
        self.valve = None
        self.seeking = {}
        self.readers = []  # extra readers, one per stretch once splitters cut the line
        self.reader_on = True


class Colony:
    # what this colony makes, and from what; space.py swaps these for its own chain
    PACK, RECIPE, ORE_OF, ITEMS, SIZE = PACK, RECIPE, ORE_OF, ITEMS, SIZE
    RAW = {"iron-ore", "copper-ore"}
    LAB, DRILL, ASSEMBLER, FURNACE = "slime-lab", "slime-drill", "slime-assembler", "slime-furnace"

    def __init__(self, rcon, rng, log, opts):
        self.r, self.rng, self.log, self.opts = rcon, rng, log, opts
        self.next_id = 1
        self.pending = []
        self.occ = {}
        self.water = set()
        self.ore = {}
        self.nxt, self.prv = {}, {}
        self.attached = collections.Counter()
        self.machines = {}
        self.loops = []
        self.labs = []
        self.fields, self.fields_at = {}, {}
        self.tick = 0
        self.stock = opts.budget
        self.counts = collections.Counter()
        self.cooldown = {}
        self.home = (0, 0)
        self.room_wanted = 0
        self.last_used, self.last_used_at = 0, 0
        self.valves, self.chests = [], []
        self.valve_tiles = set()
        self.dilute = collections.Counter()  # (machine id, item) -> cycles starved with the item on the loop
        self.lines = []
        # feeders draw from their own stream, so a run where none is built matches one without them
        self.frng = random.Random(opts.seed * 7919 + 1)

    def new_id(self):
        self.next_id += 1
        return self.next_id

    def op(self, *args):
        self.pending.append(list(args))

    # ---- queries
    def free(self, t):
        r = self.opts.radius
        return abs(t[0]) < r and abs(t[1]) < r and t not in self.occ and t not in self.water

    def plain(self, t):
        c = self.occ.get(t)
        return c and c["kind"] == "belt"

    def loop_tiles(self, start):
        out, t = [], start
        while True:
            out.append(t)
            t = self.nxt[t]
            if t == start:
                return out

    def field(self, item):
        """Distance to free ore. Belts don't block it, since undergrounds and bulges get past them.
        ROOM leads to open ground: free tiles with a free 7 by 7 around them, near what's built."""
        if item in self.fields and self.tick - self.fields_at[item] < 600:
            return self.fields[item]
        if item == ROOM:
            xs, ys = [t[0] for t in self.occ], [t[1] for t in self.occ]
            seeds = [(x, y) for x in range(min(xs) - 20, max(xs) + 21, 2) for y in range(min(ys) - 20, max(ys) + 21, 2)
                     if all(self.free((x + i, y + j)) and (x + i, y + j) not in self.ore for i in range(-3, 4) for j in range(-3, 4))]
        else:
            seeds = [t for t, o in self.ore.items() if o == item and t not in self.occ]
        dist = {t: 0 for t in seeds}
        queue = collections.deque(seeds)
        r = self.opts.radius
        while queue:
            t = queue.popleft()
            d = dist[t] + 1
            for v in VEC.values():
                q = add(t, v)
                if q in dist or q in self.water or abs(q[0]) >= r or abs(q[1]) >= r:
                    continue
                dist[q] = d
                queue.append(q)
        self.fields[item], self.fields_at[item] = dist, self.tick
        return dist

    # ---- building belts
    def put_belt(self, t, flow, loop):
        bid = self.new_id()
        self.op("b", bid, t[0] + 0.5, t[1] + 0.5, flow, TIERS[loop.tier][0])
        self.occ[t] = {"kind": "belt", "id": bid, "loop": loop, "dir": flow}
        self.stock -= 1
        return bid

    def put_under(self, t, flow, kind, loop):
        uid = self.new_id()
        self.op("u", uid, t[0] + 0.5, t[1] + 0.5, flow, kind, TIERS[loop.tier][1])
        self.occ[t] = {"kind": "under", "id": uid, "loop": loop, "dir": flow, "axis": VEC[flow][0] != 0}
        self.stock -= 1
        return uid

    def turn(self, t, flow):
        c = self.occ[t]
        if c["dir"] != flow:
            c["dir"] = flow
            self.op("d", c["id"], flow)

    def link(self, path):
        for a, b in zip(path, path[1:]):
            self.nxt[a], self.prv[b] = b, a

    def start_loop(self, home):
        x, y = home
        w, h = 10, 6
        ring = [(x + i, y) for i in range(w)] + [(x + w - 1, y + j) for j in range(1, h)]
        ring += [(x + i, y + h - 1) for i in range(w - 2, -1, -1)] + [(x, y + j) for j in range(h - 2, 0, -1)]
        reader = None
        loop = Loop(None, ring[0])
        for i, t in enumerate(ring):
            nxt = ring[(i + 1) % len(ring)]
            bid = self.put_belt(t, DIR[(nxt[0] - t[0], nxt[1] - t[1])], loop)
            reader = reader or bid
        self.link(ring + ring[:1])
        loop.reader = reader
        loop.length = len(ring)
        self.op("r", reader)
        self.attached[ring[0]] += 1  # the reader stays put
        self.loops.append(loop)
        return loop

    def bulge(self, a, n):
        """a->b becomes a->a'->b'->b. No item ever hits an end, because the loop stays closed."""
        b = self.nxt[a]
        if not (self.plain(a) and self.plain(b)):
            return False
        flow = (b[0] - a[0], b[1] - a[1])
        if flow not in DIR or flow[0] * n[0] + flow[1] * n[1] != 0:
            return False
        a1, b1 = add(a, n), add(b, n)
        if not (self.free(a1) and self.free(b1)) or a in self.valve_tiles or b in self.valve_tiles:
            return False
        loop = self.occ[a]["loop"]
        self.turn(a, DIR[n])
        self.put_belt(a1, DIR[flow], loop)
        self.put_belt(b1, DIR[(-n[0], -n[1])], loop)
        self.link([a, a1, b1, b])
        loop.length += 2
        self.counts["bulge"] += 1
        return True

    def under_clear(self, t, v, reach):
        """No other underground on this line close enough to steal the pairing."""
        axis = v[0] != 0
        for k in range(-reach - 1, reach + 2):
            c = self.occ.get(add(t, v, k))
            if c and c.get("axis") == axis and (c["kind"] == "under" or c["kind"] == "line"):
                return False
        return True

    def hop_ok(self, a, n, gap):
        b = self.nxt[a]
        if not (self.plain(a) and self.plain(b)) or a in self.valve_tiles or b in self.valve_tiles:
            return False
        flow = (b[0] - a[0], b[1] - a[1])
        if flow not in DIR or flow[0] * n[0] + flow[1] * n[1] != 0:
            return False
        ends = [add(a, n), add(a, n, gap + 2), add(a, n, gap + 3), add(b, n), add(b, n, gap + 2), add(b, n, gap + 3)]
        return all(self.free(t) for t in ends) and self.under_clear(ends[0], n, gap + 2) and self.under_clear(ends[3], n, gap + 2)

    def hop(self, a, n, gap):
        """A bulge that tunnels: both tracks go under whatever lies within the gap."""
        if not self.hop_ok(a, n, gap):
            return False
        b = self.nxt[a]
        flow = (b[0] - a[0], b[1] - a[1])
        ai, ao, a2 = add(a, n), add(a, n, gap + 2), add(a, n, gap + 3)
        bo, bi, b2 = add(b, n), add(b, n, gap + 2), add(b, n, gap + 3)
        loop = self.occ[a]["loop"]
        back = (-n[0], -n[1])
        self.turn(a, DIR[n])
        self.put_under(ai, DIR[n], "input", loop)
        self.put_under(ao, DIR[n], "output", loop)
        self.put_belt(a2, DIR[flow], loop)
        self.put_belt(b2, DIR[back], loop)
        self.put_under(bi, DIR[back], "input", loop)
        self.put_under(bo, DIR[back], "output", loop)
        self.link([a, ai, ao, a2, b2, bi, bo, b])
        loop.length += 6 + 2 * gap  # items ride the hidden span too
        self.counts["hop"] += 1
        return True

    def unbulge(self, a):
        """Undo a bulge starting at a. Whatever is on the two removed belts spills."""
        a1 = self.nxt[a]
        b1 = self.nxt[a1]
        b = self.nxt[b1]
        if not (self.plain(a) and self.plain(a1) and self.plain(b1) and self.plain(b)):
            return False
        if self.attached[a1] or self.attached[b1]:
            return False
        if abs(a[0] - b[0]) + abs(a[1] - b[1]) != 1:
            return False
        loop = self.occ[a]["loop"]
        if loop.length < 12:
            return False
        self.turn(a, towards(a, b))
        for t in (a1, b1):
            c = self.occ.pop(t)
            self.op("x", c["id"])
            del self.nxt[t], self.prv[t]
            self.stock += 1
        self.link([a, b])
        loop.length -= 2
        self.counts["unbulge"] += 1
        return True

    def tunnel_run(self, loop):
        """Replace a straight, unused stretch with an underground, freeing the tiles between."""
        reach = TIERS[loop.tier][2]
        tiles = self.loop_tiles(loop.start)
        for _ in range(30):
            i = self.rng.randrange(len(tiles))
            run = [tiles[(i + k) % len(tiles)] for k in range(reach + 3)]
            flows = {self.occ[t]["dir"] if self.plain(t) else None for t in run}
            if len(flows) != 1 or None in flows or any(self.attached[t] for t in run):
                continue
            flow = flows.pop()
            v = VEC[flow]
            if any(add(run[k], v) != run[k + 1] for k in range(len(run) - 1)):
                continue
            if not self.under_clear(run[1], v, reach + 2):
                continue
            n = self.rng.randint(3, reach + 1)  # belts swallowed, entrance and exit included
            ent, ext = run[1], run[n]
            for t in run[1:n + 1]:
                c = self.occ.pop(t)
                self.op("x", c["id"])
                del self.nxt[t], self.prv[t]
                self.stock += 1
            self.put_under(ent, flow, "input", loop)
            self.put_under(ext, flow, "output", loop)
            self.link([run[0], ent, ext, run[n + 1]])
            if loop.start in run[1:n + 1]:
                loop.start = run[0]
            self.counts["tunnel"] += 1
            return True
        return False

    # ---- where to bulge
    def align_bonus(self, a1, flow):
        """Lining up with a neighbouring belt running the same way: a bus starting to form."""
        bonus = 0
        for x in range(-2, 3):
            for y in range(-2, 3):
                c = self.occ.get((a1[0] + x, a1[1] + y))
                if c and c.get("dir") == DIR.get(flow) and c.get("loop") is not None:
                    bonus += 1
        return bonus

    def seek(self, loop, item):
        """Push the loop's nearest edge towards ore."""
        if getattr(self, "frozen", False):
            self.counts["seek_frozen"] += 1
            return False
        if self.stock < 8:
            self.counts["seek_waiting"] += 1
            self.shed(loop)
            return False
        field = self.field(item)
        tiles = self.loop_tiles(loop.start)
        if len(tiles) > 400:
            tiles = self.rng.sample(tiles, 400)
        if loop.phase is None:
            loop.phase = [self.rng.uniform(0, 6.28) for _ in range(3)]
        p = loop.phase
        options = []
        for a in tiles:
            b = self.nxt[a]
            if not (self.plain(a) and self.plain(b)):
                continue
            flow = (b[0] - a[0], b[1] - a[1])
            if flow not in DIR:
                continue
            for n in ((-flow[1], flow[0]), (flow[1], -flow[0])):
                a1, b1 = add(a, n), add(b, n)
                if not (self.free(a1) and self.free(b1)):
                    continue
                wob = 6 * math.sin(a1[0] / 11 + p[0]) * math.cos(a1[1] / 9 + p[1]) + 3 * math.sin((a1[0] + a1[1]) / 5 + p[2])
                noise = self.rng.gauss(0, self.opts.noise)
                if self.free(add(a, n, 2)) and self.free(add(b, n, 2)):
                    base = field.get(a1, 1e6) + field.get(b1, 1e6)
                    options.append((base + wob + noise - self.opts.align * self.align_bonus(a1, flow), a, n, 0))
                elif self.opts.hop:
                    # something lies just beyond: tunnel under it to the first gap that fits
                    for gap in range(1, TIERS[loop.tier][2] + 1):
                        if self.hop_ok(a, n, gap):
                            far = add(a, n, gap + 3)
                            options.append((2 * field.get(far, 1e6) + 2 * gap + 4 + wob + noise, a, n, gap))
                            break
        options.sort(key=lambda o: o[0])
        for _, a, n, gap in options[:5]:
            if (self.hop(a, n, gap) if gap else self.bulge(a, n)):
                self.counts["seek_hop" if gap else "seek_bulge"] += 1
                return True
        self.counts["seek_blocked"] += 1
        return False

    def writhe(self, loop):
        """With nothing urgent the loop keeps moving a little, like a live thing, always closed."""
        if self.opts.calm and (self.last_used == 0 or self.tick - self.last_used_at > 18000):
            return  # quiet until research flows, and whenever it stalls
        tiles = self.loop_tiles(loop.start)
        a = self.rng.choice(tiles)
        if self.rng.random() < 0.5 and self.stock > 40:
            b = self.nxt[a]
            flow = (b[0] - a[0], b[1] - a[1])
            if flow in DIR:
                n = self.rng.choice(((-flow[1], flow[0]), (flow[1], -flow[0])))
                if self.bulge(a, n):
                    self.counts["writhe_bulge"] += 1
        elif self.unbulge(a):
            self.counts["writhe_unbulge"] += 1

    def shed(self, loop):
        """Short of belts: take back bulges nothing depends on."""
        tiles = self.loop_tiles(loop.start)
        self.rng.shuffle(tiles)
        for a in tiles[:60]:
            if self.unbulge(a):
                return True
        return False

    # ---- many loops
    def pinch(self, loop):
        """Where a loop runs back alongside itself, turn two belts so it becomes two closed loops."""
        tiles = self.loop_tiles(loop.start)
        index = {t: i for i, t in enumerate(tiles)}
        for p in self.rng.sample(tiles, min(200, len(tiles))):
            np_ = self.nxt[p]
            for q in (add(np_, v) for v in VEC.values()):
                if q not in index or q == p or q == self.nxt[np_]:
                    continue
                nq = self.nxt[q]
                if not (self.plain(p) and self.plain(q) and self.plain(np_) and self.plain(nq)):
                    continue
                if abs(p[0] - nq[0]) + abs(p[1] - nq[1]) != 1 or abs(q[0] - np_[0]) + abs(q[1] - np_[1]) != 1:
                    continue
                gap = (index[q] - index[p]) % len(tiles)
                if min(gap, len(tiles) - gap) < self.opts.pinch / 3:
                    continue
                if any(self.attached[t] for t in (p, q, np_, nq)):
                    continue
                self.turn(p, towards(p, nq))
                self.turn(q, towards(q, np_))
                self.nxt[p], self.prv[nq] = nq, p
                self.nxt[q], self.prv[np_] = np_, q
                for t in (p, q, np_, nq):
                    self.attached[t] += 1  # the valve's four belts stay where they are
                    self.valve_tiles.add(t)
                self.split_off(loop, np_, p, q, np_, nq)
                return True
        return False

    def split_off(self, old, start, p, q, np_, nq):
        part = self.loop_tiles(start)
        members = set(part)
        old_reader_here = any(self.occ[t]["id"] == old.reader for t in part)
        rest = self.loop_tiles(p if p not in members else q)
        new = Loop(None, start)
        new.tier = old.tier
        old.start = rest[0]
        # whichever half lost the old reader gets a new one
        lacking, tiles = (old, rest) if old_reader_here else (new, part)
        reader_tile = next(t for t in tiles if self.plain(t) and t not in self.valve_tiles)
        if old_reader_here:
            new.reader, old.reader = old.reader, self.occ[reader_tile]["id"]
        else:
            new.reader = self.occ[reader_tile]["id"]
        self.attached[reader_tile] += 1
        self.op("r", lacking.reader)
        for t in part:
            self.occ[t]["loop"] = new
        old.length, new.length = self.path_length(rest), self.path_length(part)
        for m in self.machines.values():
            if m.loop is old and m.touches and m.touches[0] in members:
                m.loop = new
            if m.gated and m.loop in (old, new):
                self.op("uw", m.gated)
                self.wire_gate(m, m.item, m.loop)
        self.loops.append(new)
        self.valves.append({"p": p, "q": q, "np": np_, "nq": nq, "a": old, "b": new, "open": False, "until": self.tick + 1800})
        self.counts["pinch"] += 1

    def path_length(self, tiles):
        """Tiles an item travels round the loop, the hidden spans of undergrounds included."""
        n = 0
        for t in tiles:
            u = self.nxt[t]
            n += abs(u[0] - t[0]) + abs(u[1] - t[1])
        return n

    def run_valves(self):
        """Opening a valve joins two loops for a few seconds; items cross, then it shuts."""
        for v in self.valves:
            if v["open"] and self.tick >= v["until"]:
                self.op("d", self.occ[v["p"]]["id"], towards(v["p"], v["nq"]))
                self.op("d", self.occ[v["q"]]["id"], towards(v["q"], v["np"]))
                v["open"], v["until"] = False, self.tick + self.rng.randint(600, 1800)
            elif not v["open"] and self.tick >= v["until"]:
                self.op("d", self.occ[v["p"]]["id"], towards(v["p"], v["np"]))
                self.op("d", self.occ[v["q"]]["id"], towards(v["q"], v["nq"]))
                v["open"], v["until"] = True, self.tick + self.rng.randint(600, 1200)
                self.counts["valve_open"] += 1

    def add_splitter(self):
        """A splitter across two neighbouring belts running the same way, on one loop or two."""
        loop = self.rng.choice(self.loops)
        tiles = self.loop_tiles(loop.start)
        for a in self.rng.sample(tiles, min(80, len(tiles))):
            ca = self.occ[a]
            if not self.plain(a) or self.attached[a]:
                continue
            flow = VEC[ca["dir"]]
            if self.prv[a] != add(a, flow, -1) or self.nxt[a] != add(a, flow):
                continue
            for perp in ((-flow[1], flow[0]), (flow[1], -flow[0])):
                b = add(a, perp)
                cb = self.occ.get(b)
                if not (self.plain(b) and cb["dir"] == ca["dir"]) or self.attached[b]:
                    continue
                if self.prv[b] != add(b, flow, -1) or self.nxt[b] != add(b, flow):
                    continue
                sid = self.new_id()
                self.op("sp2", sid, ca["id"], cb["id"], (a[0] + b[0]) / 2 + 0.5, (a[1] + b[1]) / 2 + 0.5, ca["dir"])
                ca["kind"] = cb["kind"] = "splitter"
                ca["id"] = cb["id"] = sid
                self.counts["splitter"] += 1
                self.reread(loop)
                return True
        return False

    def reread(self, loop):
        """A splitter ends a belt line, so each stretch between splitters gets its own reader on the loop's wire."""
        tiles = self.loop_tiles(loop.start)
        starts = [self.nxt[t] for t in tiles if self.occ[t]["kind"] == "splitter" and self.plain(self.nxt[t])]
        for t in starts:
            rid = self.occ[t]["id"]
            if rid in loop.readers:
                continue
            loop.readers.append(rid)
            self.attached[t] += 1
            self.op("r", rid)
            self.op("w", loop.reader, rid)
        if loop.reader_on and starts:
            # the first reader's stretch now also starts at a splitter and is counted there
            loop.reader_on = False
            self.op("r0", loop.reader)

    def upgrade(self, loop):
        """A crowded loop goes up a belt tier, keeping its items. Longer undergrounds come with it."""
        if loop.tier + 1 >= len(TIERS):
            return
        loop.tier += 1
        belt, under, _ = TIERS[loop.tier]
        for t in self.loop_tiles(loop.start):
            c = self.occ[t]
            if c["kind"] == "belt":
                self.op("tier", c["id"], belt)
            elif c["kind"] == "under":
                self.op("tier", c["id"], under)
        self.counts["upgrade"] += 1

    def add_chest(self, loop):
        """A one-stack chest beside the loop: fills when an item is plentiful, pays back when scarce."""
        rich = [i for i in self.ITEMS if loop.counts.get(i, 0) > 0.8 * self.quota(loop, i)]
        if not rich:
            return False
        item = self.rng.choice(rich)
        tiles = [t for t in self.loop_tiles(loop.start) if self.plain(t)]
        for t in self.rng.sample(tiles, min(60, len(tiles))):
            for v in VEC.values():
                if self.chest_line(loop, item, t, v):
                    return True
        return False

    def chest_line(self, loop, item, t, v):
        """Belt, inserter, chest in a line. It turns round: in when plentiful, out when scarce."""
        i1, c1 = add(t, v), add(t, v, 2)
        if not (self.free(i1) and self.free(c1)):
            return False
        iid, cid = self.new_id(), self.new_id()
        self.op("chest", cid, c1[0] + 0.5, c1[1] + 0.5)
        self.occ[c1] = {"kind": "chest", "id": cid}
        self.op("i", iid, i1[0] + 0.5, i1[1] + 0.5, DIR[(-v[0], -v[1])], item, self.inserter(item))
        self.occ[i1] = {"kind": "inserter", "id": iid}
        self.attached[t] += 1
        self.chests.append({"id": iid, "item": item, "loop": loop, "tile": i1, "v": v, "filling": True})
        self.counts["chest"] += 1
        return True

    def run_chests(self):
        for ch in self.chests:
            have = ch["loop"].counts.get(ch["item"], 0)
            q = self.quota(ch["loop"], ch["item"])
            if ch["filling"] and have < 0.3 * q:
                ch["filling"] = False
                self.op("d", ch["id"], DIR[ch["v"]])  # picks from the chest, drops on the belt
                self.counts["chest_turn"] += 1
            elif not ch["filling"] and have > 0.8 * q:
                ch["filling"] = True
                self.op("d", ch["id"], DIR[(-ch["v"][0], -ch["v"][1])])
                self.counts["chest_turn"] += 1

    # ---- machines
    def wire_gate(self, m, item, loop):
        """Engine-side back-pressure: this output only runs while the loop holds few of its item."""
        self.op("w", loop.reader, m.gated)
        self.op("g", m.gated, item, self.quota(loop, item))

    def quota(self, loop, item):
        return max(self.opts.quota_min, int(loop.length * 8 * self.opts.fill / len(self.ITEMS)))

    def bud(self, loop, item):
        """Build the maker of item against two neighbouring belts, or a lab when item is None."""
        name = self.RECIPE[item][0] if item else self.LAB
        size = self.SIZE[name]
        field = self.field(self.ORE_OF.get(item, "iron-ore")) if item else {}
        tiles = self.loop_tiles(loop.start)
        spots = []
        for t in self.rng.sample(tiles, min(160, len(tiles))):
            u = self.nxt[t]
            if abs(u[0] - t[0]) + abs(u[1] - t[1]) != 1 or not (self.plain(t) and self.plain(u)):
                continue
            along = (u[0] - t[0], u[1] - t[1])
            for v in ((-along[1], along[0]), (along[1], -along[0])):
                i1, i2 = add(t, v), add(u, v)
                if not (self.free(i1) and self.free(i2)):
                    continue
                for shift in range(size - 1):
                    near = add(add(i1, v), along, -shift)
                    box = [add(add(near, along, x), v, y) for x in range(size) for y in range(size)]
                    if all(self.free(q) for q in box):
                        cost = field.get(box[0], 0) * (0.3 if item in ("iron-plate", "copper-plate") else 0)
                        spots.append((cost + self.rng.uniform(0, 12), t, u, v, box))
                        break
        if not spots:
            self.room_wanted += 4
            self.counts["no_site"] += 1
            return False
        _, t, u, v, box = min(spots, key=lambda s: s[0])
        along = (u[0] - t[0], u[1] - t[1])
        corner = (min(q[0] for q in box), min(q[1] for q in box))
        m = Machine(self.new_id(), name, corner, item, size)
        self.machine_op(m, v, along)
        for q in m.tiles:
            self.occ[q] = {"kind": "machine", "machine": m}
        m.loop, m.born = loop, self.tick
        i1, i2 = add(t, v), add(u, v)
        back = (-v[0], -v[1])
        in_id = self.new_id()
        typed = self.typed(name, item)
        self.op("i", in_id, i1[0] + 0.5, i1[1] + 0.5, DIR[back], typed, self.inserter(typed))
        self.occ[i1] = {"kind": "inserter", "id": in_id}
        m.inserters.append((i1, in_id))
        m.touches.append(t)
        self.attached[t] += 1
        if item:
            out_id = self.new_id()
            self.op("i", out_id, i2[0] + 0.5, i2[1] + 0.5, DIR[v], None, self.inserter(None))
            self.occ[i2] = {"kind": "inserter", "id": out_id}
            m.inserters.append((i2, out_id))
            m.touches.append(u)
            self.attached[u] += 1
            m.gated = out_id
            self.wire_gate(m, item, loop)
        self.machines[m.id] = m
        self.counts[name] += 1
        if name == self.LAB:
            self.labs.append(m)
        return True

    def machine_op(self, m, v, along):
        size = self.SIZE[m.name]
        self.op("m", m.id, m.name, m.corner[0] + size / 2, m.corner[1] + size / 2, N, m.item if m.name in (self.ASSEMBLER, self.FURNACE) else None)

    def typed(self, name, item):
        # a furnace picks its recipe from whatever ore arrives, so its inserter takes only the intended one
        return self.RECIPE[item][1][0] if name == self.FURNACE else None

    def inserter(self, filt):
        return "slime-inserter"

    def place_drill(self, loop, item):
        """A drill dropping straight on a belt tile, wherever the loop has reached enough ore."""
        field = self.field(item)
        tiles = [t for t in self.loop_tiles(loop.start) if self.plain(t) and field.get(t, 99) <= 3]
        self.rng.shuffle(tiles)
        for t in tiles[:60]:
            for d, v in VEC.items():
                c = add(t, v, -2)
                box = [(c[0] + x, c[1] + y) for x in (-1, 0, 1) for y in (-1, 0, 1)]
                if not all(self.free(q) for q in box):
                    continue
                n = sum(1 for x in range(-2, 3) for y in range(-2, 3) if self.ore.get((c[0] + x, c[1] + y)) == item)
                if n < 8:
                    continue
                m = Machine(self.new_id(), self.DRILL, (c[0] - 1, c[1] - 1), item, 3)
                self.op("m", m.id, self.DRILL, c[0] + 0.5, c[1] + 0.5, d, item)
                for q in m.tiles:
                    self.occ[q] = {"kind": "machine", "machine": m}
                m.loop, m.born, m.gated = loop, self.tick, m.id
                m.touches.append(t)
                self.attached[t] += 1
                self.wire_gate(m, item, loop)
                self.machines[m.id] = m
                self.counts[self.DRILL] += 1
                return True
        return False

    # ---- feeder lines: one item, one way, from a drill of its own to one furnace
    def feed(self):
        """Furnaces get their ore from a line grown out from them to a drill, not from the loop."""
        for line in list(self.lines):
            if not line["done"]:
                self.grow_line(line)
                continue
            d = line.get("drill_machine")
            if d and len(d.history) == d.history.maxlen and d.share({"no_minable_resources"}) > 0.5:
                m = line["consumer"]
                self.drop_line(line)  # mined out: the furnace looks for ore again
                m.lines.remove(line)
                m.feeds.discard(line["item"])
                m.feeder_fails = 0
                self.counts["feeder_mined_out"] += 1
        for m, ore in self.feed_wants():
            if ore in getattr(m, "feeds", ()) or getattr(m, "no_feeder", False) or not self.ready(("feeder", m.id), 1800):
                continue
            if self.plan_line(m, ore):
                m.feeds = getattr(m, "feeds", set()) | {ore}
            else:
                m.feeder_fails = getattr(m, "feeder_fails", 0) + 1
                if m.feeder_fails >= 3:
                    m.no_feeder = True  # it takes its ore from the loop after all
                    self.counts["feeder_gave_up"] += 1

    def feed_wants(self):
        """(consumer, item) pairs that should get a line: furnaces that keep starving for ore."""
        return [(m, self.RECIPE[m.item][1][0]) for m in list(self.machines.values())
                if m.name == self.FURNACE and m.item in self.RECIPE and self.tick - m.born >= 600 and m.share(STARVED) >= 0.5]

    def port_inserter(self, m, item):
        return self.inserter(item)

    def drill_site(self, t, ore, avoid=()):
        """A drill that would drop onto t: (corner, facing), or None."""
        for d, v in VEC.items():
            c = add(t, v, -2)
            box = [(c[0] + x, c[1] + y) for x in (-1, 0, 1) for y in (-1, 0, 1)]
            if not all(self.free(q) and q not in avoid for q in box):
                continue
            if sum(1 for x in range(-2, 3) for y in range(-2, 3) if self.ore.get((c[0] + x, c[1] + y)) == ore) >= 8:
                return (c[0] - 1, c[1] - 1), d
        return None

    def plan_line(self, m, ore):
        """Search from a free port beside the furnace out to a tile a drill could drop onto. Steps
        wobble with a fixed noise field so lines curve, and may tunnel up to 4 tiles under anything."""
        import heapq
        field = self.field(ore)
        best = None
        for t in m.tiles:
            for v in VEC.values():
                p, e = add(t, v), add(t, v, 2)
                if p in m.tiles or e in m.tiles or not (self.free(p) and self.free(e)):
                    continue
                score = field.get(e, 1e6) + self.frng.uniform(0, 3)
                if best is None or score < best[0]:
                    best = (score, p, e, v)
        if best is None:
            self.counts["feeder_no_port"] += 1
            return False
        _, port, start, w0 = best
        phase = [self.frng.uniform(0, 6.28) for _ in range(2)]

        def wobble(t):
            return 0.8 * self.opts.feeder_wobble * (1 + math.sin(t[0] / 4 + phase[0]) * math.cos(t[1] / 5 + phase[1]))

        # states: (tile, outward direction, must go straight); items will flow back along the path.
        # Distances are kept per tile, so a line never crosses itself.
        first = (start, w0, False)
        dist, prev = {start: 0}, {first: None}
        heap = [(field.get(start, 99), 0, 0, first)]
        n, goal = 0, None
        limit = self.opts.feeder_reach
        while heap and n < 40000:
            _, g, _, st = heapq.heappop(heap)
            if g > dist.get(st[0], 1e9):
                continue
            n += 1
            t, w, straight = st
            if not straight and self.drill_site(t, ore, {add(t, w, -1), port}):
                goal = st
                break
            moves = []
            for v in ([w] if straight else VEC.values()):
                if v == (-w[0], -w[1]):
                    continue
                q = add(t, v)
                if self.free(q) and q != port and math.dist(q, start) < limit:
                    moves.append(((q, v, False), 1 + wobble(q) + (0.5 if v != w else 0), None))
            if not straight:
                for gap in range(1, 5):
                    out, inn = add(t, w), add(t, w, gap + 2)
                    over = [add(t, w, k) for k in range(2, gap + 2)]
                    if not self.free(out) or any(self.free(q) for q in over) or not self.free(inn) or not self.free(add(inn, w)):
                        continue
                    if any(q in self.water for q in over) or not self.under_clear(out, w, gap + 2):
                        continue
                    moves.append(((inn, w, True), 3 + gap, out))
                    break
            for st2, cost, out in moves:
                g2 = g + cost
                if g2 < dist.get(st2[0], 1e9):
                    dist[st2[0]], prev[st2] = g2, (st, out)
                    heapq.heappush(heap, (g2 + field.get(st2[0], 99), g2, n, st2))
        if goal is None:
            self.counts["feeder_no_path"] += 1
            return False
        # walk back: steps from the furnace end outward, each ("b", tile, flow) or ("u", out, inn, flow)
        chain, st = [], goal
        while st is not None:
            back = prev[st]
            if back is None:
                chain.append(("b", st[0], st[1]))
                break
            before, out = back
            if out is not None:
                chain.append(("u", out, st[0], st[1]))
            else:
                chain.append(("b", st[0], st[1]))
            st = before
        chain.reverse()
        flat = [step[1] for step in chain] + [step[2] for step in chain if step[0] == "u"] + [port]
        used = set(flat)
        if len(used) != len(flat):
            self.counts["feeder_self_cross"] += 1
            return False
        site = self.drill_site(goal[0], ore, used)
        if site is None:
            self.counts["feeder_drill_overlap"] += 1
            return False
        corner, facing = site
        line = {"item": ore, "consumer": m, "port": port, "steps": chain, "built": 0, "done": False, "ids": [],
                "drill": (corner, facing), "tiles": set()}
        for step in chain:
            for t in ([step[1]] if step[0] == "b" else [step[1], step[2]]):
                self.occ[t] = {"kind": "line", "line": id(line)}
                if step[0] == "u":
                    self.occ[t]["axis"] = step[3][0] != 0  # so other undergrounds keep clear before it's built
                line["tiles"].add(t)
        for x in range(3):
            for y in range(3):
                q = (corner[0] + x, corner[1] + y)
                self.occ[q] = {"kind": "line", "line": id(line)}
                line["tiles"].add(q)
        self.occ[port] = {"kind": "line", "line": id(line)}
        line["tiles"].add(port)
        self.lines.append(line)
        m.lines = getattr(m, "lines", []) + [line]
        self.counts["feeder_planned"] += 1
        self.counts["feeder_planned_tiles"] += len(chain)
        return True

    def grow_line(self, line):
        """Lay a few more of the line's steps, from the furnace outward, then its drill and port."""
        flow_of = lambda w: DIR[(-w[0], -w[1])]  # noqa: E731 - items run back towards the furnace
        for _ in range(self.opts.feeder_rate):
            if self.stock < 8:
                self.counts["feeder_waiting"] += 1
                return  # lines share the loop's belts, and wait for them the same way
            if line["built"] < len(line["steps"]):
                step = line["steps"][line["built"]]
                if step[0] == "b":
                    _, t, w = step
                    bid = self.new_id()
                    self.op("b", bid, t[0] + 0.5, t[1] + 0.5, flow_of(w), "transport-belt")
                    self.occ[t].update(id=bid, dir=flow_of(w))
                    line["ids"].append((t, bid, flow_of(w)))
                else:
                    _, out, inn, w = step
                    oid, iid = self.new_id(), self.new_id()
                    self.op("u", iid, inn[0] + 0.5, inn[1] + 0.5, flow_of(w), "input", "underground-belt")
                    self.op("u", oid, out[0] + 0.5, out[1] + 0.5, flow_of(w), "output", "underground-belt")
                    axis = w[0] != 0
                    self.occ[inn].update(id=iid, dir=flow_of(w), axis=axis)
                    self.occ[out].update(id=oid, dir=flow_of(w), axis=axis)
                    line["ids"] += [(inn, iid, flow_of(w)), (out, oid, flow_of(w))]
                self.stock -= 1
                line["built"] += 1
                continue
            m, ore = line["consumer"], line["item"]
            corner, facing = line["drill"]
            d = Machine(self.new_id(), self.DRILL, corner, ore, 3)
            self.op("m", d.id, self.DRILL, corner[0] + 1.5, corner[1] + 1.5, facing, ore)
            for q in d.tiles:
                self.occ[q] = {"kind": "line", "line": id(line), "machine": d}
            d.born = self.tick
            self.machines[d.id] = d
            line["drill_machine"] = d
            port, start = line["port"], line["steps"][0][1]
            pid = self.new_id()
            kind = self.port_inserter(m, ore)
            self.op("i", pid, port[0] + 0.5, port[1] + 0.5, DIR[(start[0] - port[0], start[1] - port[1])], ore, kind)
            self.occ[port] = {"kind": "inserter", "id": pid}
            m.inserters.append((port, pid))
            line["port_id"] = pid
            if kind == "burner-inserter":
                m.burner_inserters = getattr(m, "burner_inserters", set()) | {pid}
                self.op("fuel", pid, "coal", 5)
            line["done"] = True
            self.counts["feeder_done"] += 1
            return

    def drop_line(self, line):
        for t, bid, _ in line["ids"]:
            self.op("x", bid)
        d = line.get("drill_machine")
        if d:
            self.op("x", d.id)
            self.machines.pop(d.id, None)
        pid = line.get("port_id")
        if pid:
            self.op("x", pid)
            m = line["consumer"]
            m.inserters = [(t, i) for t, i in m.inserters if i != pid]
        for t in line["tiles"]:
            c = self.occ.get(t)
            # only what the line still holds: its tiles, and the port while its own inserter stands there
            if c and (c["kind"] == "line" or (t == line["port"] and pid and c.get("id") == pid)):
                self.occ.pop(t, None)
        self.lines.remove(line)
        self.counts["feeder_dropped"] += 1

    def line_belts(self):
        return [[bid, flow] for line in self.lines for _, bid, flow in line["ids"]]

    def kill(self, m):
        """A machine in a bad spot dies and leaves its contents on the ground."""
        for line in getattr(m, "lines", []):
            if line in self.lines:
                self.drop_line(line)
        for t, iid in m.inserters:
            self.occ.pop(t, None)
            self.op("x", iid)
        for t in m.touches:
            self.attached[t] -= 1
        for t in m.tiles:
            self.occ.pop(t, None)
        self.op("x", m.id)
        del self.machines[m.id]
        if m in self.labs:
            self.labs.remove(m)
        self.counts["died"] += 1

    # ---- demand
    def makers(self, item, loop=None):
        return [m for m in self.machines.values() if m.item == item and (loop is None or m.loop is loop)]

    def ready(self, key, ticks):
        if self.tick < self.cooldown.get(key, 0):
            return False
        self.cooldown[key] = self.tick + ticks
        return True

    def needs(self, loop):
        """Items this loop's machines are hungry for and the belt doesn't hold.

        A consumer starving while its item is on the loop is diluted: the item is there but too thin
        to reach it. With --dilute N that counts as short after N cycles, so supply grows anyway."""
        short, hit = set(), set()
        mine = {m.id for m in self.machines.values() if m.loop is loop}
        for m in self.machines.values():
            if m.loop is not loop or m.name == self.DRILL or m.share(STARVED) < 0.5 or self.tick - m.born < 600:
                continue
            if m.name != self.LAB and m.item not in self.RECIPE:
                continue
            wanted = [self.PACK] if m.name == self.LAB else self.RECIPE[m.item][1]
            for item in wanted:
                if item in getattr(m, "feeds", ()):
                    continue  # a feeder line brings it, built or on its way
                # on a long loop a few items in transit don't mean the machine will see one soon
                if loop.counts.get(item, 0) < max(3, loop.length / 40):
                    short.add(item)
                    continue
                key = (m.id, item)
                hit.add(key)
                self.dilute[key] += 1
                self.counts["diluted"] += 1
                if self.opts.dilute and self.dilute[key] >= self.opts.dilute:
                    short.add(item)
                    self.counts["diluted_short"] += 1
        for key in list(self.dilute):
            if key[0] in mine and key not in hit:  # other loops keep their counts
                del self.dilute[key]
        return short

    def demand(self):
        for loop in self.loops:
            if not self.labs and self.bud(loop, None):
                continue
            short = self.needs(loop)
            for item in sorted(short):
                makers = self.makers(item, loop)
                if item in self.RAW:
                    if makers and not self.ready(("ore", id(loop), item), self.raw_cooldown(item)):
                        continue
                    if self.place_drill(loop, item):
                        continue
                    for _ in range(self.opts.seek_rate):
                        self.seek(loop, item)
                    continue
                busy = sum(m.share({"working"}) for m in makers) / max(1, len(makers))
                if (not makers or busy > 0.7) and self.ready(("bud", id(loop), item), 2700 if makers else 120):
                    self.bud(loop, item)
            self.grow_labs(loop)
            if self.room_wanted > 0 and self.stock > 12:
                self.room_wanted -= 1
                if not self.make_room(loop) and self.opts.room_seek:
                    # hemmed in, by feeder lines say: tunnel out towards open ground like a seek for ore
                    for _ in range(self.opts.seek_rate):
                        if self.seek(loop, ROOM):
                            self.counts["room_seek"] += 1
            if self.opts.writhe > 0 and self.rng.random() < self.opts.writhe:
                self.writhe(loop)
            if self.opts.tunnel > 0 and self.rng.random() < 0.02 * self.opts.tunnel:
                self.tunnel_run(loop)
            if self.opts.reverse > 0 and not self.valves and self.rng.random() < self.opts.reverse / (3600 / CYCLE):
                self.reverse(loop)
            crowded = sum(1 for m in self.machines.values() if m.loop is loop) >= 10
            if self.opts.tier and crowded and self.ready(("tier", id(loop)), 7200):
                self.upgrade(loop)
            if self.opts.chest > 0 and len(self.chests) < 16 and self.rng.random() < 0.01 * self.opts.chest:
                self.add_chest(loop)
            if self.opts.pinch > 0 and loop.length > self.opts.pinch and len(self.loops) < 4 and self.ready(("pinch", id(loop)), 7200):
                self.pinch(loop)
                break  # the list of loops changed

    def grow_labs(self, loop):
        if self.tick > self.next_lab_at() and self.labs and all(m.share({"working"}) > 0.7 for m in self.labs):
            if len(self.labs) < 12 and self.ready("lab", 7200):
                self.bud(loop, None)

    def after_demand(self):
        if self.opts.feeders:
            self.feed()

    def next_lab_at(self):
        return len(self.labs) * 9000

    def make_room(self, loop):
        """Bulge somewhere there's open ground, to make a site for a machine."""
        tiles = self.loop_tiles(loop.start)
        best = None
        for a in self.rng.sample(tiles, min(30, len(tiles))):
            b = self.nxt[a]
            flow = (b[0] - a[0], b[1] - a[1])
            if flow not in DIR or not (self.plain(a) and self.plain(b)):
                continue
            for n in ((-flow[1], flow[0]), (flow[1], -flow[0])):
                open_ground = sum(1 for x in range(-4, 5) for y in range(-4, 5) if self.free(add(a, (n[0] * 3 + x, n[1] * 3 + y))))
                if self.free(add(a, n)) and self.free(add(b, n)) and (best is None or open_ground > best[0]):
                    best = (open_ground, a, n)
        return bool(best) and self.bulge(best[1], best[2])

    def reverse(self, loop):
        """The whole loop runs the other way. Belts keep their items, so everything sloshes back."""
        tiles = self.loop_tiles(loop.start)
        unders = [t for t in tiles if self.occ[t]["kind"] == "under"]
        for t in tiles:
            p = self.prv[t]
            if self.occ[t]["kind"] == "belt":
                self.turn(t, towards(t, p))
        done = set()
        for t in unders:
            if t in done:
                continue
            mate = self.nxt[t] if self.occ[self.nxt[t]]["kind"] == "under" and self.occ[t].get("axis") is not None else self.prv[t]
            self.op("rot", self.occ[t]["id"])
            done.update((t, mate))
            for q in (t, mate):
                f = VEC[self.occ[q]["dir"]]
                self.occ[q]["dir"] = DIR[(-f[0], -f[1])]
        self.nxt, self.prv = self.swapped(tiles)
        self.counts["reverse"] += 1

    def swapped(self, tiles):
        nxt, prv = dict(self.nxt), dict(self.prv)
        for t in tiles:
            nxt[t], prv[t] = self.prv[t], self.nxt[t]
        return nxt, prv

    # ---- loop
    def begin(self):
        self.op("setup", self.opts.radius + 32)
        self.flush_and_step(2)
        self.load_map()
        home = self.choose_home()
        print("home", home, "ore tiles", len(self.ore), flush=True)
        self.tick = self.r.call(c="results")["tick"]
        self.start_loop(home)

    def load_map(self):
        data = self.r.call(c="map", r=self.opts.radius)
        w = data.get("water") or []
        self.water = {(int(w[i]), int(w[i + 1])) for i in range(0, len(w), 2)}
        self.ore = {(x, y): name for name, x, y in data.get("ore") or []}

    def choose_home(self):
        def middle(name):
            ts = sorted((t for t, o in self.ore.items() if o == name), key=lambda t: t[0] ** 2 + t[1] ** 2)[:300]
            return (sum(t[0] for t in ts) / len(ts), sum(t[1] for t in ts) / len(ts))
        i, c = middle("iron-ore"), middle("copper-ore")
        mx, my = (i[0] + c[0]) / 2, (i[1] + c[1]) / 2
        # away from both patches, along the perpendicular to the line between them
        dx, dy = c[0] - i[0], c[1] - i[1]
        size = math.hypot(dx, dy) or 1
        best = None
        for side in (1, -1):
            hx, hy = mx - side * dy / size * self.opts.home_dist, my + side * dx / size * self.opts.home_dist
            home = (int(hx) - 5, int(hy) - 3)
            box = [(home[0] + x, home[1] + y) for x in range(-6, 18) for y in range(-6, 14)]
            bad = sum(1 for t in box if not self.free(t) or t in self.ore) + self.home_penalty(home)
            if best is None or bad < best[0]:
                best = (bad, home)
        return best[1]

    def raw_cooldown(self, item):
        return 1800

    def home_penalty(self, home):
        return 0

    def flush_and_step(self, n):
        ops, self.pending = self.pending, []
        with open(self.log.name + ".pending", "w") as f:  # what was sent, if the game dies running it
            json.dump(ops, f)
        for i in range(0, len(ops), 400):
            self.r.call(c="ops", ops=ops[i:i + 400])
        self.r.call(c="step", n=n)
        while True:
            st = self.r.call(c="results")
            if not st.get("ran"):
                break
        if ops:
            res = st.get("results") or []
            for i, ok in enumerate(res):
                if not ok:
                    self.counts["failed_ops"] += 1
                    self.counts["fail_" + ops[i][0]] += 1
            self.log.write(json.dumps({"tick": st.get("applied"), "ops": ops}, separators=(",", ":")) + "\n")
            self.log.flush()

    def think(self, state):
        self.tick = state["tick"]
        self.stock += self.opts.income * CYCLE / 60
        for mid, status, made, *_ in state["machines"]:
            if mid in self.machines:
                self.machines[mid].made = made
                self.machines[mid].history.append(status)
        gates = dict(state.get("gates") or [])
        for m in self.machines.values():
            if m.gated and m.gated != m.id:
                m.gate_history.append(gates.get(m.gated) == "disabled_by_control_behavior")
            elif m.gated:
                m.gate_history.append(m.history[-1] == "disabled_by_control_behavior" if m.history else False)
        for loop in self.loops:
            loop.counts = state["loops"].get(str(loop.reader)) or {}
        if state["used"] > self.last_used:
            if self.last_used == 0:
                self.counts["first_pack_tick"] = self.tick
            self.last_used, self.last_used_at = state["used"], self.tick
            self.counts["last_pack_tick"] = self.tick
        self.demand()
        self.after_demand()
        self.run_valves()
        self.run_chests()
        if self.opts.splitter > 0 and self.counts["splitter"] < 60 and self.rng.random() < 0.02 * self.opts.splitter:
            self.add_splitter()
        for loop in self.loops:
            if self.tick >= loop.gate_at:
                loop.gate_at = self.tick + 3600
                for m in self.machines.values():
                    if m.loop is loop and m.gated:
                        self.op("g", m.gated, m.item, self.quota(loop, m.item))
        if self.opts.die:
            self.reap()

    def reap(self):
        """Machines whose output gate has been shut for most of a minute die, unless they're the last maker on their loop."""
        for m in list(self.machines.values()):
            if self.tick - m.born < 14400 or m.name == self.LAB or len(m.history) < m.history.maxlen or getattr(m, "lines", None):
                continue
            shut = sum(m.gate_history) / max(1, len(m.gate_history))
            overbuilt = len(m.gate_history) == m.gate_history.maxlen and shut > 0.9 and len(self.makers(m.item, m.loop)) > 1
            if overbuilt and self.rng.random() < 0.01:
                self.kill(m)

    def check_model(self):
        """The brain's own model: every belt on exactly one closed loop, pointing at the next tile.
        This says nothing about the game; verify_in_game does that."""
        bad, seen = [], set()
        for loop in self.loops:
            t, steps = loop.start, 0
            while True:
                if t in seen:
                    bad.append((t, "shared"))
                    break
                seen.add(t)
                t = self.nxt.get(t)
                steps += 1
                if t is None or steps > 100000:
                    bad.append((loop.start, "open"))
                    break
                if t == loop.start:
                    break
        stray = [t for t, c in self.occ.items() if c["kind"] in ("belt", "under") and t not in seen]
        bad += [(t, "stray") for t in stray[:5]]
        for loop in self.loops:
            if bad:
                break
            for t in self.loop_tiles(loop.start):
                n = self.nxt[t]
                c = self.occ.get(t)
                if not c:
                    bad.append((t, "missing"))
                elif c["kind"] == "belt" and add(t, VEC[c["dir"]]) != n:
                    bad.append((t, "aim"))
        return bad

    def stats(self, state):
        by = collections.Counter(m.name for m in self.machines.values())
        status = collections.Counter(s for _, s, *_ in state["machines"])
        return {"tick": state["tick"], "belts": sum(lp.length for lp in self.loops), "loops": len(self.loops), "machines": dict(by),
                "status": dict(status), "made": state["made"], "used": state["used"], "research": state.get("research"),
                "progress": state.get("progress"), "researched": state["researched"], "ground": state["ground"],
                "stock": round(self.stock), "lengths": [lp.length for lp in self.loops], "valves": len(self.valves),
                "items": {str(lp.reader): lp.counts for lp in self.loops}, "counts": dict(self.counts),
                "line_tiles": sum(len(line["ids"]) for line in self.lines), "lines": len(self.lines),
                "mix_bits": [round(entropy(lp.counts), 3) for lp in self.loops],
                "plates_fed": sum(getattr(m, "made", 0) for m in self.machines.values() if m.name == self.FURNACE and getattr(m, "feeds", None)),
                "plates_loop": sum(getattr(m, "made", 0) for m in self.machines.values() if m.name == self.FURNACE and not getattr(m, "feeds", None)),
                "ore_on_loops": round(sum(lp.counts.get(o, 0) for lp in self.loops for o in ("iron-ore", "copper-ore"))
                                      / max(1, sum(sum(lp.counts.values()) for lp in self.loops)), 3)}


def parser():
    ap = argparse.ArgumentParser()
    ap.add_argument("run")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--minutes", type=float, default=40)
    ap.add_argument("--port", type=int, default=27015)
    ap.add_argument("--radius", type=int, default=200)
    ap.add_argument("--budget", type=float, default=300)
    ap.add_argument("--income", type=float, default=0.5, help="new belts per game second")
    ap.add_argument("--noise", type=float, default=3, help="randomness in where a loop bulges")
    ap.add_argument("--fill", type=float, default=0.5, help="share of a loop's capacity the gates allow")
    ap.add_argument("--quota-min", type=int, default=12, help="a gate never closes below this count")
    ap.add_argument("--home-dist", type=float, default=30, help="how far the first lab sits from the ore")
    ap.add_argument("--seek-rate", type=int, default=2, help="bulges per cycle towards ore")
    ap.add_argument("--hop", type=int, default=1, help="bulges may tunnel under what blocks them")
    ap.add_argument("--tunnel", type=float, default=0, help="how often straight runs become undergrounds")
    ap.add_argument("--align", type=float, default=0, help="pull towards neighbouring belts going the same way")
    ap.add_argument("--writhe", type=float, default=0.15, help="chance per cycle of an idle bulge or retraction")
    ap.add_argument("--reverse", type=float, default=0, help="whole-loop reversals per game minute")
    ap.add_argument("--pinch", type=int, default=0, help="a loop longer than this splits in two, with a valve")
    ap.add_argument("--splitter", type=float, default=0, help="how often splitters join parallel belts")
    ap.add_argument("--tier", type=int, default=0, help="crowded loops upgrade to fast belts")
    ap.add_argument("--chest", type=float, default=0, help="how often one-stack buffer chests get added")
    ap.add_argument("--calm", type=int, default=0, help="no writhing before the first pack or during stalls")
    ap.add_argument("--die", type=int, default=1, help="idle machines die")
    ap.add_argument("--dilute", type=int, default=0, help="cycles a consumer starves with its item on the loop before that counts as short (0: never)")
    ap.add_argument("--feeders", type=int, default=0, help="furnaces grow single-item ore lines to drills of their own")
    ap.add_argument("--feeder-rate", type=int, default=2, help="line steps laid per cycle")
    ap.add_argument("--room-seek", type=int, default=0, help="a loop with no room to bulge seeks open ground, tunnelling if it must")
    ap.add_argument("--feeder-wobble", type=float, default=1, help="how strongly lines bend to a noise field")
    ap.add_argument("--feeder-reach", type=float, default=70, help="how far a line may search from its furnace")
    return ap


def run(cls, args):
    rng = random.Random(args.seed)
    r = Rcon(args.port, "p")
    log = open(os.path.join(args.run, "ops.jsonl"), "w")
    stats = open(os.path.join(args.run, "stats.jsonl"), "w")
    c = cls(r, rng, log, args)
    if r.call(c="results")["tick"] > 600:
        raise SystemExit("this server's game is already running; is another run on this port?")
    r.call(c="pause", v=True)
    r.call(c="speed", v=1000)
    c.begin()
    end = args.minutes * 3600
    tick, next_print = 0, 0
    while tick < end:
        c.flush_and_step(CYCLE)
        gates = [m.gated for m in c.machines.values() if m.gated and m.gated != m.id]
        state = r.call(c="read", readers=[lp.reader for lp in c.loops], gates=gates)
        tick = state["tick"]
        c.think(state)
        if tick >= next_print:
            s = c.stats(state)
            stats.write(json.dumps(s) + "\n")
            stats.flush()
            print(int(tick / 3600), "min belts", s["belts"], s["machines"], "made", s["made"], "used", s["used"], "res", s["researched"],
                  "ground", s["ground"], "stock", s["stock"], "items", list(s["items"].values())[:1], flush=True)
            next_print = tick + 18000
    s = c.stats(state)
    stats.write(json.dumps(s) + "\n")
    print(json.dumps(s))
    c.flush_and_step(2)
    print("model broken", c.check_model()[:6])
    # an open valve is meant to disagree with the model, so it isn't checked
    belts = [[c.occ[t]["id"], c.occ[t]["dir"]] for lp in c.loops for t in c.loop_tiles(lp.start) if t not in c.valve_tiles]
    belts += c.line_belts()
    bad = r.call(c="verify", belts=belts)
    print("game broken", bad)
    s["game_broken"] = bad.get("bad", -1)
    if hasattr(c, "floor_shape"):
        s["floor_shape"] = c.floor_shape()
        print("floor", s["floor_shape"])
    stats.write(json.dumps(s) + "\n")
    stats.close()


if __name__ == "__main__":
    run(Colony, parser().parse_args())
