-- The swarm: biters on the player's force who build the colony by hand. With a swarm, every placement
-- op leaves a ghost; a biter carries the item out from the nest and revives it. The nest hand-crafts
-- from what the biters bring home: plates taken out of furnaces, ore and stone dug by hand, spills
-- picked up off the ground. Everything here runs from on_tick, so a logged run replays the same.
local M = {}

local CARRY = 20          -- items a biter carries in one trip
local MINE = 120          -- ticks to dig one ore by hand: mining time 1 at the player's speed 0.5
local CHOP = 66           -- one tree, giving 4 wood
local REACH = 1.6
local LOOK = 80           -- ghosts the nest crafts towards, oldest first
local RAW = {["iron-plate"] = "iron-ore", ["copper-plate"] = "copper-ore", stone = "stone", wood = "tree"}
local SMELT = {["iron-ore"] = "iron-plate", ["copper-ore"] = "copper-plate"}
local MACHINE = {["assembling-machine"] = true, furnace = true, ["mining-drill"] = true, lab = true, boiler = true,
  generator = true, ["offshore-pump"] = true}
-- a biter that builds one of these becomes it
local SPORE = {["assembling-machine"] = true, lab = true}
local STOKERS = 3         -- biters hand-feeding one furnace at once

local function sw() return storage.swarm end
local function dist2(a, b) return (a.x - b.x) ^ 2 + (a.y - b.y) ^ 2 end
local function add(t, k, n) t[k] = (t[k] or 0) + n; if t[k] == 0 then t[k] = nil end end

function M.on() return storage.swarm ~= nil end

-- What a ghost costs: the item that places it.
local function cost(g)
  local it = g.ghost_prototype.items_to_place_this
  return it and it[1] and it[1].name
end
local function cost_of(id)
  local g = storage.swarm.ghosts[id]
  return g and g.e.valid and cost(g.e)
end

function M.start(op, surf)
  local s = surf
  game.map_settings.pollution.enabled = false
  local home = {x = op[2], y = op[3]}
  local nest = s.create_entity{name = "slime-nest", position = home, force = "player"}
  -- biters can't reach the nest's middle, so they come and go by a spot at its south edge
  storage.swarm = {nest = nest, home = home, door = {x = home.x, y = home.y + 3.5}, store = {}, workers = {}, order = {}, ghosts = {}, after = {}, incoming = {},
    cap = op[5], spores = op[6] == 1, regrow = op[7] or 1200, next_regrow = 0, craft = nil, stats = {}, surf = s, seq = 0,
    sites = {}, need = {}, claimed = {}, stoked = {}}
  -- op: swarm, x, y, biters, cap, spores, regrow, starting store
  for k, v in pairs(type(op[8]) == "table" and op[8] or {}) do storage.swarm.store[k] = v end
  for _ = 1, op[4] do M.spawn() end
  M.find_sites()
  return nest ~= nil
end

function M.stat(k, n) add(sw().stats, k, n or 1) end

function M.spawn()
  local w = sw()
  local p = w.surf.find_non_colliding_position("small-biter", w.door, 8, 0.5)
  if not p then return end
  local e = w.surf.create_entity{name = "small-biter", position = p, force = "player"}
  e.ai_settings.allow_destroy_when_commands_fail = false
  e.ai_settings.allow_try_return_to_spawner = false
  w.workers[e.unit_number] = {e = e, job = nil, carry = {}, loot = {}}
  M.stat("spawned")
end

