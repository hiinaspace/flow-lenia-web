#!/usr/bin/env bash
# Stage 0: seeded-role invasions, then evolving arms. One thread per world.
# Run from the repo root; outputs land in runs/motes/stage0/.
set -u
export RAYON_NUM_THREADS=1
BIN=runs/bin/motes-stage0
R=runs/motes/stage0
jobs=$R/jobs.txt
: > "$jobs"
for e in drift static; do for rule in free kill cost; do for s in 1 2 3; do
  for pair in plant:grazer grazer:plant plant:biter biter:plant grazer:biter biter:grazer; do
    a=${pair%:*}; b=${pair#*:}
    echo "$BIN roles $R/roles/$e-$rule/$a-$b-$s --phys $R/phys/$e-$rule.json --resident $a --invader $b --seed $s --burn 30000 --steps 110000" >> "$jobs"
  done
  echo "$BIN roles $R/roles/$e-$rule/mix-$s --phys $R/phys/$e-$rule.json --resident plant,grazer,biter --seed $s --burn 999999 --steps 110000" >> "$jobs"
done; done; done
for e in drift static; do for a in base cost costhi nobite kill full; do for s in 1 2; do
  echo "$BIN evolve $R/evo/$e-$a-$s --phys $R/phys/evo-$e-$a.json --seed $s --steps 300000 --every 5000 --snapshots 3" >> "$jobs"
done; done; done
wc -l "$jobs"
xargs -P 14 -I{} bash -c '{}' < "$jobs"
echo finished
