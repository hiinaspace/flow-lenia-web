#!/usr/bin/env python3
"""The loop colony built by hand, by a swarm of biters from a nest (mod: swarm.lua).

The brain plans as loops.py does, but nothing it asks for appears at once: each op leaves a ghost,
and a biter has to carry the item out from the nest and build it. The nest hand-crafts those items
from what the biters bring home: stone and ore dug by hand, ore hand-fed into furnaces and plates
taken back out, and whatever lies spilled on the ground. A biter that builds an assembler or a lab
becomes it, and the nest grows a new one. Ghost machines count as starving, so the brain plans the
whole first chain before anything is built and the hand stage comes out of the biters' choices.

    swarm.py <run dir> [--seed N] [--minutes M] [--port P] [flags]
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from loops import Colony, parser, run  # noqa: E402


class Swarm(Colony):
    def __init__(self, *a):
        super().__init__(*a)
        self.swarm = {}
        self.unbuilt = set()

    def start_loop(self, home):
        if not self.loops:
            # the nest sits off the first loop's west end
            x, y = home
            for tx in range(x - 8, x - 1):
                for ty in range(y - 1, y + 6):
                    self.occ[(tx, ty)] = {"kind": "nest"}
            kit = {"iron-plate": self.opts.kit, "copper-plate": self.opts.kit // 4} if self.opts.kit else {}
            self.op("swarm", x - 4.5, y + 2.5, self.opts.biters, self.opts.biter_cap, self.opts.spores, self.opts.regrow, kit)
        return super().start_loop(home)

    def think(self, state):
        self.swarm = state.get("swarm") or {}
        for m in state["machines"]:
            if m[1] == "ghost":
                self.unbuilt.add(m[0])
                m[1] = "no_ingredients"  # so the brain plans what an unbuilt machine will need
            elif m[0] in self.unbuilt and m[0] in self.machines:
                # its life starts now, for reaping and for reading starvation
                self.unbuilt.discard(m[0])
                self.machines[m[0]].born = state["tick"]
                self.machines[m[0]].history.clear()
        super().think(state)

    def backlogged(self):
        return self.swarm.get("ghosts", 0) > self.opts.backlog

    def demand(self):
        if self.backlogged():
            self.counts["backlogged"] += 1
            return
        super().demand()

    def after_demand(self):
        if not self.backlogged():
            super().after_demand()

    def stats(self, state):
        s = super().stats(state)
        sw = state.get("swarm") or {}
        s.update(ghosts=sw.get("ghosts"), biters=sw.get("workers"), store=sw.get("store"), swarm=sw.get("stats"), jobs=sw.get("jobs"))
        return s


def main():
    ap = parser()
    ap.set_defaults(minutes=60, dilute=20, feeders=1, room_seek=1, budget=100000, income=0)
    ap.add_argument("--biters", type=int, default=5, help="biters the nest starts with")
    ap.add_argument("--biter-cap", type=int, default=8, help="the nest regrows biters up to this many")
    ap.add_argument("--regrow", type=int, default=1200, help="ticks between new biters")
    ap.add_argument("--spores", type=int, default=1, help="a biter that builds an assembler or lab becomes it")
    ap.add_argument("--kit", type=int, default=0, help="iron plates the nest starts with, and a quarter as many copper")
    ap.add_argument("--backlog", type=int, default=60, help="no new growth while more ghosts than this wait to be built")
    run(Swarm, ap.parse_args())


if __name__ == "__main__":
    main()
