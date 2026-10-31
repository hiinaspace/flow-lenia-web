-- Unit rigs built inside the real game; one JSON line per second to rigs.jsonl.
local D = defines.direction
local function log_line(t) helpers.write_file("rigs.jsonl", helpers.table_to_json(t) .. "\n", true) end
local function note(s) log_line{note = s} end

local function put(s, name, x, y, extra)
  local a = {name = name, position = {x, y}, force = "player"}
  for k, v in pairs(extra or {}) do a[k] = v end
  local e = s.create_entity(a)
  if not e then error("could not place " .. name .. " at " .. x .. "," .. y) end
  return e
end

local function ins(s, x, y, from, to)
  -- Targets resolve a tick late, so choose the direction by geometry.
  local dist = function(p, e) return (p.x - e.position.x) ^ 2 + (p.y - e.position.y) ^ 2 end
  local best, bestd
  for _, d in ipairs{D.north, D.east, D.south, D.west} do
    local e = put(s, "inserter", x, y, {direction = d})
    local v = dist(e.pickup_position, from) + dist(e.drop_position, to)
    if not bestd or v < bestd then best, bestd = d, v end
    e.destroy()
  end
  return put(s, "inserter", x, y, {direction = best})
end

local function power(s, x, y)
  local e = put(s, "electric-energy-interface", x, y)
  e.electric_buffer_size = 1e9
  e.power_production = 1e9
  e.energy = 1e9
  put(s, "substation", x + 3, y)
end

local function chest(s, x, y, stock)
  local e = put(s, "steel-chest", x, y)
  for k, v in pairs(stock or {}) do e.insert{name = k, count = v} end
  return e
end

