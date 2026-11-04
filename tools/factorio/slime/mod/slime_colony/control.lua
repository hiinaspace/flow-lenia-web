-- Executes the brain's ops at fixed ticks, so a logged run replays exactly in the client.
local replay_ok, replay = pcall(require, "replay")
local swarm = require("swarm")
local RED = "automation-science-pack"

local function surf() return storage.surf or game.surfaces[1] end
local function pack() return storage.pack or RED end
-- On a platform, packs count once they reach the hub, and the mod empties it.
local function delivered(st) return storage.platform and (storage.delivered or 0) or st.get_output_count(pack()) end
local status_name = {}
for k, v in pairs(defines.entity_status) do status_name[v] = k end

local function clear(area)
  local s = surf()
  for _, e in pairs(s.find_entities_filtered{area = area, type = {"tree", "simple-entity"}}) do e.destroy() end
end

local function place(id, spec, half)
  local p = spec.position
  clear{{p[1] - half[1], p[2] - half[2]}, {p[1] + half[1], p[2] + half[2]}}
  spec.force = "player"
  if swarm.on() then
    -- the swarm builds it later; the ghost holds its settings meanwhile
    spec.inner_name, spec.name = spec.name, "entity-ghost"
  end
  local e = surf().create_entity(spec)
  if e then
    storage.ents[id] = e
    if swarm.on() then swarm.ghost(id, e) end
  end
  return e ~= nil
end

-- Contents of a belt-like entity go on the ground. Factorio deletes them otherwise.
local function spill_contents(e)
  local s = surf()
  if e.type == "inserter" then
    local h = e.held_stack
    if h.valid_for_read then s.spill_item_stack{position = e.position, stack = {name = h.name, count = h.count}, allow_belts = false} end
    return
  end
  for i = 1, e.get_max_transport_line_index() do
    for _, c in pairs(e.get_transport_line(i).get_contents()) do
      s.spill_item_stack{position = e.position, stack = {name = c.name, count = c.count}, allow_belts = false}
    end
  end
end

local function kind(e) return e.name == "entity-ghost" and e.ghost_type or e.type end

local apply = {}
function apply.swarm(op) return swarm.start(op, surf()) end
function apply.setup(op)
  local s, f = surf(), game.forces.player
  s.always_day = true
  pcall(function() s.show_clouds = false end)
  s.request_to_generate_chunks({0, 0}, op[2] / 32 + 2)
  s.force_generate_chunk_requests()
  f.chart(s, {{-op[2], -op[2]}, {op[2], op[2]}})
  for _, t in pairs{"steam-power", "electronics", "automation-science-pack", "logistics"} do
    if f.technologies[t] then f.technologies[t].researched = true end
  end
  for _, t in pairs{"logistics-2"} do if f.technologies[t] then f.technologies[t].researched = true end end
  storage.research_on = true
  return true
end
-- A space platform parked in Nauvis orbit instead of the planet. Asteroid chunks drift past it.
function apply.space(op)
  local f = game.forces.player
  f.research_all_technologies()
  local p = f.create_space_platform{name = "slime", planet = "nauvis", starter_pack = "space-platform-starter-pack"}
  p.apply_starter_pack()
  p.paused = false
  p.schedule = {current = 1, records = {{station = "nauvis", wait_conditions = {}}}}
  storage.platform, storage.surf, storage.pack, storage.delivered = p, p.surface, "space-science-pack", 0
  p.hub.get_inventory(defines.inventory.hub_main).clear()
  return true
end
-- Floor under or away from these tiles. Whatever lies on a tile taken away falls into space.
function apply.tile(op)
  local t = {}
  for i = 3, #op, 2 do t[#t + 1] = {name = op[2], position = {op[i], op[i + 1]}} end
  surf().set_tiles(t)
  return true
end
-- A starting load of fuel, so the first boiler runs until the colony brings coal.
function apply.fuel(op)
  local e = storage.ents[op[2]]
  return e and e.valid and e.insert{name = op[3], count = op[4]} == op[4]
end
-- Building materials leave the hub.
function apply.pay(op)
  return storage.platform.hub.get_inventory(defines.inventory.hub_main).remove{name = op[2], count = op[3]} == op[3]
