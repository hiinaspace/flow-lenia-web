-- Log what's in a loaded save: entities by type, footprint, and a production trace.
local TAG = settings and "" or ""
local function dump(name)
  local s = game.surfaces[1]
  local out = {tick = game.tick, surface = s.name, types = {}, names = {}, chunks = 0, pollution = s.get_total_pollution(), positions = {}}
  for _ in s.get_chunks() do out.chunks = out.chunks + 1 end
  local ents = s.find_entities_filtered{force = "player"}
  local minx, miny, maxx, maxy = 1e9, 1e9, -1e9, -1e9
  for _, e in pairs(ents) do
    out.types[e.type] = (out.types[e.type] or 0) + 1
    out.names[e.name] = (out.names[e.name] or 0) + 1
    local p = e.position
    if p.x < minx then minx = p.x end
    if p.y < miny then miny = p.y end
    if p.x > maxx then maxx = p.x end
    if p.y > maxy then maxy = p.y end
    if e.type ~= "transport-belt" then
      out.positions[#out.positions + 1] = {e.name, p.x, p.y, e.status, e.type == "assembling-machine" and e.get_recipe() and e.get_recipe().name or nil}
    end
  end
  out.bounds = {minx, miny, maxx, maxy}
  out.count = #ents
  local items = 0
  for _, b in pairs(s.find_entities_filtered{type = "transport-belt", force = "player"}) do
    for line = 1, 2 do items = items + #b.get_transport_line(line) end
  end
  out.belt_items = items
  out.enemies = #s.find_entities_filtered{force = "enemy"}
  out.statuses = {}
  local rev = {}
  for k, v in pairs(defines.entity_status) do rev[v] = k end
  for _, e in pairs(ents) do
    if e.status and (e.type == "assembling-machine" or e.type == "furnace" or e.type == "mining-drill" or e.type == "inserter") then
      local k = e.type .. ":" .. (rev[e.status] or "?")
      out.statuses[k] = (out.statuses[k] or 0) + 1
    end
  end
  local stats = game.forces.player.get_item_production_statistics(s)
  out.produced = stats.input_counts
  out.consumed = stats.output_counts
  helpers.write_file("dump-" .. name .. ".json", helpers.table_to_json(out), false)
end
script.on_nth_tick(1, function(ev)
  storage.start = storage.start or ev.tick
  local dt = ev.tick - storage.start
  if dt == 0 then dump("start") end
  if dt == 600 then dump("10s") end
  if dt == 3600 then dump("60s") end
end)