local function belt(s, x0, y, n, dir)
  local out = {}
  for i = 0, n - 1 do out[#out + 1] = put(s, "transport-belt", x0 + i, y, {direction = dir or D.east}) end
  return out
end

local function chain(s, ox, oy, name, opts)
  local r = {name = name, refill = {}}
  local c1 = chest(s, ox + 0.5, oy + 0.5, {["iron-ore"] = 500, coal = 200})
  local f1 = put(s, "stone-furnace", ox + 3, oy + 1)
  local a1 = put(s, "assembling-machine-1", ox + 6.5, oy + 0.5, {recipe = "iron-gear-wheel"})
  local a2 = put(s, "assembling-machine-1", ox + 10.5, oy + 0.5, {recipe = "automation-science-pack"})
  local out = chest(s, ox + 13.5, oy + 0.5)
  local c2 = chest(s, ox + 10.5, oy - 5.5, {["copper-ore"] = 500, coal = 200})
  local f2 = put(s, "stone-furnace", ox + 11, oy - 3)
  ins(s, ox + 1.5, oy + 0.5, c1, f1)
  ins(s, ox + 4.5, oy + 0.5, f1, a1)
  ins(s, ox + 8.5, oy + 0.5, a1, a2)
  r.sink_ins = ins(s, ox + 12.5, oy + 0.5, a2, out)
  r.copper_ins = ins(s, ox + 10.5, oy - 4.5, c2, f2)
  ins(s, ox + 10.5, oy - 1.5, f2, a2)
  power(s, ox + 3, oy - 4)
  r.out, r.a2, r.a1, r.f1, r.f2, r.c1, r.c2 = out, a2, a1, f1, f2, c1, c2
  r.refill = {{c1, "iron-ore", 500}, {c1, "coal", 100}, {c2, "copper-ore", 500}, {c2, "coal", 100}}
  return r
end

local function setup()
  game.forces.player.enable_all_recipes()
  local s = game.create_surface("rigs", {default_enable_all_autoplace_controls = false, peaceful_mode = true})
  s.always_day = true
  s.request_to_generate_chunks({0, 0}, 8)
  s.force_generate_chunk_requests()
  s.build_checkerboard{{-250, -250}, {250, 250}}
  local R = {}
  storage.R = R

  R.base = chain(s, -100, -100, "chain")
  R.half = chain(s, -60, -100, "half")
  R.half.f1.local_effect = {speed = -0.5}
  note("local_effect set; furnace crafting_speed now " .. R.half.f1.crafting_speed)
  R.shut = chain(s, -20, -100, "shut")
  R.cut = chain(s, 20, -100, "cut")
  R.long = chain(s, 60, -100, "long")
  note("status names: " .. helpers.table_to_json(defines.entity_status))

  -- U2b: one inserter into a 20-tile dead end.
  local c = chest(s, -100.5, -60.5, {["iron-plate"] = 2000})
  local b = belt(s, -98.5, -60.5, 20)
  R.stall = {c = c, ins = ins(s, -99.5, -60.5, c, b[1]), b = b}
  power(s, -96, -56)

  -- U1: a belt fed as fast as it will take on one lane, to a dead end.
  local b1 = belt(s, -60.5, -60.5, 20)
  R.fill = {b = b1}

  -- U2: saturated 30-tile lane emptied through a loader for 2 s.
  local b2 = belt(s, -30.5, -60.5, 30)
  local ld = put(s, "loader", 0, -60.5, {direction = D.east, type = "input"})
  local sinkc = chest(s, 1.5, -60.5)
  ld.disabled_by_script = true
  R.release = {b = b2, ld = ld, c = sinkc}
  power(s, -5, -56)

  -- U3: one and two drills on a belt, stone furnaces, chests.
  for x = 0, 8 do for y = 0, 8 do
    s.create_entity{name = "iron-ore", position = {-100.5 + x, -40.5 + y}, amount = 100000}
    s.create_entity{name = "iron-ore", position = {-60.5 + x, -40.5 + y}, amount = 100000}
  end end
  local function ratio(ox, drills, furnaces)
    local bb = belt(s, ox, -32.5, 22)
    local r = {f = {}, out = {}, b = bb, drills = {}}
    for i = 1, drills do
      r.drills[i] = put(s, "electric-mining-drill", ox + 1 + (i - 1) * 3, -34.5, {direction = D.south})
    end
    for i = 1, furnaces do
      local x = ox + 11 + (i - 1) * 4
      local f = put(s, "stone-furnace", x + 0.5, -30)
      f.insert{name = "coal", count = 50}
      local o = chest(s, x, -27.5)
      ins(s, x, -31.5, bb[12 + (i - 1) * 4], f)
      ins(s, x, -28.5, f, o)
      r.f[i], r.out[i] = f, o
    end
    power(s, ox + 7, -25)
    return r
  end
  R.r12 = ratio(-100.5, 1, 2)
  R.r21 = ratio(-60.5, 2, 1)

  -- Pollution: a point source on plain grass, on its own surface.
  local p = game.create_surface("poll", {default_enable_all_autoplace_controls = false, peaceful_mode = true})
  p.override_pollution_type = {pollutant = "pollution"}
  p.request_to_generate_chunks({0, 0}, 12)
  p.force_generate_chunk_requests()
  local tiles = {}
  for x = -384, 383 do for y = -384, 383 do tiles[#tiles + 1] = {name = "grass-1", position = {x, y}} end end
  p.set_tiles(tiles)
  note("poll surface type " .. tostring(p.pollutant_type and p.pollutant_type.name))
  storage.t0 = game.tick
end

local function chain_row(r)
  return {r = r.name, packs = r.out.get_item_count("automation-science-pack"),
    a2 = r.a2.status, a1 = r.a1.status, f1 = r.f1.status, f2 = r.f2.status,
    gears = r.a2.get_item_count("iron-gear-wheel"), cu = r.a2.get_item_count("copper-plate"),
    f1out = r.f1.get_output_inventory().get_item_count(), f2out = r.f2.get_output_inventory().get_item_count(),
    a1out = r.a1.get_output_inventory().get_item_count(), a2out = r.a2.get_output_inventory().get_item_count(),
    f1in = r.f1.get_inventory(defines.inventory.crafter_input).get_item_count(), a1in = r.a1.get_inventory(defines.inventory.crafter_input).get_item_count(),
    a2in = r.a2.get_inventory(defines.inventory.crafter_input).get_item_count(),
    fired = r.a2.products_finished, fired1 = r.a1.products_finished, fired_f1 = r.f1.products_finished}
end

script.on_nth_tick(1, function(ev)
  if not storage.R then setup() return end
  local R, t = storage.R, ev.tick - storage.t0
  local rel = R.release

  for _, b in pairs{R.fill.b[1], rel.b[1]} do
    if t < 3600 or b == R.fill.b[1] then
      local line = b.get_transport_line(1)
      if line.can_insert_at_back() then line.insert_at_back({name = "iron-plate", count = 1}) end
    end
  end
  if t == 3600 then
    rel.before = rel.c.get_item_count("iron-plate")
    rel.ld.disabled_by_script = false
  end
  if t == 3720 then
    rel.ld.disabled_by_script = true
    log_line{u2_released = rel.c.get_item_count("iron-plate") - rel.before, t = t}
  end
  if t == 10800 then R.shut.sink_ins.disabled_by_script = true; R.cut.copper_ins.disabled_by_script = true end
  if t == 3600 then R.long.sink_ins.disabled_by_script = true end
  if t == 21600 then R.shut.sink_ins.disabled_by_script = false; R.cut.copper_ins.disabled_by_script = false end

  -- Point source: 100 PU/min at the origin, added once a second.
  local p = game.surfaces.poll
  if t % 60 == 0 then p.pollute({16, 16}, 100 / 60) end

  if t % 60 == 0 then
    local row = {t = t / 60, chains = {chain_row(R.base), chain_row(R.half), chain_row(R.shut), chain_row(R.cut), chain_row(R.long)}}
    local count = function(bs) local n = 0; for _, b in pairs(bs) do n = n + b.get_transport_line(1).get_item_count() + b.get_transport_line(2).get_item_count() end return n end
    row.fill_items = count(R.fill.b)
    row.fill_last = R.fill.b[20].get_transport_line(1).get_item_count()
    row.stall_items = count(R.stall.b)
    row.stall_ins = R.stall.ins.status
    row.r12 = {R.r12.out[1].get_item_count("iron-plate"), R.r12.out[2].get_item_count("iron-plate"), count(R.r12.b)}
    row.r21 = {R.r21.out[1].get_item_count("iron-plate"), count(R.r21.b)}
    row.half_speed = R.half.f1.crafting_speed
    log_line(row)
    for _, r in pairs{R.base, R.half, R.shut, R.cut, R.long} do
      for _, f in pairs(r.refill) do
        local have = f[1].get_item_count(f[2])
        if have < f[3] then f[1].insert{name = f[2], count = f[3] - have} end
      end
    end
    R.stall.c.insert{name = "iron-plate", count = 100}
  end
  if t % 18000 == 0 then
    local rows = {}
    for cy = -6, 6 do local line = {}
      for cx = -6, 6 do line[#line + 1] = p.get_pollution({cx * 32 + 16, cy * 32 + 16}) end
      rows[#rows + 1] = line
    end
    log_line{poll_t = t / 60, total = p.get_total_pollution(), grid = rows}
  end
end)