end
function apply.e(op) return place(op[2], {name = op[3], position = {op[4], op[5]}, direction = op[6]}, {0, 0}) end
function apply.b(op) return place(op[2], {name = op[6] or "transport-belt", position = {op[3], op[4]}, direction = op[5]}, {0.5, 0.5}) end
function apply.u(op) return place(op[2], {name = op[7] or "underground-belt", position = {op[3], op[4]}, direction = op[5], type = op[6]}, {0.5, 0.5}) end
-- Circuit read of everything on this belt's whole line.
function apply.r(op)
  local b = storage.ents[op[2]].get_or_create_control_behavior()
  b.read_contents = true
  b.read_contents_mode = defines.control_behavior.transport_belt.content_read_mode.entire_belt_hold
  return true
end
-- Script wires aren't drawn and need no poles.
function apply.w(op)
  local a = storage.ents[op[2]].get_wire_connector(defines.wire_connector_id.circuit_green, true)
  local c = storage.ents[op[3]].get_wire_connector(defines.wire_connector_id.circuit_green, true)
  return a.connect_to(c, false, defines.wire_origin.script)
end
function apply.g(op)
  local e = storage.ents[op[2]]
  if not (e and e.valid) then return false end
  local b = e.get_or_create_control_behavior()
  -- by default a drill writes its ore patch onto the wire, which would close its own gate
  if kind(e) == "mining-drill" then b.circuit_read_resources = false end
  b.circuit_enable_disable = true
  b.circuit_condition = {first_signal = {type = "item", name = op[3]}, comparator = op[5] or "<", constant = op[4]}
  return true
end
function apply.r0(op)
  storage.ents[op[2]].get_or_create_control_behavior().read_contents = false
  return true
end
function apply.uw(op)
  local e = storage.ents[op[2]]
  if not (e and e.valid) then return false end
  e.get_wire_connector(defines.wire_connector_id.circuit_green, true).disconnect_all(defines.wire_origin.script)
  return true
end
function apply.chest(op) return place(op[2], {name = "slime-chest", position = {op[3], op[4]}}, {0.5, 0.5}) end
-- Same place and direction, one belt tier up. Fast replace keeps the items.
function apply.tier(op)
  local e = storage.ents[op[2]]
  if not (e and e.valid) then return false end
  local spec = {name = op[3], position = e.position, direction = e.direction, force = "player", fast_replace = true, spill = false}
  if e.type == "underground-belt" then spec.type = e.belt_to_ground_type end
  local n = surf().create_entity(spec)
  if n then storage.ents[op[2]] = n end
  return n ~= nil
end
function apply.rot(op)
  local e = storage.ents[op[2]]
  return e and e.valid and e.rotate() or false
end
function apply.i(op)
  local ok = place(op[2], {name = op[7] or "slime-inserter", position = {op[3], op[4]}, direction = op[5]}, {0.5, 0.5})
  if ok and op[6] then
    local e = storage.ents[op[2]]
    e.use_filters = true
    local fs = type(op[6]) == "table" and op[6] or {op[6]}
    for i, f in ipairs(fs) do e.set_filter(i, f) end
  end
  return ok
end
function apply.m(op)
  local half = op[3] == "slime-furnace" and {1, 1} or {1.5, 1.5}
  local ok = place(op[2], {name = op[3], position = {op[4], op[5]}, direction = op[6]}, half)
  if ok then
    local e = storage.ents[op[2]]
    if kind(e) == "mining-drill" or kind(e) == "asteroid-collector" then
      e.set_filter(1, op[7])
    elseif kind(e) == "furnace" then
      -- a furnace has no recipe to set; the swarm hand-feeds it the ore for this plate
      storage.smelts = storage.smelts or {}
      storage.smelts[op[2]] = op[7]
    elseif op[7] then
      e.set_recipe(op[7])
    end
    storage.machines[op[2]] = e
  end
  return ok
