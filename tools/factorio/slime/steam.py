#!/usr/bin/env python3
"""The loop colony on Nauvis with a vanilla early-game energy chain instead of void power.

Stone furnaces burn coal, fed by their ore inserter. Drills, assemblers, labs and inserters are
electric. Power comes from steam plants (offshore pump, boiler, steam engine) placed on the shore,
and reaches machines through small wooden poles the colony strings out as it needs them. A boiler
burns coal that a burner inserter takes from a loop, so a loop has to grow out to the water and
carry coal there before the starting load runs out.

    steam.py <run dir> [--seed N] [--minutes M] [--port P] [flags]
"""
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from loops import DIR, N, VEC, Colony, Machine, add, parser, run  # noqa: E402

PACK = "automation-science-pack"
ASM, FURNACE, DRILL, LAB, BOILER = "assembling-machine-2", "stone-furnace", "slime-drill-e", "lab", "boiler"
RECIPE = {
    PACK: (ASM, ["copper-plate", "iron-gear-wheel"]),
    "iron-gear-wheel": (ASM, ["iron-plate"]),
    "iron-plate": (FURNACE, ["iron-ore"]),
    "copper-plate": (FURNACE, ["copper-ore"]),
}
KW = {ASM: 150, DRILL: 90, LAB: 60}
INSERTER_KW, COAL_KJ = 13, 4000
POLE_SUPPLY, POLE_WIRE = 2, 7.5  # small wooden pole: a 5 by 5 square, wires up to 7.5 tiles
BURNERS = (FURNACE, BOILER)


def rot(v, k):
    """v turned k quarter turns clockwise."""
    x, y = v
    for _ in range(k):
        x, y = -y, x
    return (x, y)


def rect(cx, cy, w, h):
    return [(x, y) for x in range(math.floor(cx - w / 2 + 0.01), math.floor(cx + w / 2 - 0.01) + 1)
            for y in range(math.floor(cy - h / 2 + 0.01), math.floor(cy + h / 2 - 0.01) + 1)]


