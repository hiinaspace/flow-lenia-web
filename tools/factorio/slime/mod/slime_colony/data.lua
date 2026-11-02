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