end
-- Splitter over an existing belt: op[3] is the belt id it replaces.
function apply.sp(op)
  local old = storage.ents[op[3]]
  local items = {}
  if old and old.valid then
    if swarm.is_ghost(old) then
      swarm.cancel(op[3])
    else
      for i = 1, 2 do for _, c in pairs(old.get_transport_line(i).get_contents()) do items[#items + 1] = c end end
    end
    old.destroy()
  end
  local ok = place(op[2], {name = "splitter", position = {op[4], op[5]}, direction = op[6]}, {1, 1})
  if ok then
    local e = storage.ents[op[2]]
    for _, c in pairs(items) do
      for _ = 1, c.count do
        if not e.get_transport_line(1).insert_at_back({name = c.name, count = 1}) then break end
      end
    end
  end
  return ok
end
function apply.x(op)
  local e = storage.ents[op[2]]
  if not (e and e.valid) then return false end
  if swarm.is_ghost(e) then
    swarm.cancel(op[2])
    storage.machines[op[2]] = nil
    storage.ents[op[2]] = nil
    return e.destroy()
  end
  if swarm.on() then
    -- what the swarm paid for lies where it stood, for a biter to carry home
    for _, it in pairs(e.prototype.items_to_place_this or {}) do
      surf().spill_item_stack{position = e.position, stack = {name = it.name, count = it.count}, allow_belts = false}
    end
  end
  if e.type == "transport-belt" or e.type == "underground-belt" or e.type == "splitter" or e.type == "inserter" then
    spill_contents(e)
  else
    for _, kind in pairs{defines.inventory.crafter_input, defines.inventory.crafter_output, defines.inventory.lab_input, defines.inventory.chest} do
      local inv = e.get_inventory(kind)
      if inv then
        for _, c in pairs(inv.get_contents()) do
          surf().spill_item_stack{position = e.position, stack = {name = c.name, count = c.count}, allow_belts = false}
        end
      end
    end
  end
  storage.machines[op[2]] = nil
  storage.ents[op[2]] = nil
  return e.destroy()
end
-- Throw one unwanted item off a belt end, keeping any item in op[3].
function apply.spit(op)
  local e = storage.ents[op[2]]
  if not (e and e.valid) then return false end
  for i = 1, 2 do
    local line = e.get_transport_line(i)
    for _, c in pairs(line.get_contents()) do
      if c.name ~= op[3] then
        line.remove_item{name = c.name, count = 1}
        -- far enough that a stub rebuilt here doesn't pick it straight back up
        local a = (game.tick * 2.399) % 6.283
        surf().spill_item_stack{position = {e.position.x + 5 * math.cos(a), e.position.y + 5 * math.sin(a)}, stack = {name = c.name, count = 1}, allow_belts = false}
        storage.spat = (storage.spat or 0) + 1
        return true
      end
    end
  end
  return false
end
-- Turn a belt or inserter in place. Belts keep their items.
function apply.d(op)
  local e = storage.ents[op[2]]
  if not (e and e.valid) then return false end
  e.direction = op[3]
  return true
end
-- One splitter across two neighbouring belts.
function apply.sp2(op)
  for _, id in pairs{op[3], op[4]} do
    local e = storage.ents[id]
    if swarm.is_ghost(e) then swarm.cancel(id); e.destroy()
    elseif e and e.valid then spill_contents(e); e.destroy() end
  end
  return place(op[2], {name = "splitter", position = {op[5], op[6]}, direction = op[7]}, {1, 1})
end
function apply.frames(op) storage.frames = op[2]; return true end

-- Ops that need the real entity wait for the swarm to build it.
local WAITS = {tier = true, fuel = true, spit = true}

-- A turn of a built belt towards belts still to be built would open the loop. So with a swarm, the
-- turns in a batch that leaves ghosts wait until that batch's ghosts are built.
local TURNS = {d = true, rot = true}

local function run_ops(ops, out, direct)
  local group = swarm.on() and not direct and swarm.group_begin() or nil
  for i, op in ipairs(ops) do
    local ok, res
    if group and (TURNS[op[1]] or op[1] == "x") then swarm.supersede(op[2]) end
    local e = storage.ents[op[2]]
    if group and TURNS[op[1]] and e and e.valid and not swarm.is_ghost(e) then
      swarm.hold(group, op)
      ok, res = true, true
    elseif WAITS[op[1]] and swarm.on() and swarm.is_ghost(storage.ents[op[2]]) then
      if op[1] ~= "spit" then swarm.defer(op[2], op) end
      ok, res = true, op[1] ~= "spit"
    else
      ok, res = pcall(apply[op[1]], op)
    end
    if not ok then log("op failed: " .. tostring(res)) end
    if out then out[i] = (ok and res) and 1 or 0 end
  end
  if group then swarm.group_end(group) end
end

swarm.run = function(ops) run_ops(ops, nil, true) end

local function shoot()
  local fr = storage.frames
  if not (fr and game.tick % fr.every == 0) then return end
  local p = game.connected_players[1]
  if not p then return end
  local i = math.floor(game.tick / fr.every) - fr.start
  if i < 0 then return end
  local c = fr.cam[i + 1]
  if not c then
    if not storage.done then storage.done = true; helpers.write_file("done.txt", "1") end
    return
  end
  game.take_screenshot{by_player = p, surface = surf(), position = {c[1], c[2]}, resolution = {1920, 1080}, zoom = c[3],
    path = string.format("frames/%06d.jpg", i), show_entity_info = false, show_gui = false, quality = 88}
end

-- Any red-only technology. Once none are left, forget the first so the labs keep working.
local function next_research()
  local f = game.forces.player
  if not storage.research_on or f.current_research then return end
  local first
  for _, t in pairs(f.technologies) do
    local red = #t.research_unit_ingredients > 0
    for _, u in pairs(t.research_unit_ingredients) do if u.name ~= RED then red = false end end
    if red and t.enabled then
      first = first or t
      local req = true
      for _, q in pairs(t.prerequisites) do if not q.researched then req = false end end
      if req and not t.researched then f.add_research(t.name); return end
    end
  end
  if first then first.researched = false; f.add_research(first.name) end
end

script.on_init(function()
  storage.ents, storage.machines, storage.queue, storage.results = {}, {}, {}, {}
  if remote.interfaces["freeplay"] then
    remote.call("freeplay", "set_disable_crashsite", true)
    remote.call("freeplay", "set_skip_intro", true)
  end
end)

script.on_event(defines.events.on_tick, function()
  if storage.need_spectator then
    local p = game.players[1]
    if p then p.set_controller{type = defines.controllers.spectator}; storage.need_spectator = false end
  end
  if replay_ok and replay.ops then
    local r = replay.ops[game.tick]
    if r then run_ops(helpers.json_to_table(r), nil) end
    -- Pack counts at the ticks the live run logged, to check the replay stayed in step.
    -- what the platform's asteroids and Nauvis's generated area look like, to find where a replay drifts
    -- what the platform's asteroids and Nauvis's generated area look like, to find where a replay drifts
    if storage.platform and game.tick >= 2000 and game.tick <= 3000 and game.tick % 10 == 0 then
      local t = {game.tick}
      for id, e in pairs(storage.machines) do
        if e.valid then
          t[#t + 1] = id .. ":" .. e.name:sub(1, 4) .. ":" .. ((e.type == "assembling-machine" or e.type == "furnace") and (e.products_finished .. "/" .. string.format("%.3f", e.crafting_progress)) or "-") .. ":" .. e.get_item_count()
        end
      end
      helpers.write_file("fine.txt", table.concat(t, " ") .. "\n", true)
    end
    if storage.platform and game.tick % 600 == 0 then
      local ch = storage.platform.find_asteroid_chunks_filtered{}
      local h = 0
      for _, c in pairs(ch) do h = (h + math.floor(c.position.x * 64) * 31 + math.floor(c.position.y * 64)) % 1000000007 end
      local gen = 0
      for _ in game.surfaces.nauvis.get_chunks() do gen = gen + 1 end
      local done, energy, names = 0, 0, {}
      for id, e in pairs(storage.machines) do
        if e.valid then
          if e.type == "assembling-machine" or e.type == "furnace" then done = done + e.products_finished end
          energy = energy + math.floor(e.energy)
        end
      end
      helpers.write_file("trace.txt", table.concat({game.tick, #ch, h, gen, storage.delivered, done, energy}, " ") .. "\n", true)
    end
    if replay.check[game.tick] then
      local st = game.forces.player.get_item_production_statistics(surf())
      helpers.write_file("check.txt", game.tick .. " " .. st.get_input_count(pack()) .. " " .. delivered(st) .. "\n", true)
    end
    if not storage.frames then
      storage.frames = {every = replay.every, start = replay.start, cam = helpers.json_to_table(replay.cam)}
      storage.need_spectator = true
      game.speed = replay.speed
    end
  elseif #storage.queue > 0 then
    storage.applied = game.tick
    storage.results = {}
    run_ops(storage.queue, storage.results)
    storage.queue = {}
  end
  if swarm.on() then
    -- a swarm bug costs that tick's errands, not the run
    local ok, err = pcall(swarm.tick)
    if not ok then
      storage.swarm.errors = (storage.swarm.errors or 0) + 1
      if storage.swarm.errors < 20 then log("swarm error: " .. tostring(err)) end
    end
  end
  if game.tick % 60 == 0 then next_research() end
  if storage.platform and game.tick % 60 == 0 then
    local inv = storage.platform.hub.get_inventory(defines.inventory.hub_main)
    storage.delivered = storage.delivered + inv.remove{name = storage.pack, count = 100000}
  end
  shoot()
end)

local cmd = {}
local function out(t) rcon.print(helpers.table_to_json(t)) end
function cmd.ops(a) for _, op in ipairs(a.ops) do table.insert(storage.queue, op) end; out{queued = #storage.queue} end
function cmd.pause(a) game.tick_paused = a.v; out{tick = game.tick} end
function cmd.speed(a) game.speed = a.v; out{ok = true} end
function cmd.step(a) game.ticks_to_run = a.n; out{ok = true} end
function cmd.results() out{tick = game.tick, applied = storage.applied, results = storage.results, ran = game.ticks_to_run} end
function cmd.floor()
  local t = {}
  for _, tile in pairs(surf().find_tiles_filtered{name = "space-platform-foundation"}) do
    t[#t + 1] = tile.position.x; t[#t + 1] = tile.position.y
  end
  local h = storage.platform.hub.bounding_box
  out{floor = t, hub = {math.floor(h.left_top.x + 0.5), math.floor(h.left_top.y + 0.5), math.floor(h.right_bottom.x + 0.5), math.floor(h.right_bottom.y + 0.5)}}
end
-- Where an offshore pump could go near a point: {x, y, k} with k quarter turns from north. Reads only.
function cmd.shore(a)
  local s, out, seen = surf(), {}, {}
  local tiles = s.find_tiles_filtered{position = {a.x, a.y}, radius = a.r, name = {"water", "deepwater"}}
  table.sort(tiles, function(p, q)
    return (p.position.x - a.x) ^ 2 + (p.position.y - a.y) ^ 2 < (q.position.x - a.x) ^ 2 + (q.position.y - a.y) ^ 2
  end)
  for _, t in ipairs(tiles) do
    for _, off in ipairs{{0, 0}, {1, 0}, {-1, 0}, {0, 1}, {0, -1}} do
      local p = {t.position.x + 0.5 + off[1], t.position.y + 0.5 + off[2]}
      for k = 0, 3 do
        local key = p[1] .. "," .. p[2] .. "," .. k
        -- the script check passes pumps on dry land; the player's check only allows real shore
        if not seen[key] and s.can_place_entity{name = "offshore-pump", position = p, direction = k * 4, force = "player",
            build_check_type = defines.build_check_type.manual} then
          seen[key] = true
          out[#out + 1] = {p[1], p[2], k}
        end
      end
    end
    if #out >= (a.n or 40) then break end
  end
  rcon.print(helpers.table_to_json({spots = out}))
end
function cmd.map(a)
  local s, r = surf(), a.r
  local water, ore = {}, {}
  for _, t in pairs(s.find_tiles_filtered{area = {{-r, -r}, {r, r}}, collision_mask = "water_tile"}) do
    water[#water + 1] = t.position.x; water[#water + 1] = t.position.y
  end
  for _, e in pairs(s.find_entities_filtered{area = {{-r, -r}, {r, r}}, type = "resource"}) do
    ore[#ore + 1] = {e.name, math.floor(e.position.x), math.floor(e.position.y)}
  end
  out{water = water, ore = ore}
end
function cmd.read(a)
  local f, s = game.forces.player, surf()
  local ms = {}
  for id, e in pairs(storage.machines) do
    if e.valid then
      local fuel = e.name ~= "entity-ghost" and e.get_fuel_inventory()
      ms[#ms + 1] = {id, e.name == "entity-ghost" and "ghost" or status_name[e.status] or "?", (e.type == "assembling-machine" or e.type == "furnace") and e.products_finished or 0,
        fuel and fuel.get_item_count() or -1}
    end
  end
  local peek = {}
  for _, id in ipairs(a.peek or {}) do
    local e = storage.ents[id]
    local c = {}
    if e and e.valid and e.name ~= "entity-ghost" and e.get_max_transport_line_index then
      for i = 1, 2 do for _, it in pairs(e.get_transport_line(i).get_contents()) do c[it.name] = (c[it.name] or 0) + it.count end end
    end
    peek[#peek + 1] = {id, c}
  end
  local loops = {}
  for _, id in ipairs(a.readers or {}) do
    local e = storage.ents[id]
    local c = {}
    if e and e.valid and e.name ~= "entity-ghost" then
      for _, sig in pairs(e.get_signals(defines.wire_connector_id.circuit_green) or {}) do c[sig.signal.name] = sig.count end
    end
    loops[tostring(id)] = c
  end
  local gates = {}
  for _, id in ipairs(a.gates or {}) do
    local e = storage.ents[id]
    if e and e.valid then gates[#gates + 1] = {id, e.name == "entity-ghost" and "ghost" or status_name[e.status] or "?"} end
  end
  local st = f.get_item_production_statistics(s)
  local researched = 0
  for _, t in pairs(f.technologies) do if t.researched then researched = researched + 1 end end
  out{tick = game.tick, machines = ms, peek = peek, loops = loops, gates = gates, made = st.get_input_count(pack()), used = delivered(st),
    research = f.current_research and f.current_research.name, progress = f.research_progress, researched = researched,
    automation = f.technologies["automation"].researched, hub = storage.platform and storage.platform.hub.get_inventory(defines.inventory.hub_main).get_item_count() or 0,
    hub_plates = storage.platform and storage.platform.hub.get_inventory(defines.inventory.hub_main).get_item_count("iron-plate") or 0, ground = s.count_entities_filtered{name = "item-on-ground"}, spat = storage.spat or 0,
    swarm = swarm.on() and swarm.read() or nil}
end
-- Does the game agree with the brain about every belt's existence and direction?
function cmd.verify(a)
  local bad, examples = 0, {}
  local held = swarm.on() and swarm.held() or {}
  local waiting = 0
  for _, b in ipairs(a.belts) do
    local e = storage.ents[b[1]]
    if held[b[1]] then
      waiting = waiting + 1
    elseif not (e and e.valid) or e.direction ~= b[2] then
      bad = bad + 1
      if #examples < 5 then examples[#examples + 1] = {b[1], e and e.valid and e.direction or -1, b[2]} end
    end
  end
  -- an underground with no partner is a break in the loop that directions alone don't show
  local unpaired = 0
  for _, e in pairs(storage.ents) do
    -- a partner still to be built doesn't count
    if e.valid and e.type == "underground-belt" and not e.underground_belt_neighbour then
      local p, ghost = e.position, false
      for _, g in pairs(surf().find_entities_filtered{ghost_type = "underground-belt", position = p, radius = 12}) do ghost = true end
      if not ghost then unpaired = unpaired + 1 end
    end
  end
  out{bad = bad + unpaired, unpaired = unpaired, examples = examples, checked = #a.belts, waiting = waiting}
end
-- Debugging: run Lua inside the mod, where storage is the colony's own.
function cmd.lua(a) assert(load(a.src))() end
commands.add_command("colony", "", function(c)
  local a = helpers.json_to_table(c.parameter or "{}") or {}
  local ok, err = pcall(cmd[a.c], a)
  if not ok then rcon.print("ERR " .. tostring(err)) end
end)
