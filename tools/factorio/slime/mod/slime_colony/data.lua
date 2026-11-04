-- Machines that run with no power, so the colony never needs poles.
local function voided(kind, source, name)
  local p = table.deepcopy(data.raw[kind][source])
  p.name = name
  p.energy_source = {type = "void"}
  p.next_upgrade = nil
  p.fast_replaceable_group = nil
  p.placeable_by = {item = source, count = 1}
  return p
end
local assembler = voided("assembling-machine", "assembling-machine-2", "slime-assembler")
local furnace = voided("furnace", "stone-furnace", "slime-furnace")
furnace.graphics_set_flipped = nil
local drill = voided("mining-drill", "electric-mining-drill", "slime-drill")
drill.filter_count = 1
local lab = voided("lab", "lab", "slime-lab")
local inserter = voided("inserter", "inserter", "slime-inserter")
inserter.filter_count = 1
-- One stack only, so a chest can't swallow the colony's whole flow.
local chest = table.deepcopy(data.raw.container["wooden-chest"])
chest.name = "slime-chest"
chest.inventory_size = 1
chest.next_upgrade = nil
chest.fast_replaceable_group = nil
chest.placeable_by = {item = "wooden-chest", count = 1}
data:extend{assembler, furnace, drill, lab, inserter, chest}
-- The steam colony's drill: a vanilla electric drill that can be told which ore to mine.
local drill_e = table.deepcopy(data.raw["mining-drill"]["electric-mining-drill"])
drill_e.name = "slime-drill-e"
drill_e.filter_count = 1
drill_e.next_upgrade = nil
drill_e.fast_replaceable_group = nil
drill_e.placeable_by = {item = "electric-mining-drill", count = 1}
data:extend{drill_e}
-- The swarm's nest: a spawner that never spawns on its own. The swarm script makes its biters.
local nest = table.deepcopy(data.raw["unit-spawner"]["biter-spawner"])
nest.name = "slime-nest"
nest.max_count_of_owned_units = 0
nest.max_friends_around_to_spawn = 0
nest.autoplace = nil
data:extend{nest}
-- The swarm pays for an assembler with the cheaper machine, since it can't make steel.
data.raw["assembling-machine"]["slime-assembler"].placeable_by = {item = "assembling-machine-1", count = 1}