class Steam(Colony):
    PACK, RECIPE = PACK, RECIPE
    ORE_OF = {PACK: "copper-ore", "iron-gear-wheel": "iron-ore", "iron-plate": "iron-ore", "copper-plate": "copper-ore",
              "iron-ore": "iron-ore", "copper-ore": "copper-ore", "coal": "coal"}
    ITEMS = ["iron-ore", "copper-ore", "coal", "iron-plate", "copper-plate", "iron-gear-wheel", PACK]
    SIZE = {ASM: 3, FURNACE: 2, DRILL: 3, LAB: 3}
    RAW = {"iron-ore", "copper-ore", "coal"}
    LAB, DRILL, ASSEMBLER, FURNACE = LAB, DRILL, ASM, FURNACE

    def __init__(self, *a):
        super().__init__(*a)
        self.poles, self.covered = [], set()
        self.boilers = []
        self.fuel = {}  # machine id -> fuel items in it, from the last read

    def home_penalty(self, home):
        """Steam needs water: a home far from shore means a long first tendril before power runs out."""
        near = min((math.dist(home, w) for w in self.water), default=200)
        return near * 2

    def feed_wants(self):
        """Furnaces as usual, and with --feeders a boiler running low gets a coal line of its own."""
        wants = super().feed_wants()
        wants += [(b, "coal") for b in self.boilers if b.inserters and 0 <= self.fuel.get(b.id, 0) < 25 and self.tick - b.born > 600]
        return wants

    def port_inserter(self, m, item):
        return "burner-inserter" if m.name == BOILER else "inserter"

    def raw_cooldown(self, item):
        return 600 if item == "coal" else 1800

    def inserter(self, filt):
        return "inserter"

    def typed(self, name, item):
        # a stone furnace's one inserter brings its ore and the coal it burns
        return [self.RECIPE[item][1][0], "coal"] if name == FURNACE else None

    # ---- power
    def add_pole(self, t):
        pid = self.new_id()
        self.op("e", pid, "small-electric-pole", t[0] + 0.5, t[1] + 0.5, N)
        self.occ[t] = {"kind": "pole", "id": pid}
        self.poles.append(t)
        r = POLE_SUPPLY
        self.covered |= {(t[0] + x, t[1] + y) for x in range(-r, r + 1) for y in range(-r, r + 1)}
        self.counts["pole"] += 1

    def reach(self, t):
        return min((math.dist(t, p) for p in self.poles), default=0)

    def power_for(self, tiles):
        """A pole within supply reach of these tiles, with relays back to the grid if it's far.
        Every pole goes within wire reach of one already placed, so the network stays in one piece."""
        if any(t in self.covered for t in tiles):
            return True
        r = POLE_SUPPLY
        spots = {(t[0] + x, t[1] + y) for t in tiles for x in range(-r, r + 1) for y in range(-r, r + 1)}
        spots = [q for q in spots if self.free(q)]
        if not spots:
            self.counts["no_pole_spot"] += 1
            return False
        best = min(spots, key=self.reach)
        for _ in range(12):
            if self.reach(best) <= POLE_WIRE:
                self.add_pole(best)
                return True
            near = min(self.poles, key=lambda p: math.dist(p, best))
            hops = [(near[0] + x, near[1] + y) for x in range(-7, 8) for y in range(-7, 8)]
            hops = [q for q in hops if self.free(q) and math.dist(q, near) <= POLE_WIRE]
            if not hops:
                break
            self.add_pole(min(hops, key=lambda q: math.dist(q, best)))
        self.counts["no_pole_path"] += 1
        return False

    def wire_power(self):
        for m in list(self.machines.values()):
            if m.name not in BURNERS and m.tiles:
                self.power_for(m.tiles)
            for t, iid in m.inserters:
                if iid not in getattr(m, "burner_inserters", ()):
                    self.power_for([t])

    # ---- steam plants
    def plant_at(self, spot):
        """Tiles of a pump, boiler and engine for a pump spot, or None if anything is in the way."""
        x, y, k = spot
        b = (x + rot((-0.5, 2), k)[0], y + rot((-0.5, 2), k)[1])
        e = (x + rot((-4, 2), k)[0], y + rot((-4, 2), k)[1])
        flat = k % 2 == 0  # boiler and engine lie east-west when the pump faces north or south
        pump = [(math.floor(x), math.floor(y)), add((math.floor(x), math.floor(y)), rot((0, -1), k))]
        boiler = rect(b[0], b[1], 2, 3) if flat else rect(b[0], b[1], 3, 2)
        engine = rect(e[0], e[1], 5, 3) if flat else rect(e[0], e[1], 3, 5)
        if not all(self.free(t) for t in boiler + engine) or not self.free(pump[0]):
            return None
        return {"spot": spot, "boiler_at": b, "engine_at": e, "pump": pump, "boiler": boiler, "engine": engine}

    def add_plant(self, near):
        spots = self.r.call(c="shore", x=near[0], y=near[1], r=self.opts.water_radius, n=60).get("spots") or []
        for spot in spots:
            p = self.plant_at(spot)
            if not p:
                continue
            x, y, k = p["spot"]
            pid, eid = self.new_id(), self.new_id()
            self.op("e", pid, "offshore-pump", x, y, k * 4)
            m = Machine(self.new_id(), BOILER, p["boiler"][0], None, 0)
            m.tiles = p["boiler"]
            m.burner_inserters = set()
            self.op("m", m.id, BOILER, p["boiler_at"][0], p["boiler_at"][1], (12 + 4 * k) % 16, None)
            self.op("e", eid, "steam-engine", p["engine_at"][0], p["engine_at"][1], (4 + 4 * k) % 16)
            for t in p["pump"]:
                self.occ[t] = {"kind": "plant", "id": pid}
            for t in p["boiler"]:
                self.occ[t] = {"kind": "machine", "machine": m}
            for t in p["engine"]:
                self.occ[t] = {"kind": "plant", "id": eid}
            m.born = self.tick
            self.machines[m.id] = m
            self.boilers.append(m)
            self.op("fuel", m.id, "coal", self.opts.start_coal)
            self.power_for(p["engine"])
            self.counts["plant"] += 1
            return True
        self.counts["no_plant_site"] += 1
        return False

    def feed_boiler(self, b):
        """A burner inserter from a loop belt into the boiler, taking coal. It fuels itself from what it carries."""
        for t, c in self.occ.items():
            if c["kind"] != "belt" or not self.plain(t):
                continue
            for v in VEC.values():
                i1, d = add(t, v), add(t, v, 2)
                if self.free(i1) and d in b.tiles:
                    iid = self.new_id()
                    self.op("i", iid, i1[0] + 0.5, i1[1] + 0.5, DIR[(-v[0], -v[1])], "coal", "burner-inserter")
                    self.op("fuel", iid, "coal", 5)
                    self.occ[i1] = {"kind": "inserter", "id": iid}
                    b.inserters.append((i1, iid))
                    b.burner_inserters.add(iid)
                    b.touches.append(t)
                    b.loop = c["loop"]
                    self.attached[t] += 1
                    self.counts["boiler_fed"] += 1
                    return True
        return False

    def field(self, item):
        """Coal and ore as usual; 'boiler' leads to the spots a loop belt could feed an unfed boiler from."""
        if item != BOILER:
            return super().field(item)
        if item in self.fields and self.tick - self.fields_at[item] < 600:
            return self.fields[item]
        seeds = []
        for b in self.boilers:
            if b.inserters:
                continue
            for t in b.tiles:
                for v in VEC.values():
                    i1, q = add(t, v), add(t, v, 2)
                    if i1 not in b.tiles and q not in b.tiles and self.free(i1) and self.free(q):
                        seeds.append(q)
        dist = {t: 0 for t in seeds}
        queue = list(seeds)
        r = self.opts.radius
        while queue:
            nxt = []
            for t in queue:
                for v in VEC.values():
                    q = add(t, v)
                    if q in dist or q in self.water or abs(q[0]) >= r or abs(q[1]) >= r:
                        continue
                    dist[q] = dist[t] + 1
                    nxt.append(q)
            queue = nxt
        self.fields[item], self.fields_at[item] = dist, self.tick
        return dist

    # ---- demand
    def needs(self, loop):
        """Recipe shortages as usual, plus coal: a furnace or boiler running low makes coal short."""
        short = super().needs(loop)
        # a boiler burns a coal every couple of seconds at full load, so it asks early
        # only once every boiler hangs off a loop: before that, coal seeking would spend the belts the
        # loop needs to reach the water
        fed = all(b.inserters for b in self.boilers)
        if self.opts.coal_sizing and fed and self.coal_supply() < 1.3 * self.coal_demand():
            short.add("coal")  # like a player counting boilers against coal drills
            self.counts["coal_sized_short"] += 1
        low = [m for m in self.machines.values() if m.loop is loop and m.name in BURNERS and "coal" not in getattr(m, "feeds", ())
               and 0 <= self.fuel.get(m.id, 0) < (25 if m.name == BOILER else 3)]
        if low and loop.counts.get("coal", 0) < max(3, loop.length / 40):
            short.add("coal")
            self.counts["fuel_short"] += 1
        return short

    def coal_demand(self):
        """Coal per minute: the electric load through boilers, plus every stone furnace."""
        kw = sum(KW.get(m.name, 0) for m in self.machines.values()) + INSERTER_KW * sum(
            len(m.inserters) - len(getattr(m, "burner_inserters", ())) for m in self.machines.values())
        furnaces = sum(1 for m in self.machines.values() if m.name == FURNACE)
        return (kw + 90 * furnaces) * 60 / COAL_KJ

    def coal_supply(self):
        return 30 * sum(1 for m in self.machines.values() if m.name == DRILL and m.item == "coal")  # 0.5 a second each

    def dark(self):
        """Every boiler cold for its whole status history (30 s)."""
        return bool(self.boilers) and all(len(b.history) == b.history.maxlen and all(s == "no_fuel" for s in b.history)
                                          for b in self.boilers)

    def think(self, state):
        for mid, *_rest in state["machines"]:
            if len(_rest) >= 3:
                self.fuel[mid] = _rest[2]
        # C: a blacked-out colony stops growing, rather than spending its income on a corpse
        self.frozen = bool(self.opts.stop_dark) and self.dark()
        super().think(state)
        for b in self.boilers:
            if not b.inserters and not self.feed_boiler(b) and not self.frozen:
                loop = min(self.loops, key=lambda lp: min((self.field(BOILER).get(t, 1e6) for t in self.loop_tiles(lp.start)), default=1e6))
                for _ in range(self.opts.seek_rate):
                    self.seek(loop, BOILER)
        if self.opts.rescue and self.dark() and self.counts["rescue_coal"] + self.opts.rescue * len(self.boilers) <= self.opts.rescue_total:
            if self.ready("rescue", 3600):
                # B: an engineer hand-feeds the boilers so the electric coal drills can restart, from a limited pocket
                for b in self.boilers:
                    self.op("fuel", b.id, "coal", self.opts.rescue)
                self.counts["rescue"] += 1
                self.counts["rescue_coal"] += self.opts.rescue * len(self.boilers)
        electric = [m for m in self.machines.values() if m.name not in BURNERS and m.history]
        # low_power is a short supply; no_power is only a machine no pole reaches yet
        low = sum(1 for m in electric if m.history[-1] == "low_power") / max(1, len(electric))
        # a fed boiler hovers at a few coal; what matters is whether it is burning
        fuelled = all(b.history and b.history[-1] != "no_fuel" for b in self.boilers)
        if low > 0.3 and fuelled and self.tick > 3600 and len(self.boilers) < self.opts.max_plants and self.ready("plant", 5400):
            self.add_plant(self.boilers[0].tiles[0] if self.boilers else self.home)
        self.wire_power()

    def begin(self):
        super().begin()
        self.home = self.loops[0].start
        if not self.add_plant(self.home):
            raise SystemExit("no shore for a steam plant within --water-radius of home")
        self.wire_power()

    def stats(self, state):
        s = super().stats(state)
        s.update(poles=len(self.poles), plants=len(self.boilers), boilers_fed=sum(1 for b in self.boilers if b.inserters),
                 boiler_fuel=[self.fuel.get(b.id, -1) for b in self.boilers])
        return s


def main():
    ap = parser()
    ap.set_defaults(minutes=60)
    ap.add_argument("--water-radius", type=int, default=250, help="how far from home to look for shore")
    ap.add_argument("--start-coal", type=int, default=50, help="coal the first boiler starts with (a full fuel slot)")
    ap.add_argument("--max-plants", type=int, default=6)
    ap.add_argument("--rescue", type=int, default=0, help="coal hand-fed to each boiler after 30 s with every boiler cold (0: never)")
    ap.add_argument("--rescue-total", type=int, default=100, help="all the coal the engineer has to hand-feed, over the whole run")
    ap.add_argument("--coal-sizing", type=int, default=0, help="add coal drills while supply is under 1.3 times estimated demand")
    ap.add_argument("--stop-dark", type=int, default=0, help="no growth while every boiler is cold")
    run(Steam, ap.parse_args())


if __name__ == "__main__":
    main()