-- Dig sites near the nest, nearest first: ore, stone and trees.
function M.find_sites()
  local w = sw()
  for _, name in pairs{"iron-ore", "copper-ore", "stone"} do
    local es = w.surf.find_entities_filtered{name = name, position = w.home, radius = 160}
    table.sort(es, function(a, b) return dist2(a.position, w.home) < dist2(b.position, w.home) end)
    local keep = {}
    for i = 1, math.min(#es, 60) do keep[i] = es[i] end
    w.sites[name] = keep
  end
  local ts = w.surf.find_entities_filtered{type = "tree", position = w.home, radius = 60}
  table.sort(ts, function(a, b) return dist2(a.position, w.home) < dist2(b.position, w.home) end)
  local keep = {}
  for i = 1, math.min(#ts, 60) do keep[i] = ts[i] end
  w.sites.tree = keep
end

local function site(name)
  local list = sw().sites[name]
  while list and #list > 0 do
    local e = list[1]
    if e.valid then return e end
    table.remove(list, 1)
  end
end

-- ---- ghosts
function M.ghost(id, e)
  local w = sw()
  w.seq = w.seq + 1
  w.ghosts[id] = {e = e, seq = w.seq, fails = 0, group = w.cur and w.cur.id}
  w.order[#w.order + 1] = id
  if w.cur then w.cur.ghosts[id] = true; w.cur.n = w.cur.n + 1 end
end

-- A batch of ops is a group: its held turns run once all its ghosts are built.
function M.group_begin()
  local w = sw()
  w.gseq = (w.gseq or 0) + 1
  w.groups = w.groups or {}
  w.cur = {id = w.gseq, ghosts = {}, n = 0, built = 0, held = {}}
  return w.cur
end

function M.hold(group, op) table.insert(group.held, op) end

function M.group_end(group)
  local w = sw()
  w.cur = nil
  if group.n == 0 then
    if #group.held > 0 then M.run(group.held) end
  elseif #group.held > 0 then
    w.groups[group.id] = group
  end
end

-- A ghost of the group is built or cancelled. Once none is left, the turns run.
local function settle(g, id, built)
  local w = sw()
  local grp = g.group and w.groups and w.groups[g.group]
  if not (grp and grp.ghosts[id]) then return end
  grp.ghosts[id] = nil
  grp.n = grp.n - 1
  if built then grp.built = grp.built + 1 end
  if grp.n == 0 then
    w.groups[g.group] = nil
    -- turns that later ops replaced are gone already, so what is left still stands
    if #grp.held > 0 then M.run(grp.held); M.stat("turns_released", #grp.held) end
  end
end

-- A newer turn or removal of a belt replaces any turn of it still waiting.
function M.supersede(id)
  local w = sw()
  local function drop(grp)
    for i = #grp.held, 1, -1 do
      if grp.held[i][2] == id then table.remove(grp.held, i); M.stat("turns_superseded") end
    end
  end
  for _, grp in pairs(w.groups or {}) do drop(grp) end
  if w.cur then drop(w.cur) end
end

function M.is_ghost(e) return e and e.valid and e.name == "entity-ghost" end

-- An op on something not built yet runs once it is.
function M.defer(id, op)
  local w = sw()
  w.after[id] = w.after[id] or {}
  table.insert(w.after[id], op)
end

function M.cancel(id)
  local w = sw()
  local g = w.ghosts[id]
  if g then settle(g, id, false) end
  w.ghosts[id] = nil
  w.after[id] = nil
end

local function pending()
  -- the live ghosts in the order the brain asked for them
  local w, out, keep = sw(), {}, {}
  for _, id in ipairs(w.order) do
    local g = w.ghosts[id]
    if g and g.e.valid then out[#out + 1] = id; keep[#keep + 1] = id
    elseif g then w.ghosts[id] = nil end
  end
  w.order = keep
  return out
end
M.pending = pending

-- ---- the nest's hand crafting
local function recipe(item)
  local r = prototypes.recipe[item]
  if not r or RAW[item] or SMELT[item] then return nil end
  return r
end

-- out is a list of {item, n}, in the order the oldest ghosts first need them
local function want_add(out, item, n)
  for _, e in ipairs(out) do if e[1] == item then e[2] = e[2] + n; return end end
  out[#out + 1] = {item, n}
end

local function expand(item, n, avail, out, depth)
  local have = math.min(avail[item] or 0, n)
  avail[item] = (avail[item] or 0) - have
  n = n - have
  if n <= 0 then return end
  local r = depth < 6 and recipe(item)
  if not r then want_add(out, item, n); return end
  local times = math.ceil(n / r.products[1].amount)
  for _, ing in pairs(r.ingredients) do expand(ing.name, ing.amount * times, avail, out, depth + 1) end
end

-- Built machines short of an ingredient: {machine, item, amount}. A furnace asks for its plate,
-- which the biters answer by feeding it ore.
local ST = defines.entity_status

-- A machine an inserter already feeds is the belts' to supply, not the biters'. Rechecked now and then.
local function hooked(m)
  local w = sw()
  w.hooked = w.hooked or {}
  local c = w.hooked[m.unit_number]
  if c and game.tick - c[2] < 600 then return c[1] end
  local b = m.bounding_box
  local yes = false
  for _, i in pairs(m.surface.find_entities_filtered{type = "inserter",
      area = {{b.left_top.x - 1.5, b.left_top.y - 1.5}, {b.right_bottom.x + 1.5, b.right_bottom.y + 1.5}}}) do
    if i.drop_target == m then yes = true; break end
  end
  w.hooked[m.unit_number] = {yes, game.tick}
  return yes
end
M.hooked = hooked

function M.starving()
  local out, smelts = {}, storage.smelts or {}
  for id, m in pairs(storage.machines) do
    -- furnaces are always the biters' to feed: their plates are what the biters build with
    if m.valid and m.name ~= "entity-ghost" and (m.type == "furnace" or not hooked(m)) then
      if m.type == "assembling-machine" and (m.status == ST.no_ingredients or m.status == ST.item_ingredient_shortage) then
        local r = m.get_recipe()
        for _, ing in pairs(r and r.ingredients or {}) do
          if m.get_item_count(ing.name) < ing.amount then out[#out + 1] = {m, ing.name, ing.amount * 5} end
        end
      elseif m.type == "lab" and m.status == ST.missing_science_packs then
        out[#out + 1] = {m, "automation-science-pack", 10}
      elseif m.type == "furnace" and m.status == ST.no_ingredients and smelts[id] then
        out[#out + 1] = {m, smelts[id], 10}
      end
    end
  end
  return out
end

-- Raw materials missing for starving machines, then for the oldest ghosts, after what the store,
-- the incoming trips and the ore already in furnaces will cover.
function M.needs(ids, starve)
  local w = sw()
  local avail = {}
  for k, v in pairs(w.store) do avail[k] = v end
  for k, v in pairs(w.incoming) do avail[k] = (avail[k] or 0) + v end
  for id, m in pairs(storage.machines) do
    if m.valid and m.type == "furnace" then
      for ore, plate in pairs(SMELT) do avail[plate] = (avail[plate] or 0) + m.get_item_count(ore) end
    end
  end
  local want = {}
  for _, s in ipairs(starve) do expand(s[2], s[3], avail, want, 0) end
  for i = 1, math.min(#ids, LOOK) do
    local item = cost_of(ids[i])
    if item then expand(item, 1, avail, want, 0) end
  end
  return want
end

local function try_craft(item, depth)
  local w = sw()
  local r = recipe(item)
  if not r or depth > 6 then return false end
  local missing
  for _, ing in pairs(r.ingredients) do
    if (w.store[ing.name] or 0) < ing.amount then missing = missing or {}; missing[#missing + 1] = ing.name end
  end
  if not missing then
    for _, ing in pairs(r.ingredients) do add(w.store, ing.name, -ing.amount) end
    w.craft = {item = item, n = r.products[1].amount, done = game.tick + math.ceil(r.energy * 60)}
    return true
  end
  for _, m in ipairs(missing) do
    if try_craft(m, depth + 1) then return true end
  end
  return false
end

local function craft(ids)
  local w = sw()
  if w.craft then
    if game.tick < w.craft.done then return end
    add(w.store, w.craft.item, w.craft.n)
    M.stat("crafted_" .. w.craft.item, w.craft.n)
    w.craft = nil
  end
  local seen = {}
  for i = 1, math.min(#ids, LOOK) do
    local item = cost_of(ids[i])
    if item and not seen[item] and (w.store[item] or 0) == 0 then
      seen[item] = true
      if try_craft(item, 0) then return end
    end
  end
end

-- ---- biters
local function go(wk, pos, r)
  wk.target, wk.radius, wk.tries, wk.best, wk.stall = {x = pos.x, y = pos.y}, r or REACH, 0, nil, game.tick
  wk.e.commandable.set_command{type = defines.command.go_to_location, destination = pos, radius = r or REACH,
    distraction = defines.distraction.none}
end

local function badge(wk)
  if wk.badge and wk.badge.valid then wk.badge.destroy() end
  wk.badge = nil
  local name = next(wk.carry) or next(wk.loot)
  if name and prototypes.item[name] then
    wk.badge = rendering.draw_sprite{sprite = "item/" .. name, target = {entity = wk.e, offset = {0, -1.2}}, surface = wk.e.surface,
      x_scale = 0.6, y_scale = 0.6}
  end
end

local function home(wk)
  wk.job = {kind = "home"}
  go(wk, sw().door, 2.5)
end

local function deposit(wk)
  local w = sw()
  for k, v in pairs(wk.carry) do add(w.store, k, v) end
  for k, v in pairs(wk.loot) do add(w.store, k, v); M.stat("scavenged", v) end
  for k, v in pairs(wk.incoming or {}) do add(w.incoming, k, -v) end
  wk.carry, wk.loot, wk.incoming = {}, {}, nil
  badge(wk)
end

local function expect(wk, item, n)
  wk.incoming = wk.incoming or {}
  add(wk.incoming, item, n)
  add(sw().incoming, item, n)
end

-- Pick up whatever lies in a box, so a ghost there can be revived.
local function sweep(wk, box)
  for _, it in pairs(sw().surf.find_entities_filtered{area = box, name = "item-on-ground"}) do
    local st = it.stack
    if st.valid_for_read then add(wk.loot, st.name, st.count) end
    it.destroy()
  end
end

local function build_one(wk, id)
  local w = sw()
  local g = w.ghosts[id]
  if not (g and g.e.valid) then return "gone" end
  local e = g.e
  local item = cost(e)
  if (wk.carry[item] or 0) < 1 then return "empty" end
  local box = e.bounding_box
  local pad = {{box.left_top.x - 0.1, box.left_top.y - 0.1}, {box.right_bottom.x + 0.1, box.right_bottom.y + 0.1}}
  sweep(wk, pad)
  for _, t in pairs(w.surf.find_entities_filtered{area = pad, type = {"tree", "simple-entity"}}) do t.destroy() end
  local machine = MACHINE[e.ghost_type]
  local spore = SPORE[e.ghost_type] and w.spores
  -- other biters in the way step aside; the builder itself becomes the machine, or steps aside too
  for _, u in pairs(w.surf.find_entities_filtered{area = pad, type = "unit"}) do
    if u ~= wk.e or not spore then
      local p = w.surf.find_non_colliding_position("small-biter", u.position, 6, 0.5, true)
      if p then u.teleport(p) end
    end
  end
  local at = wk.e.position
  if spore then wk.e.teleport({at.x + 40, at.y + 40}) end
  local _, ent = e.revive()
  if not ent then
    if spore then wk.e.teleport(at) end
    g.fails = g.fails + 1
    M.stat("revive_failed")
    return "blocked"
  end
  add(wk.carry, item, -1)
  storage.ents[id] = ent
  if storage.machines[id] then storage.machines[id] = ent end
  w.ghosts[id] = nil
  settle(g, id, true)
  M.stat("built")
  if machine then M.stat("built_machines") end
  local later = w.after[id]
  w.after[id] = nil
  if later and M.run then M.run(later) end
  if spore then return "spore" end
  return "ok"
end

local function retire(wk, id)
  -- the biter is now the machine; what it still holds goes back to the nest
  local w = sw()
  for k, v in pairs(wk.carry) do add(w.store, k, v) end
  for k, v in pairs(wk.loot) do add(w.store, k, v) end
  for k, v in pairs(wk.incoming or {}) do add(w.incoming, k, -v) end
  if wk.badge and wk.badge.valid then wk.badge.destroy() end
  w.workers[wk.e.unit_number] = nil
  wk.e.destroy()
  M.stat("spores")
end

local function crafter_with(item, any)
  local w, best, bd = sw(), nil, nil
  for _, m in pairs(storage.machines) do
    if m.valid and (m.type == "furnace" or m.type == "assembling-machine") and not w.claimed["f" .. m.unit_number] then
      local inv = m.get_inventory(defines.inventory.crafter_output)
      local n = inv and inv.get_item_count(item) or 0
      -- plates from a furnace the biters feed are theirs; from any other only the surplus it can't pass on
      local ours = w.stoked[m.unit_number] and game.tick - w.stoked[m.unit_number] < 36000
      if (any and n >= 1) or (n >= 5 and (ours or n >= 20 or m.status == defines.entity_status.full_output)) then
        local d = dist2(m.position, w.home)
        if not bd or d < bd then best, bd = m, d end
      end
    end
  end
  return best
end

local function furnace_for(ore)
  local w, best, bd = sw(), nil, nil
  local smelts = storage.smelts or {}
  for id, m in pairs(storage.machines) do
    if m.valid and m.type == "furnace" and (w.claimed["s" .. m.unit_number] or 0) < STOKERS
        and (not smelts[id] or smelts[id] == SMELT[ore]) then
      local src = m.get_inventory(defines.inventory.crafter_input)
      local other = false
      for o in pairs(SMELT) do if o ~= ore and m.get_item_count(o) > 0 then other = true end end
      if not other and src.get_item_count(ore) < 10 then
        local d = dist2(m.position, w.home)
        if not bd or d < bd then best, bd = m, d end
      end
    end
  end
  return best
end

-- Out from the nest's door, where the store is, unless the biter is there already.
local function via(wk, pos, r)
  local w = sw()
  if dist2(wk.e.position, w.door) > 64 then
    wk.job.leg = {x = pos.x, y = pos.y, r = r}
    go(wk, w.door, 2.5)
  else
    go(wk, pos, r)
  end
end

local function choose(wk, ids, want, starve)
  local w = sw()
  -- 1: build the oldest ghost the store can pay for, then any of the same kind close by
  for _, id in ipairs(ids) do
    local g = w.ghosts[id]
    local item = cost_of(id)
    if item and (w.store[item] or 0) > 0 and not g.claimed and g.fails < 20 then
      local list, last = {id}, g.e.position
      g.claimed = true
      local n = 1
      if not MACHINE[g.e.ghost_type] then
        for _, id2 in ipairs(ids) do
          local g2 = w.ghosts[id2]
          if n >= math.min(CARRY, w.store[item]) then break end
          if id2 ~= id and g2 and not g2.claimed and cost_of(id2) == item and dist2(g2.e.position, last) < 36 then
            list[#list + 1] = id2
            g2.claimed = true
            last = g2.e.position
            n = n + 1
          end
        end
      end
      add(w.store, item, -n)
      wk.carry[item] = n
      badge(wk)
      wk.job = {kind = "build", ids = list, i = 1}
      via(wk, g.e.position, MACHINE[g.e.ghost_type] and 2.2 or REACH)
      return
    end
  end
  -- 1b: hand-feed a built machine that is starving, from the store or straight from another machine
  for _, st in ipairs(starve) do
    local m, item, n = st[1], st[2], st[3]
    local key = "c" .. m.unit_number .. item
    if not w.claimed[key] and m.type ~= "furnace" then
      if (w.store[item] or 0) > 0 then
        local k = math.min(w.store[item], n, CARRY)
        add(w.store, item, -k)
        wk.carry[item] = k
        w.claimed[key] = true
        wk.job = {kind = "courier", m = m, item = item, key = key}
        badge(wk)
        via(wk, m.position, 2.5)
        return
      end
      local src = crafter_with(item, true)
      if src and src ~= m then
        w.claimed[key] = true
        w.claimed["f" .. src.unit_number] = true
        wk.job = {kind = "haul", from = src, m = m, item = item, n = math.min(n, CARRY), key = key}
        go(wk, src.position, 2.5)
        return
      end
    end
  end
  -- 1c: a spill close by gets picked up before anything further off
  local litter = w.surf.find_entities_filtered{name = "item-on-ground", position = wk.e.position, radius = 10, limit = 1}[1]
  if litter then
    local key = math.floor(litter.position.x) .. "," .. math.floor(litter.position.y)
    if not w.claimed[key] then
      w.claimed[key] = true
      wk.job = {kind = "scavenge", pos = litter.position, key = key}
      go(wk, litter.position, 1.2)
      return
    end
  end
  -- 2: plates and other materials the oldest ghosts are short of
  for _, wn in ipairs(want) do
    local item, n = wn[1], wn[2]
    local src = RAW[item]
    if src then
      if SMELT[src] then
        local m = crafter_with(item)
        if m then
          w.claimed["f" .. m.unit_number] = true
          wk.job = {kind = "fetch", m = m, item = item, n = math.min(n, CARRY)}
          expect(wk, item, wk.job.n)
          go(wk, m.position, 2.2)
          return
        end
        local f = furnace_for(src)
        -- ore brought home earlier goes to a furnace before any more is dug
        if f and (w.store[src] or 0) > 0 then
          local k = math.min(w.store[src], CARRY)
          add(w.store, src, -k)
          wk.carry[src] = k
          add(w.claimed, "s" .. f.unit_number, 1)
          wk.job = {kind = "stoke", m = f, item = src}
          badge(wk)
          go(wk, f.position, 2.2)
          return
        end
        local ore = f and site(src)
        if ore then
          add(w.claimed, "s" .. f.unit_number, 1)
          wk.job = {kind = "dig", res = ore, item = src, n = CARRY, then_ = f}
          expect(wk, item, CARRY)
          go(wk, ore.position, 1.2)
          return
        end
      else
        local res = site(src)
        if res then
          wk.job = {kind = "dig", res = res, item = item, n = src == "tree" and 1 or math.min(n, CARRY)}
          expect(wk, item, src == "tree" and 4 or wk.job.n)
          go(wk, res.position, src == "tree" and 1.8 or 1.2)
          return
        end
      end
    end
  end
  -- 3: tidy up spills
  local near = w.surf.find_entities_filtered{name = "item-on-ground", position = wk.e.position, radius = 40, limit = 30}
  local best, bd
  for _, it in pairs(near) do
    local key = math.floor(it.position.x) .. "," .. math.floor(it.position.y)
    if not w.claimed[key] then
      local d = dist2(it.position, wk.e.position)
      if not bd or d < bd then best, bd = it, d end
    end
  end
  if best then
    local key = math.floor(best.position.x) .. "," .. math.floor(best.position.y)
    w.claimed[key] = true
    wk.job = {kind = "scavenge", pos = best.position, key = key}
    go(wk, best.position, 1.2)
    return
  end
  -- 4: loiter by the nest
  wk.job = {kind = "idle", until_ = game.tick + 180}
  wk.e.commandable.set_command{type = defines.command.wander, destination = w.home, radius = 8, ticks_to_wait = 150,
    distraction = defines.distraction.none}
end

local function arrived(wk)
  if not wk.target then return true end
  local d = math.sqrt(dist2(wk.e.position, wk.target))
  if d <= wk.radius + 0.3 then return true end
  -- belts carry biters, and machines stand in the way: one that has stopped, or made no headway
  -- for 5 s, close enough to reach, is there, as a player would be
  if d < (wk.best or 1e9) - 0.5 then wk.best, wk.stall = d, game.tick end
  local stuck = not wk.e.commandable.has_command or game.tick - (wk.stall or game.tick) > 300
  if stuck and d <= 6 then return true end
  if stuck then
    wk.tries = wk.tries + 1
    wk.best, wk.stall = d, game.tick
    if wk.tries > 4 then
      wk.e.teleport(wk.e.surface.find_non_colliding_position("small-biter", wk.target, 6, 0.5) or wk.target)
      M.stat("teleported_" .. (wk.job and wk.job.kind or "?") .. (wk.job and wk.job.leg and "_leg" or ""))
      return true
    end
    wk.e.commandable.set_command{type = defines.command.go_to_location, destination = wk.target, radius = wk.radius,
      distraction = defines.distraction.none}
  end
  return false
end

local function act(wk, ids)
  local w, j = sw(), wk.job
  if j.kind == "idle" then
    if game.tick >= j.until_ then wk.job = nil end
    return
  end
  if not arrived(wk) then return end
  if j.leg then
    local leg = j.leg
    j.leg = nil
    go(wk, leg, leg.r)
    return
  end
  if j.kind == "home" then
    deposit(wk)
    wk.job, wk.target = nil, nil
  elseif j.kind == "build" then
    while j.i <= #j.ids do
      local id = j.ids[j.i]
      local r = build_one(wk, id)
      if r == "spore" then retire(wk, id); return end
      if w.ghosts[id] then w.ghosts[id].claimed = nil end
      j.i = j.i + 1
      local nxt = j.ids[j.i]
      local g = nxt and w.ghosts[nxt]
      if g and g.e.valid then
        go(wk, g.e.position, REACH)
        return
      end
    end
    badge(wk)
    if next(wk.carry) or next(wk.loot) then home(wk) else wk.job, wk.target = nil, nil end
  elseif j.kind == "haul" then
    if j.from.valid then
      w.claimed["f" .. j.from.unit_number] = nil
      local got = j.from.get_inventory(defines.inventory.crafter_output).remove{name = j.item, count = j.n}
      add(wk.carry, j.item, got)
    end
    badge(wk)
    if (wk.carry[j.item] or 0) > 0 and j.m.valid then
      wk.job = {kind = "courier", m = j.m, item = j.item, key = j.key}
      go(wk, j.m.position, 2.5)
    else
      w.claimed[j.key] = nil
      wk.job, wk.target = nil, nil
    end
  elseif j.kind == "courier" then
    w.claimed[j.key] = nil
    if j.m.valid then
      local n = wk.carry[j.item] or 0
      if n > 0 then
        local put = j.m.insert{name = j.item, count = n}
        add(wk.carry, j.item, -put)
        M.stat("fed_" .. j.item, put)
      end
    end
    badge(wk)
    if next(wk.carry) or next(wk.loot) then home(wk) else wk.job, wk.target = nil, nil end
  elseif j.kind == "fetch" then
    if j.m.valid then
      w.claimed["f" .. j.m.unit_number] = nil
      local inv = j.m.get_inventory(defines.inventory.crafter_output)
      local got = inv.remove{name = j.item, count = j.n}
      add(wk.carry, j.item, got)
      M.stat("fetched_" .. j.item, got)
    end
    badge(wk)
    home(wk)
  elseif j.kind == "dig" then
    if not j.until_ then
      j.until_ = game.tick + (j.item == "tree" and CHOP or MINE * j.n)
      wk.e.commandable.set_command{type = defines.command.stop, ticks_to_wait = j.until_ - game.tick, distraction = defines.distraction.none}
      return
    end
    if game.tick < j.until_ then return end
    local res, got = j.res, 0
    if res.valid then
      if res.type == "tree" then
        got = 4
        res.destroy()
        add(wk.carry, "wood", 4)
      else
        got = math.min(j.n, res.amount)
        if got >= res.amount then res.deplete() else res.amount = res.amount - got end
        add(wk.carry, j.item, got)
      end
      M.stat("dug_" .. j.item, got)
    end
    badge(wk)
    if j.then_ and j.then_.valid then
      wk.job = {kind = "stoke", m = j.then_, item = j.item}
      go(wk, j.then_.position, 2.2)
    else
      home(wk)
    end
  elseif j.kind == "stoke" then
    if j.m.valid then
      add(w.claimed, "s" .. j.m.unit_number, -1)
      local n = wk.carry[j.item] or 0
      if n > 0 then
        local put = j.m.insert{name = j.item, count = n}
        w.stoked[j.m.unit_number] = game.tick
        add(wk.carry, j.item, -put)
        M.stat("stoked", put)
      end
    end
    -- the plates come out later, on a fetch
    for k, v in pairs(wk.incoming or {}) do add(w.incoming, k, -v) end
    wk.incoming = nil
    badge(wk)
    if next(wk.carry) then home(wk) else wk.job, wk.target = nil, nil end
  elseif j.kind == "scavenge" then
    w.claimed[j.key] = nil
    sweep(wk, {{j.pos.x - 2, j.pos.y - 2}, {j.pos.x + 2, j.pos.y + 2}})
    badge(wk)
    home(wk)
  end
end

function M.tick()
  local w = sw()
  if game.tick % 10 ~= 0 then return end
  local ids = pending()
  craft(ids)
  local n = 0
  for _ in pairs(w.workers) do n = n + 1 end
  if n < w.cap and game.tick >= w.next_regrow then
    M.spawn()
    w.next_regrow = game.tick + w.regrow
  end
  local want, starve
  for un, wk in pairs(w.workers) do
    if not wk.e.valid then
      w.workers[un] = nil
    elseif not wk.job then
      -- builds earlier in this tick may have used up ghosts and store
      ids = pending()
      starve = starve or M.starving()
      want = M.needs(ids, starve)
      choose(wk, ids, want, starve)
    else
      act(wk, ids)
    end
  end
end

-- Belts with a turn still waiting on its ghosts: the brain already counts the turn as done.
function M.held()
  local out = {}
  for _, grp in pairs(sw().groups or {}) do
    for _, op in ipairs(grp.held) do out[op[2]] = true end
  end
  return out
end

function M.read()
  local w = sw()
  local n = 0
  for _ in pairs(w.workers) do n = n + 1 end
  local jobs = {}
  for _, wk in pairs(w.workers) do if wk.job then add(jobs, wk.job.kind, 1) end end
  return {ghosts = #pending(), workers = n, errors = w.errors or 0, store = w.store, stats = w.stats, jobs = jobs, crafting = w.craft and w.craft.item}
end

return M
