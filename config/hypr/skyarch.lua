-- skyarch: what Hyprland needs to know about the skyarch agent daemon and shell.
--
-- Load it from hyprland.lua:
--
--   require("/usr/share/skyarch/hypr/skyarch.lua").setup()
--
-- setup() takes an optional table: { daemon = "/path/to/skyarchd", shell = "/path/to/skyarch-shell" }
-- for programs built elsewhere (development). Permission rules are read when Hyprland starts, not on reload.

local M = {}

-- RE2 treats these as operators; Hyprland matches permission rules as regular expressions.
local function regex_escape(text)
  return (text:gsub("[%.%+%-%*%?%[%]%^%$%(%)%{%}%|\\]", "\\%0"))
end

-- Shortcuts. Every one has a name, by which the user's changes (Settings, Shortcuts) are kept in
-- ~/.config/skyarch/shortcuts, a line each:
--
--   close = SUPER + W
--   hide = SUPER + M, SUPER + H
--   files = none
--   open firefox.desktop = SUPER + F1
--
-- `SUPER` alone is that key tapped. Four families have one line for all of their keys, with the word for them in the
-- key's place (FAMILIES). The defaults are here and in hyprland.lua, so an update brings new ones, and what was changed
-- stays. The file is only read as text: nothing in it is run. What isn't understood in it counts for nothing, and those that
-- `needed` says are never left without keys.
local shortcuts, names = {}, {}
local problems = {}
local listening = {} -- binds of ours that take no key from anybody that could have it, and aren't shown
local builds -- what setup() was told
local plain_bind -- Hyprland's own, while another is in its place (with_defaults_of)
-- The binds of Super alone, whether they run (not over what has the keyboard for itself), and whether it was a real tap.
local taps, taps_run, is_tap = {}, true, nil
local MODIFIERS = { "SUPER", "CTRL", "ALT", "SHIFT" }
local FAMILIES = {
  -- By their places, as they need Shift on a French keyboard: 1 to 9, and 0.
  digits = { "code:10", "code:11", "code:12", "code:13", "code:14", "code:15", "code:16", "code:17", "code:18", "code:19" },
  arrows = { "left", "right", "up", "down" },
  sides = { "left", "right" },
  wheel = { "mouse_down", "mouse_up" },
}
-- Keys that write nothing and move nothing: these need no other key held.
local SILENT = { print = true, sys_req = true, pause = true, scroll_lock = true, menu = true, insert = true, help = true }

-- The folder with the names of the developer agents that skyarch installed: last in PATH, so that the user's own go first.
-- The package has it in /etc/profile.d too, for logins without Hyprland.
local function name_agents()
  local data = os.getenv("XDG_DATA_HOME")
  if not data or data == "" then
    data = (os.getenv("HOME") or "") .. "/.local/share"
  end
  local path, names_of = os.getenv("PATH") or "/usr/local/bin:/usr/bin", data .. "/skyarch/bin"
  if not (":" .. path .. ":"):find(":" .. names_of .. ":", 1, true) then
    hl.env("PATH", path .. ":" .. names_of)
  end
end

-- The agent's pointer and keyboard, which nothing here is for. The pointer has no name, which Hyprland writes as
-- unknown-device. Of several alike the later ones have a number.
local function agents_devices()
  local daemon = (builds or skyarch_build or {}).daemon or "/usr/bin/skyarchd"
  local keyboard = "hl-virtual-keyboard-" .. daemon:match("([^/]+)$"):lower()
  local agent = { "unknown-device", keyboard }
  for i = 1, 9 do
    for alike = 1, 2 do
      agent[#agent + 1] = agent[alike] .. "-" .. i
    end
  end
  return agent, keyboard
end

-- One combination: the modifiers to hold, and the key. None if it can't be one.
local function combination(text)
  local held, key = {}, nil
  for part in (text .. "+"):gmatch("%s*(.-)%s*%+") do
    if key then
      held[key:upper()] = true
    end
    key = part
  end
  local modifiers, known = {}, 0
  for _, name in ipairs(MODIFIERS) do
    if held[name] then
      modifiers[#modifiers + 1] = name
    end
    known = known + (held[name] and 1 or 0)
  end
  for _ in pairs(held) do
    known = known - 1
  end
  if known ~= 0 or not key:match("^[%w_:]+$") then
    return nil
  end
  if key:match("^%d$") then
    key = "code:" .. (key == "0" and 19 or 9 + key)
  end
  local plain = key:lower()
  if plain:match("^shift_[lr]$") or plain:match("^control_[lr]$") or plain:match("^alt_[lr]$") or plain:match("^super_[lr]$") then
    return nil
  end
  -- With these held it goes to another console, and is another key.
  if held.CTRL and held.ALT and (plain:match("^f%d$") or plain:match("^f1[012]$")) then
    return nil
  end
  local tapped = plain == "super"
  if tapped then
    if #modifiers > 0 then
      return nil
    end
  elseif held.CTRL or held.ALT or held.SUPER then
    if plain == "ctrl" or plain == "alt" or plain == "shift" then
      return nil
    end
  elseif not (SILENT[plain] or plain:match("^f%d%d?$") or plain:match("^xf86") or plain:match("^mouse:27[5-9]$")
      or plain:match("^mouse:28[0-7]$")) then
    -- It would be missing for writing or clicking.
    return nil
  end
  modifiers[#modifiers + 1] = key
  return { text = table.concat(modifiers, " + "), key = key, held = #modifiers - 1, tapped = tapped, family = FAMILIES[plain] and plain }
end

-- Those of a line, apart by commas; none if one of them isn't one, or not for `shortcut`.
local function combinations(text, shortcut)
  local all = {}
  if text:match("^%s*none%s*$") then
    return all
  end
  for part in (text .. ","):gmatch("%s*(.-)%s*,") do
    local one = combination(part)
    if not one or one.family ~= shortcut.family then
      return nil
    end
    local mouse = one.key:match("^mouse") ~= nil
    -- What drags a window is a button, and approvals are answered with keys held, by hand. A yes needs Super: apps have the
    -- other keys, and Ctrl + C would say yes to whatever is asked just then.
    if (shortcut.button and not mouse) or (shortcut.needed == "answers" and (mouse or one.tapped or one.held == 0))
      or (shortcut.name == "approve" and not one.text:find("SUPER + ", 1, true)) then
      return nil
    end
    all[#all + 1] = one
  end
  return all
end

local function written(combos)
  local texts = {}
  for _, one in ipairs(combos) do
    texts[#texts + 1] = one.text
  end
  return #texts > 0 and table.concat(texts, ", ") or "none"
end

-- What Hyprland is to bind for one: a name for each of its keys.
local function keys_of(one)
  if one.tapped then
    return { "SUPER_L", "SUPER_R" }
  end
  if not one.family then
    return { one.text }
  end
  local keys, held = {}, one.text:sub(1, -#one.key - 1)
  for i, key in ipairs(FAMILIES[one.family]) do
    keys[i] = held .. key
  end
  return keys
end

-- Binds what an act does to one combination, and adds what came of it to `binds`. Whether Hyprland took it.
local function bind_act(shortcut, act, one, binds)
  for i, keys in ipairs(keys_of(one)) do
    local flags = {}
    for name, value in pairs(act.flags or {}) do
      flags[name] = value
    end
    -- It is the letting go that is waited for: until then other keys may follow. Hyprland itself leaves it out then.
    if one.tapped then
      flags.release, flags.repeating = true, nil
    end
    flags.device = flags.device or { inclusive = false, list = agents_devices() }
    local run = act.run
    if act.main then
      flags.description = shortcut.description
      if shortcut.each then
        run, flags.description = shortcut.each(i)
      end
    elseif act.each then
      run = act.each(i)
    end
    if one.tapped then
      local does = act.tap or run
      run = function()
        if is_tap and is_tap() then
          if type(does) == "function" then
            does()
          else
            hl.dispatch(does)
          end
        end
      end
    end
    local bind = (plain_bind or hl.bind)(keys, run, flags)
    if not bind then
      return false
    end
    if one.tapped then
      for at = #taps, 1, -1 do
        if not taps[at].arg then
          table.remove(taps, at)
        end
      end
      taps[#taps + 1] = bind
      bind:set_enabled(taps_run)
    end
    if act.made then
      act.made(bind)
    end
    binds[#binds + 1] = { bind = bind, one = one, main = act.main, act = act }
  end
  return true
end

-- Gives a shortcut these keys, and only then takes the old ones away.
local function rebind(shortcut, combos)
  local binds, taken = {}, true
  for _, one in ipairs(combos) do
    for _, act in ipairs(shortcut.acts) do
      taken = taken and bind_act(shortcut, act, one, binds)
    end
  end
  for _, old in ipairs(taken and shortcut.binds or binds) do
    old.bind:remove()
  end
  if taken then
    shortcut.binds, shortcut.now = binds, combos
  end
  return taken
end

-- A shortcut of skyarch's own. How to add one: "Adding a shortcut" in docs/architecture.md.
--   description, group: what it does, and under which heading the settings have it
--   keys: the default, as in the file above; "none" for one that has keys only if the user gives it some
--   run, flags: what Hyprland's hl.bind takes; for a family `each`, which gives what the first, second … of its keys does,
--     and what that is called
--   tap: what a tap of Super alone does in the place of run, where that is to differ
--   before: a function that is run first, but not on a locked computer
--   made: a function that is given each bind that is made
--   needed: true for one that is never left without keys, "answers" for those that only the user's hand may press
function M.bind(name, what)
  local shortcut = { name = name, binds = {}, acts = {} }
  for field, value in pairs(what) do
    shortcut[field] = value
  end
  local first = combination(what.keys:match("^[^,]+")) or { key = "" }
  shortcut.family, shortcut.button = first.family, first.key:match("^mouse:") ~= nil
  if what.before then
    shortcut.acts[1] = { run = what.before }
  end
  shortcut.acts[#shortcut.acts + 1] = { run = what.run, tap = what.tap, flags = what.flags, made = what.made, main = true }
  shortcut.main = #shortcut.acts
  shortcut.default = combinations(what.keys, shortcut)
  local before = shortcuts[name]
  if not before then
    names[#names + 1] = name
  end
  shortcuts[name] = shortcut
  -- At once: should something below fail, there are the defaults.
  rebind(shortcut, { table.unpack(shortcut.default) })
  -- One of the same name takes its place.
  for _, old in ipairs(before and before.binds or {}) do
    old.bind:remove()
  end
end

-- Something more that happens with the keys of the shortcut `name`, whichever these are; it isn't shown. `keys` are for
-- a configuration that has no shortcut of that name.
local function also(name, keys, act)
  local shortcut = shortcuts[name]
  if not shortcut then
    for part in keys:gmatch("[^,]+") do
      bind_act({}, act, combination(part), {})
    end
    return
  end
  shortcut.acts[#shortcut.acts + 1] = act
  for _, one in ipairs(shortcut.now) do
    bind_act(shortcut, act, one, shortcut.binds)
  end
end

-- The shell's tour of the shortcuts (its onboarding/tour.rs) hears of the keys of one shortcut, the one that is being tried: they do
-- what they always do, and this says besides that a person pressed them. It says nothing of the agent's keyboard and
-- pointer, as no shortcut is for them. Without a name nothing is listened for.
local heard_of
function skyarch_tour(name)
  if heard_of then
    local shortcut, act = heard_of.shortcut, heard_of.act
    for at = #shortcut.acts, 1, -1 do
      if shortcut.acts[at] == act then table.remove(shortcut.acts, at) end
    end
    for at = #shortcut.binds, 1, -1 do
      if shortcut.binds[at].act == act then table.remove(shortcut.binds, at).bind:remove() end
    end
    heard_of = nil
  end
  local shortcut = name and shortcuts[name]
  if shortcut then
    local act = {
      run = function() hl.dispatch(hl.dsp.event("skyarch-tour " .. name)) end,
      flags = { non_consuming = true },
    }
    heard_of = { shortcut = shortcut, act = act }
    also(name, "", act)
  end
end
-- Where the person was before the tour, and that they are back there. It is kept here for a shell that ends in the middle: the
-- next one brings them back as it starts. The windows to practise on went with the one before.
local came_from
function skyarch_tour_from(workspace, window)
  came_from = { workspace = workspace, window = window }
end
function skyarch_tour_ends()
  skyarch_tour()
  local from = came_from
  came_from = nil
  if not from then return end
  hl.dispatch(hl.dsp.focus({ workspace = from.workspace }))
  local window = from.window and hl.get_window("address:" .. from.window)
  -- Not one that was hidden or closed since.
  if window and window.workspace and not window.workspace.special then
    hl.dispatch(hl.dsp.focus({ window = window }))
  end
end

-- For what a kind of hardware or the live medium brings: plain hl.unbind and hl.bind there change the defaults above, so that
-- the user's own keys win over them. Taking a key away and binding what has the same description, or the same key, is
-- one shortcut's new default.
function M.with_defaults_of(load)
  local unbind, open = hl.unbind, nil
  plain_bind = hl.bind
  hl.unbind = function(keys)
    local wanted = combination(keys)
    for _, name in ipairs(wanted and names or {}) do
      local shortcut = shortcuts[name]
      for at, one in ipairs(shortcut.default) do
        if one.text:lower() == wanted.text:lower() then
          table.remove(shortcut.default, at)
          rebind(shortcut, { table.unpack(shortcut.default) })
          open = { shortcut = shortcut, at = at, keys = wanted.text:lower() }
          return
        end
      end
    end
    unbind(keys)
  end
  hl.bind = function(keys, run, flags)
    local one, shortcut = combination(keys), open and open.shortcut
    -- An older file of the hardware's may bring what is there by now.
    for _, name in ipairs(one and names or {}) do
      local there = shortcuts[name]
      for _, default in ipairs(flags and flags.description == there.description and there.default or {}) do
        if default.text:lower() == one.text:lower() then
          return there.binds[1].bind
        end
      end
    end
    if not one or not shortcut
      or not (one.text:lower() == open.keys or flags and flags.description == shortcut.description) then
      return plain_bind(keys, run, flags)
    end
    table.insert(shortcut.default, open.at, one)
    open = nil
    local act = shortcut.acts[shortcut.main]
    act.run, act.flags = run, flags
    rebind(shortcut, { table.unpack(shortcut.default) })
  end
  local done, why = pcall(load)
  hl.bind, hl.unbind, plain_bind = plain_bind, unbind, nil
  if not done then
    error(why, 0)
  end
end

-- The user's changes, by name, and those that open an application in the order of the file.
local function changes()
  local config = os.getenv("XDG_CONFIG_HOME")
  if not config or config:sub(1, 1) ~= "/" then
    config = (os.getenv("HOME") or "") .. "/.config"
  end
  local changed, own = {}, {}
  local file, _, why = io.open(config .. "/skyarch/shortcuts", "r")
  -- 2: there is none, as nothing was changed.
  if not file and why == 2 then
    return changed, own
  end
  local text, broken
  if file then
    text, broken = file:read(65536)
    file:close()
  end
  if not file or broken or text and text:find("\0", 1, true) then
    problems[#problems + 1] = "The file with your shortcuts can't be read, so all have their default keys."
    return changed, own
  end
  local number = 0
  for line in ((text or "") .. "\n"):gmatch("(.-)\r?\n") do
    number = number + 1
    local name, keys = line:match("^%s*([^#=%s][^=]-)%s*=%s*(.-)%s*$")
    local app = name and name:match("^open%s+([%w%._%-]+%.desktop)$")
    local shortcut = name and shortcuts[name]
    if app then
      shortcut = { name = "open " .. app, app = app }
    end
    if shortcut and (app or not shortcut.app) then
      local combos = combinations(keys, shortcut)
      if not combos or (#combos == 0 and (shortcut.needed or app)) then
        problems[#problems + 1] = ("Line %d of ~/.config/skyarch/shortcuts isn't understood."):format(number)
      elseif app then
        changed[shortcut.name] = combos
        own[#own + 1] = shortcut
      else
        changed[name] = combos
      end
    elseif not name and not line:match("^%s*#") and not line:match("^%s*$") then
      problems[#problems + 1] = ("Line %d of ~/.config/skyarch/shortcuts isn't understood."):format(number)
    end
    -- One of another version of skyarch, with a name that isn't here, waits for that.
  end
  return changed, own
end

-- Who has which keys, with the user's changes: no two the same. Theirs go before a default, but no needed one is
-- left without.
local function shared_out(changed)
  local has, holder = {}, {}
  local function take(name, one)
    for _, keys in ipairs(keys_of(one)) do
      local other = holder[keys:lower()]
      if other then
        -- Twice in one line is once.
        return other == name
      end
    end
    for _, keys in ipairs(keys_of(one)) do
      holder[keys:lower()] = name
    end
    has[name][#has[name] + 1] = one
    return true
  end
  local function each(needed, own, f)
    for _, name in ipairs(names) do
      if (shortcuts[name].needed ~= nil) == needed and (changed[name] ~= nil) == own then
        f(name, shortcuts[name], changed[name] or shortcuts[name].default)
      end
    end
  end
  for _, name in ipairs(names) do
    has[name] = {}
  end
  for _, round in ipairs({ { true, true }, { false, true }, { true, false }, { false, false } }) do
    each(round[1], round[2], function(name, shortcut, combos)
      for _, one in ipairs(combos) do
        if not take(name, one) and changed[name] then
          problems[#problems + 1] = ("“%s” can't have keys that another shortcut has."):format(shortcut.description)
        end
      end
    end)
  end
  for _, name in ipairs(names) do
    local shortcut = shortcuts[name]
    if shortcut.needed and #has[name] == 0 then
      for _, one in ipairs(shortcut.default) do
        for _, keys in ipairs(keys_of(one)) do
          local other = holder[keys:lower()]
          if other and shortcuts[other].needed then
            return nil
          elseif other then
            for at, theirs in ipairs(has[other]) do
              for _, key in ipairs(keys_of(theirs)) do
                if key:lower() == keys:lower() then
                  table.remove(has[other], at)
                  break
                end
              end
            end
            holder[keys:lower()] = nil
            problems[#problems + 1] = ("“%s” lost its keys to “%s”, which can't be without."):format(
              shortcuts[other].description, shortcut.description)
          end
        end
        take(name, one)
      end
    end
  end
  -- What the user chose and can't have leaves the default, where that is free.
  for _, name in ipairs(names) do
    if changed[name] and #changed[name] > 0 and #has[name] == 0 then
      for _, one in ipairs(shortcuts[name].default) do
        take(name, one)
      end
    end
  end
  return has
end

-- Reads the user's changes, and gives every shortcut the keys that it is to have; what has them already isn't touched.
local function give_keys()
  problems = {}
  local changed, own = changes()
  local opens = {}
  for _, one in ipairs(own) do
    opens[one.name] = true
    if not shortcuts[one.name] then
      names[#names + 1] = one.name
      shortcuts[one.name] = {
        name = one.name,
        app = one.app,
        group = "own",
        description = "Open " .. one.app:gsub("%.desktop$", ""),
        default = {},
        now = {},
        binds = {},
        -- The running shell opens it, as from its Apps menu: no command is made of what the file says.
        acts = { { main = true, run = function() hl.dispatch(hl.dsp.event("skyarch-open " .. one.app)) end } },
      }
    end
  end
  for at = #names, 1, -1 do
    local name = names[at]
    if shortcuts[name].app and not opens[name] then
      rebind(shortcuts[name], {})
      shortcuts[name] = nil
      table.remove(names, at)
    end
  end
  local has = shared_out(changed)
  if not has then
    problems = { "The file with your shortcuts leaves an important one without keys, so all have their default keys." }
    has = shared_out({})
  end
  for _, name in ipairs(names) do
    local shortcut = shortcuts[name]
    if written(has[name]) ~= written(shortcut.now) and not rebind(shortcut, has[name]) then
      problems[#problems + 1] = ("Hyprland doesn't know the keys of “%s”."):format(shortcut.description)
    end
  end
end

-- For skyarchd, after it changed the file.
function skyarch_shortcuts_read()
  give_keys()
  hl.dispatch(hl.dsp.event("skyarch-shortcuts"))
end

-- What there is, for skyarchd and the shell (hyprctl repl 'return skyarch_shortcuts()'), a line for each and what is told of
-- it apart by tabs: name, group, whether it's needed, the default keys, those it has, which numbers Hyprland gave its bindings
-- (`arg` in `hyprctl binds`), and what it does. What the user's own configuration has unbound since isn't among them.
function skyarch_shortcuts()
  local lines = {}
  for _, problem in ipairs(problems) do
    lines[#lines + 1] = "problem\t" .. problem
  end
  local quiet = {}
  for _, bind in ipairs(listening) do
    quiet[#quiet + 1] = bind.arg
  end
  lines[#lines + 1] = "quiet\t" .. table.concat(quiet, " ")
  for _, name in ipairs(names) do
    local shortcut = shortcuts[name]
    local there, listed, numbers = {}, {}, {}
    -- What it was given, which the user's own config may have taken away again.
    local given, told = {}, {}
    for _, made in ipairs(shortcut.binds) do
      local number = made.bind.arg
      if made.main and not told[made.one] then
        told[made.one] = true
        given[#given + 1] = made.one
      end
      if number then
        numbers[#numbers + 1] = number
        if made.main and not listed[made.one] then
          listed[made.one] = true
          there[#there + 1] = made.one
        end
      end
    end
    lines[#lines + 1] = table.concat({
      "shortcut", name, shortcut.group, shortcut.needed == "answers" and "answers" or shortcut.needed and "needed" or "",
      written(given) ~= written(shortcut.default) and "changed" or "", written(shortcut.default), written(there), table.concat(numbers, " "), shortcut.description,
    }, "\t")
  end
  return table.concat(lines, "\n")
end

-- A person's own build of skyarch (docs/own-builds.md) runs only in a session that was started with it: just then may
-- it see the screen, as permissions are given when Hyprland starts. So it is noted once for this Hyprland, beside its
-- sockets, for the programs that start. Any build may, not this one alone: with the next no login is needed. Without an
-- own build none may.
local function own_builds()
  local home, data = os.getenv("HOME"), os.getenv("XDG_DATA_HOME")
  local runtime, signature = os.getenv("XDG_RUNTIME_DIR"), os.getenv("HYPRLAND_INSTANCE_SIGNATURE")
  if not data or data:sub(1, 1) ~= "/" then
    data = home and home .. "/.local/share"
  end
  if not (data and runtime and signature) then
    return nil
  end
  local own = data .. "/skyarch/own"
  local note = runtime .. "/hypr/" .. signature .. "/skyarch-own"
  local file, said = io.open(note, "r"), nil
  if file then
    said = file:read("l")
    file:close()
  else
    local chosen = io.open(own .. "/on/build.json", "r")
    said = chosen and "yes" or "no"
    if chosen then
      chosen:close()
    end
    file = io.open(note, "w")
    if not file then
      return nil
    end
    file:write(said, "\n")
    file:close()
  end
  return said == "yes" and regex_escape(own) .. "/builds/[0-9a-f]+/bin/skyarchd" or nil
end

function M.setup(opts)
  opts = opts or {}
  builds = opts
  local daemon = opts.daemon or "/usr/bin/skyarchd"
  local shell = opts.shell or "/usr/bin/skyarch-shell"
  name_agents()

  -- Programs must be allowed to capture the screen; Hyprland asks the user for every other one.
  -- The daemon is allowed by its path, which is why it runs from a fixed one.
  hl.config({ ecosystem = { enforce_permissions = true } })
  hl.permission(regex_escape(daemon), "screencopy", "allow")
  local own = not opts.daemon and own_builds()
  if own then
    hl.permission(own, "screencopy", "allow")
  end

  -- The portal shares the screen (ScreenCast) for other apps once the user agrees in its own
  -- dialog, so Hyprland doesn't ask a second time. Its screenshots aren't used: it runs grim for
  -- those, and grim stays unallowed, or every program could capture by running it. The daemon takes
  -- them for the portal instead, and the shell asks the user each time.
  hl.permission(regex_escape("/usr/lib/xdg-desktop-portal-hyprland"), "screencopy", "allow")

  -- The daemon's virtual keyboard (named after its executable) reaches applications only: the
  -- agent never triggers compositor key bindings, including the kill switch. Compositor actions
  -- go through IPC, where they are checked and audited. Keys still held when the daemon stops
  -- are released.
  local _, keyboard = agents_devices()
  hl.device({
    name = keyboard,
    keybinds = false,
    release_pressed_on_close = true,
  })

  -- While keys are chosen in the settings, their window inhibits every shortcut, so that it hears what is pressed. What
  -- stops the agent, and what shuts the microphone, works all the same, and only then goes on to the window too, which says
  -- that these are taken: each is bound twice, and one of the two is on. The keys to talk and to dictate with rest. A window that crashed
  -- doesn't leave it like that.
  local choosing, turn = false, 0
  local usual, during = {}, {}
  local function switched(bind, only_then)
    bind:set_enabled((only_then or false) == choosing)
    local all = only_then and during or usual
    -- What was taken away meanwhile has no number any more.
    for at = #all, 1, -1 do
      if not all[at].arg then
        table.remove(all, at)
      end
    end
    all[#all + 1] = bind
  end
  function skyarch_choosing(on)
    choosing, turn = on, turn + 1
    local now = turn
    -- First what comes, so that there is always one.
    for _, bind in ipairs(on and during or usual) do
      bind:set_enabled(true)
    end
    for _, bind in ipairs(on and usual or during) do
      bind:set_enabled(false)
    end
    if on then
      hl.timer(function()
        if now == turn then
          skyarch_choosing(false)
        end
      end, { timeout = 25000, type = "oneshot" })
    end
  end

  -- The kill switch: Super + Ctrl + Backspace stops the daemon at once, whatever it is doing.
  -- It stays stopped until started again (systemctl --user start skyarchd, or the next login).
  local stop = hl.dsp.exec_cmd("systemctl --user stop skyarchd.service")
  M.bind("stop", {
    group = "agent", description = "Stop the agent (kill switch)", needed = "answers",
    keys = "SUPER + CTRL + BackSpace", run = stop,
    -- Also where a virtual machine, or the settings, take all shortcuts.
    flags = { dont_inhibit = true }, made = switched,
  })
  also("stop", "SUPER + CTRL + BackSpace", {
    run = stop,
    flags = { dont_inhibit = true, non_consuming = true },
    made = function(bind) switched(bind, true) end,
  })

  -- Super + Space shows and hides the conversation with the agent (the running shell's
  -- toggle-conversation action).
  M.bind("conversation", {
    group = "agent", description = "Show or hide the conversation with the agent", needed = true,
    keys = "SUPER + space", run = hl.dsp.exec_cmd(shell .. " --conversation"),
  })

  -- Super + Shift + D shows it with its field for the user's own developer agent (toggle-develop). It starts none.
  M.bind("develop", {
    group = "agent", description = "Start a developer agent: what you type goes to it",
    keys = "SUPER + SHIFT + d", run = hl.dsp.exec_cmd(shell .. " --develop"),
  })

  local agent = agents_devices()
  -- The key to talk to the agent with: held, for as long as it is held; tapped, until you pause. Super + T, until the
  -- daemon says that another one was chosen (Settings, Voice), which it does whenever this file was read.
  -- Hyprland tells the daemon, which has it as a global shortcut, when it goes down and comes up. Whatever has the
  -- focus, also a virtual machine that takes all shortcuts; but not on the lock screen, and not for the
  -- agent. What was bound before stays until all of the new ones are.
  -- The other keys drop what is being said, with the first still down or after a tap.
  -- The key to dictate into the app in front is another one like it. The daemon says which, always: it takes Super + D
  -- only where that does nothing else.
  local voice, voice_binds = {}, {}
  local function voice_key(which, its)
    local new, bound = {}, {}
    local function bind(combo, what, description, during)
      local made = hl.bind(combo, hl.dsp.global("ai.skyarch:" .. what), {
        description = description,
        submap_universal = true,
        dont_inhibit = true,
        non_consuming = during,
        device = { inclusive = false, list = agent },
      })
      new[#new + 1] = made
      switched(made, during)
      if during then
        listening[#listening + 1] = made
      end
    end
    local both = { talk = voice.talk, dictate = voice.dictate, [which] = its }
    if both.talk then
      bind(both.talk.keys, "talk", "Talk to the agent")
    end
    if both.dictate then
      bind(both.dictate.keys, "dictate", "Dictate into the app in front")
    end
    for _, one in pairs(both) do
      for _, combo in ipairs(one.cancel) do
        if not bound[combo] then
          bound[combo] = true
          bind(combo, "cancel", "Drop what you are saying to the agent")
          bind(combo, "cancel", "Drop what you are saying to the agent", true)
        end
      end
    end
    for _, old in ipairs(voice_binds) do
      old:remove()
    end
    voice, voice_binds = both, new
  end
  function skyarch_talk_key(keys, cancel)
    voice_key("talk", { keys = keys, cancel = cancel })
  end
  function skyarch_dictation_key(keys, cancel)
    voice_key("dictate", { keys = keys, cancel = cancel })
  end
  skyarch_talk_key("SUPER + t", { "SUPER + escape" })

  -- While the conversation's card shows, the shell hears where the person presses a button or turns the
  -- wheel, and when they ask for another window: outside the card, that hides it. The press goes on to
  -- what it was for (non_consuming), in every submap; but a mouse's button to talk with is for that alone. The
  -- agent's pointer and keyboard are left out.
  local elsewhere, hearing = {}, false
  local function telling(words, button)
    return function()
      for _, one in pairs(voice) do
        if button and button == one.keys then
          return
        end
      end
      for _, word in ipairs(words) do
        if word == "pressed" then
          local at = hl.get_cursor_pos()
          word = ("pressed %.1f %.1f"):format(at.x, at.y)
        end
        hl.dispatch(hl.dsp.event("skyarch-elsewhere " .. word))
      end
    end
  end
  local function listens(bind)
    bind:set_enabled(hearing)
    elsewhere[#elsewhere + 1] = bind
    listening[#listening + 1] = bind
  end
  local function tell(button, release, words)
    listens(hl.bind(button, telling(words, button), {
      non_consuming = true,
      ignore_mods = true,
      release = release,
      submap_universal = true,
      device = { inclusive = false, list = agent },
    }))
  end
  for button = 272, 276 do
    tell("mouse:" .. button, false, { "pressed" })
    tell("mouse:" .. button, true, { "let-go" })
  end
  for _, wheel in ipairs({ "mouse_up", "mouse_down", "mouse_left", "mouse_right" }) do
    tell(wheel, false, { "pressed", "let-go" })
  end
  -- The keys for the window on that side, which Hyprland refuses while the card has the keyboard.
  also("focus", "SUPER + arrows", {
    run = telling({ "focus" }),
    flags = { non_consuming = true, ignore_mods = false, submap_universal = true },
    made = listens,
  })
  -- So it does while the agent's questions show, or notifications: outside them, the keyboard goes back.
  local hears = { ["skyarch-conversation"] = false, ["skyarch-question"] = false, ["skyarch-notification"] = false }
  local over = {}
  local function hear(layer, shown)
    -- What a tap of Super must not touch, below. The card hears the key itself.
    local name = layer.namespace
    if name:match("^skyarch%-screenshot") and name ~= "skyarch-screenshot-preview" or name == "skyarch-conversation"
      or name == "skyarch-approval" or name == "skyarch-question" or name == "skyarch-picture"
      or name == "skyarch-password" then
      over[name] = math.max(0, (over[name] or 0) + (shown and 1 or -1))
      taps_run = true
      for _, count in pairs(over) do
        taps_run = taps_run and count == 0
      end
      for _, bind in ipairs(taps) do
        bind:set_enabled(taps_run)
      end
    end
    if hears[layer.namespace] ~= nil then
      hears[layer.namespace] = shown
      hearing = hears["skyarch-conversation"] or hears["skyarch-question"] or hears["skyarch-notification"]
      for _, bind in ipairs(elsewhere) do
        bind:set_enabled(hearing)
      end
    end
  end
  -- Super alone, tapped, is a shortcut like others, at first of the Apps menu: let go within TAP milliseconds, with
  -- nothing pressed, let go of or scrolled in between. Hyprland runs a release bind of a modifier also after a shortcut
  -- that went to a program, a click there or a long hold, so what the keys and buttons did is kept here: the key that went
  -- down last, and when. The bind keeps the key itself from programs, some of which act on it; the modifier they are
  -- told as before. It doesn't run on a locked screen, nor while a program has all shortcuts for itself.
  local TAP = 400
  local last
  local down = {}
  hl.on("input.keyboard.key", function(code, time, state)
    if state == 1 then
      last = { code = code, time = time }
    elseif last and last.code == code and not last.up then
      last.up = time
    else
      last = nil
    end
  end)
  local function other()
    last = nil
  end
  for _, what in ipairs({ "mouse:272", "mouse:273", "mouse:274", "mouse:275", "mouse:276",
    "mouse_up", "mouse_down", "mouse_left", "mouse_right" }) do
    for _, release in ipairs(what:match(":") and { false, true } or { false }) do
      listening[#listening + 1] = hl.bind(what, function()
        down[what] = not release and what:match(":") ~= nil or nil
        other()
      end, { non_consuming = true, ignore_mods = true, release = release, submap_universal = true,
        device = { inclusive = false, list = agent } })
    end
  end
  -- A swipe over the touchpad to another workspace.
  hl.on("workspace.active", other)
  function is_tap()
    -- Nor while something is dragged.
    return last and last.up and not next(down) and last.up >= last.time and last.up - last.time <= TAP
  end
  hl.on("layer.opened", function(layer) hear(layer, true) end)
  hl.on("layer.closed", function(layer) hear(layer, false) end)
  -- The config was read again while the card shows.
  for _, layer in ipairs(hl.get_layers()) do
    if layer.mapped then
      hear(layer, true)
    end
  end

  -- Windows with the mouse: Super + drag with the left button moves one, and the others make room where it
  -- is dropped; with the right button it resizes it, from anywhere in it. Hyprland's own dispatchers look
  -- only for a window under the pointer, also where the card, a bar or an approval lies over it: a press on
  -- one of those is that one's (pass_event). The progress sheet and the agent's own pointer let clicks
  -- through. Not for the agent, which may press with the person's pointer while they hold Super.
  local through = { ["skyarch-progress"] = true, ["skyarch-pointer"] = true }
  local function on_layer()
    local at = hl.get_cursor_pos()
    for _, layer in ipairs(hl.get_layers()) do
      if layer.mapped and layer.layer >= 2 and not through[layer.namespace]
        and at.x >= layer.x and at.x < layer.x + layer.w
        and at.y >= layer.y and at.y < layer.y + layer.h then
        return true
      end
    end
    return false
  end
  local function arrange(name, button, what, description)
    -- Run as the button is pressed, and again as it is let go.
    M.bind(name, {
      group = "windows", description = description, keys = "SUPER + mouse:" .. button,
      run = function()
        if on_layer() then
          return { pass_event = true }
        end
        return hl.dispatch(what)
      end,
      flags = { mouse = true },
    })
  end
  arrange("move", 272, hl.dsp.window.drag(), "Move the window to where it is dropped")
  arrange("resize", 273, hl.dsp.window.resize(), "Resize the window")
  -- Without Super the gap between two windows can be dragged, and the edge of a floating one. Hyprland takes no
  -- press inside a window for that, but for its cut-off corners, so a scrollbar at the edge stays the window's.
  -- What the area adds to the border counts around floating windows, where it lies over the window behind:
  -- 8 pixels with the border, enough to hit and less than a scrollbar. Between two tiles it is all of the gap
  -- either way.
  hl.config({
    general = {
      resize_on_border = true,
      extend_border_grab_area = 7,
      hover_icon_on_border = true,
    },
    -- A click with Super held isn't a drag yet: it would take a tile out and put it back elsewhere.
    binds = { drag_threshold = 5 },
  })

  -- Super + M, or Super + H, hides the window with the focus, and the shell's bar keeps its icon to bring it back. A hidden
  -- window is on a special workspace of its own, whose name says where it came from (hidden-3-…, from
  -- workspace 3): so that outlives a restart of the shell, and nothing else is taken for the window's place.
  -- Whatever focuses it (the bar, the dock, an application, the agent) makes Hyprland show that workspace over
  -- the others; at once, before a picture of that, the window goes back where it came from instead.
  local function hidden_from(workspace)
    return workspace and workspace.addressable_name:match("^special:hidden%-(%d+)%-")
  end
  local pinned = "skyarch-pinned" -- the tag of one that was on all workspaces, which a hidden one can't be
  local function hide(window)
    local workspace = window and window.workspace
    -- One on a named workspace would be in no bar.
    if not workspace or workspace.special or not workspace.id then
      return
    end
    if window.pinned then
      hl.dispatch(hl.dsp.window.tag({ tag = "+" .. pinned, window = window }))
      hl.dispatch(hl.dsp.window.pin({ action = "off", window = window }))
    end
    local name = ("special:hidden-%d-%s"):format(workspace.id, window.stable_id)
    hl.dispatch(hl.dsp.window.move({ workspace = name, follow = false, window = window }))
  end
  hl.on("workspace.special_active", function(workspace)
    local from = hidden_from(workspace)
    if not from then
      return
    end
    -- A group is hidden as a whole, and what a hidden window opened may be with it.
    local front, windows = workspace.last_window, workspace:get_windows()
    front = front or windows[1]
    for _, window in ipairs(windows) do
      if window.address ~= front.address then
        hl.dispatch(hl.dsp.window.move({ workspace = from, follow = false, window = window }))
      end
    end
    if front then
      local fullscreen = front.fullscreen
      hl.dispatch(hl.dsp.window.move({ workspace = from, window = front }))
      -- On the way the focus was on another window there for a moment, which ends that.
      if fullscreen > 0 and front.fullscreen ~= fullscreen then
        local mode = fullscreen == 1 and "maximized" or "fullscreen"
        hl.dispatch(hl.dsp.window.fullscreen({ mode = mode, action = "set", window = front }))
      end
    end
    for _, window in ipairs(windows) do
      for _, tag in ipairs(window.tags) do
        if tag == pinned then
          hl.dispatch(hl.dsp.window.tag({ tag = "-" .. pinned, window = window }))
          hl.dispatch(hl.dsp.window.pin({ action = "on", window = window }))
        end
      end
    end
  end)
  -- For the shell's menus: skyarch_hide("address:0x…").
  function skyarch_hide(window)
    hide(hl.get_window(window))
  end
  -- What is started on a workspace opens there, however long it takes and wherever the person is by then:
  -- the shell, skyarch's link opener and the agent say so first.
  --   skyarch_opens({ workspace = "3", classes = { "firefox" }, bring = true })
  -- `workspace` as window rules name it, `classes` in small letters. An application that runs already opens its
  -- window itself, so this goes by the class and not by what the command starts. While the person is on that
  -- workspace nothing is changed. `behind`: the new window takes no focus and shows no workspace, for the agent.
  -- `bring`: of an application that opens no other window, the one that it has comes here instead, where it
  -- would only have asked for attention elsewhere; `alone`: that is known, and it comes at once.
  local AWAITED, RUNNING, LATE, FIRST, MORE, ASKED, SILENT = 40000, 10000, 3000, 2000, 8000, 300, 4000
  local awaited, rules = {}, {}
  local function later(time, f)
    hl.timer(f, { timeout = time, type = "oneshot" })
  end
  -- Where a new window comes up by itself.
  local function present()
    local shown = hl.get_active_special_workspace() or hl.get_active_workspace()
    return shown and (hidden_from(shown) or shown.addressable_name)
  end
  local function follow()
    local here, needed = present(), {}
    for _, one in ipairs(awaited) do
      needed[one.rule] = needed[one.rule] or not one.came and (one.behind or here ~= one.workspace)
    end
    for name, rule in pairs(rules) do
      rule:set_enabled(needed[name] or false)
    end
  end
  local function finish(one)
    one.over = true
    for at, other in ipairs(awaited) do
      if other == one then
        table.remove(awaited, at)
        return follow()
      end
    end
  end
  local function its(one, window)
    return window and one.classes[(window.class or ""):lower()]
  end
  local function has(one)
    local windows = {}
    for _, window in ipairs(hl.get_windows()) do
      if its(one, window) then
        windows[#windows + 1] = window
      end
    end
    return windows
  end
  local function bring(one, address)
    local window = hl.get_window("address:" .. address)
    finish(one)
    if not window or not window.workspace then
      return
    end
    if window.workspace.addressable_name ~= one.workspace then
      hl.dispatch(hl.dsp.window.move({ workspace = one.workspace, follow = false, window = window }))
    end
    if present() == one.workspace then
      hl.dispatch(hl.dsp.focus({ window = "address:" .. address }))
    end
  end
  function skyarch_opens(what)
    local one = { workspace = what.workspace, behind = what.behind, bring = what.bring, classes = {} }
    local names = {}
    for _, class in ipairs(what.classes) do
      one.classes[class] = true
      names[#names + 1] = regex_escape(class)
    end
    local windows = has(one)
    if what.alone and windows[1] then
      table.sort(windows, function(a, b) return a.focus_history_id < b.focus_history_id end)
      bring(one, windows[1].address)
      return
    end
    -- What was started before and is there already, or shows no window as it seems, doesn't draw this one to its
    -- workspace.
    for _, other in ipairs({ table.unpack(awaited) }) do
      if (other.opened or other.late) and next(other.classes) and one.classes[next(other.classes)] then
        finish(other)
      end
    end
    -- One that isn't running yet may show a picture first, or bring back several windows.
    one.starts = not windows[1]
    -- A rule can't be taken away, only switched off: there is one for each application and workspace.
    local classes = "(?i)^(" .. table.concat(names, "|") .. ")$"
    one.rule = one.workspace .. " " .. classes
    rules[one.rule] = rules[one.rule] or hl.window_rule({
      name = "skyarch-opens " .. one.rule,
      match = { class = classes },
      workspace = one.workspace .. " silent",
      no_initial_focus = true,
    })
    awaited[#awaited + 1] = one
    follow()
    if one.starts then
      later(AWAITED, function() finish(one) end)
    else
      later(LATE, function() one.late = true end)
      later(RUNNING, function() finish(one) end)
    end
    if one.bring and not one.starts then
      later(SILENT, function()
        local windows = has(one)
        if not one.over and not one.opened and #windows == 1 then
          bring(one, windows[1].address)
        end
      end)
    end
  end
  for _, event in ipairs({ "workspace.active", "workspace.special_active", "monitor.focused" }) do
    hl.on(event, follow)
  end
  -- A window that opened out of the person's sight, until it had the focus once and lost it. Chromium's browsers take
  -- such a one for the window in use as it opens, and don't notice its first focus, which the clients list can't
  -- tell otherwise (skyarch-open-link). So they do with one that the person leaves right as it opens, so every
  -- window counts as unseen for its first second.
  local unseen, YOUNG, young, front = "skyarch-unseen", 1000, {}, nil
  local function tagged(window, name)
    for _, tag in ipairs(window and window.tags or {}) do
      if tag == name then return true end
    end
    return false
  end
  local function seen(window)
    if tagged(window, unseen) and not young[window.address] then
      hl.dispatch(hl.dsp.window.tag({ tag = "-" .. unseen, window = window }))
    end
  end
  -- The window that a browser takes links to, as far as Hyprland can tell: of a program's windows the one that opened
  -- last or, since then, had the focus. At the first focus of an unseen one it is none, as browsers differ. The agent's
  -- next page goes there without anyone's focus if that is its own.
  local latest = "skyarch-latest"
  local function is_latest(window)
    local sure = not tagged(window, unseen) or tagged(window, latest)
    for _, other in ipairs(window and window.workspace and hl.get_windows() or {}) do
      if other.pid == window.pid then
        local has = tagged(other, latest)
        local should = sure and other.address == window.address
        if has ~= should then
          hl.dispatch(hl.dsp.window.tag({ tag = (should and "+" or "-") .. latest, window = other }))
        end
      end
    end
  end
  hl.on("window.active", is_latest)
  hl.on("window.open", is_latest)
  hl.on("window.active", function(window)
    local address = window and window.address
    if front and front ~= address then
      for _, other in ipairs(hl.get_windows()) do
        if other.address == front then seen(other) end
      end
    end
    front = address
  end)
  hl.on("window.open", function(window)
    local address = window.address
    young[address] = true
    -- A closed window's address is given again.
    if front == address then front = nil end
    hl.dispatch(hl.dsp.window.tag({ tag = "+" .. unseen, window = window }))
    later(YOUNG, function()
      young[address] = nil
      local active = hl.get_active_window()
      if active and active.address == address then
        seen(active)
      end
    end)
  end)
  hl.on("window.open", function(window)
    for _, one in ipairs({ table.unpack(awaited) }) do
      if its(one, window) then
        if not one.starts then
          finish(one)
        elseif not one.opened then
          one.opened = window.pid
          -- For a while each window of this class is taken for it; then only those of the same process.
          later(FIRST, function()
            one.came = true
            follow()
          end)
          later(MORE, function() finish(one) end)
        elseif one.came and one.opened == window.pid and window.workspace.addressable_name ~= one.workspace then
          hl.dispatch(hl.dsp.window.move({ workspace = one.workspace, follow = false, window = window }))
        end
        one.opened = one.opened or true
      end
    end
  end)
  hl.on("window.urgent", function(window)
    for _, one in ipairs(awaited) do
      if one.bring and not one.starts and its(one, window) then
        -- A new window of it may be on its way all the same.
        local address = window.address
        later(ASKED, function()
          if not one.over and not one.opened then
            bring(one, address)
          end
        end)
      end
    end
  end)

  -- In Hyprland's example config this key logs out.
  hl.unbind("SUPER + M")
  local function hide_active()
    local window = hl.get_active_window()
    if window and window.workspace and window.workspace.special then
      -- Of what slides in over the others (Super + S) all goes away again.
      local name = window.workspace.addressable_name:gsub("^special:", "")
      hl.dispatch(hl.dsp.workspace.toggle_special(name))
    else
      hide(window)
    end
  end
  M.bind("hide", {
    group = "windows", description = "Hide the window; its icon in the bar brings it back",
    keys = "SUPER + M, SUPER + H", run = hide_active,
  })

  -- Super + V lets a window float or tiles it, and the application's next windows open as the person chose last, also
  -- after they signed out: a rule for each class that floats, in ~/.local/state/skyarch/floating with the size that its window
  -- had last (0x0: none yet, so the application's own):
  --
  --   900x640 org.gnome.Calculator
  --
  -- To tile again forgets it. Only this key is a choice: not a drag, nor what the agent or a program does. Windows that
  -- float by themselves (dialogs, one with a fixed size, those of other rules) are neither remembered nor changed.
  local state = os.getenv("XDG_STATE_HOME")
  if not state or state:sub(1, 1) ~= "/" then
    state = (os.getenv("HOME") or "") .. "/.local/state"
  end
  local floating, floats, itself, afloat = {}, {}, "skyarch-floats-itself", "skyarch-afloat"
  local WIDEST, HIGHEST = 0.9, 0.85 -- of the screen, so that all of it is seen, with the bar
  local given = {} -- by address: the size a window came to float with, which isn't the person's
  local function size_of(window)
    return ("%dx%d"):format(window.size.x, window.size.y)
  end
  -- Moves a window no further than it takes to have all of it in the room under the bar. One that is larger than that
  -- shows its top left, where its title is.
  local EDGE = 10 -- as gaps_out
  local function keep_on_screen(window, monitor)
    local width, height = monitor.width / monitor.scale, monitor.height / monitor.scale
    if monitor.transform % 2 == 1 then width, height = height, width end -- turned on its side
    local bars, at, size = monitor.reserved, window.at, window.size
    local function within(from, length, first, last)
      return math.floor(math.max(math.min(from, last - EDGE - length), first + EDGE))
    end
    local x = within(at.x, size.x, monitor.x + bars.left, monitor.x + width - bars.right)
    local y = within(at.y, size.y, monitor.y + bars.top, monitor.y + height - bars.bottom)
    if x ~= at.x or y ~= at.y then hl.dispatch(hl.dsp.window.move({ x = x, y = y, window = window })) end
  end
  -- Takes `window` out of the layout, all of it on the screen, or puts it back in. Super + V and the agent do it so.
  local function let_float(window, on)
    if window.floating == on then return end
    hl.dispatch(hl.dsp.window.float({ action = on and "enable" or "disable", window = window }))
    local monitor = window.monitor
    if not window.floating or not monitor then return end
    -- Hyprland gives a tile that never floated a little more than its room, so one alone would leave the screen.
    local width = math.min(window.size.x, math.floor(monitor.width / monitor.scale * WIDEST))
    local height = math.min(window.size.y, math.floor(monitor.height / monitor.scale * HIGHEST))
    if width < window.size.x or height < window.size.y then
      hl.dispatch(hl.dsp.window.resize({ x = width, y = height, window = window }))
      hl.dispatch(hl.dsp.window.center({ window = window }))
    end
    -- And it puts it around the middle of its tile, so beside an edge a part of it would be off the screen.
    keep_on_screen(window, monitor)
  end
  local function floats_now(class)
    local size = floating[class]
    if not size then
      for _, rule in ipairs(floats[class] or {}) do rule:set_enabled(false) end
      return
    end
    local width, height = size:match("^(%d+)x(%d+)$")
    if width == "0" then width, height = "window_w", "window_h" end
    local these = "^" .. regex_escape(class) .. "$"
    floats[class] = {
      -- By then it is known whether the window floats by itself, which one of the same class may.
      hl.window_rule({
        name = "skyarch-floats " .. class,
        match = { class = these, float = false },
        float = true,
        center = true,
        size = { ("min(%s,monitor_w*%s)"):format(width, WIDEST), ("min(%s,monitor_h*%s)"):format(height, HIGHEST) },
      }),
      hl.window_rule({
        name = "skyarch-afloat " .. class,
        match = { class = these, float = true },
        tag = "+" .. afloat,
      }),
    }
  end
  local function remember(class, size)
    if floating[class] == size then return end
    floating[class] = size
    floats_now(class)
    local lines = {}
    for name, its_size in pairs(floating) do
      lines[#lines + 1] = its_size .. " " .. name .. "\n"
    end
    table.sort(lines)
    -- Whole or not at all. If it can't be written it holds until they sign out.
    local path = state .. "/skyarch/floating"
    local file = io.open(path .. ".new", "w")
    if file then
      local written = file:write(table.concat(lines))
      if file:close() and written then os.rename(path .. ".new", path) end
    end
  end
  local kept = io.open(state .. "/skyarch/floating", "r")
  if kept then
    for line in (kept:read(65536) or ""):gmatch("[^\n]+") do
      local size, class = line:match("^(%d%d?%d?%d?%d?x%d%d?%d?%d?%d?) ([^%c]+)$")
      if class then
        floating[class] = size
        floats_now(class)
      end
    end
    kept:close()
  end
  hl.on("window.open_early", function(window)
    -- Later the mark is on all that float. Without a choice for the class nothing of ours made it float.
    if window.floating and (tagged(window, afloat .. "*") or not floating[window.initial_class]) then
      hl.dispatch(hl.dsp.window.tag({ tag = "+" .. itself, window = window }))
    end
  end)
  hl.on("window.open", function(window)
    if window.floating then given[window.address] = size_of(window) end
  end)
  hl.on("window.close", function(window)
    local class, size = window.initial_class, given[window.address]
    given[window.address] = nil
    if size and window.floating and window.fullscreen == 0 and floating[class] and not tagged(window, itself)
      and size ~= size_of(window) then
      remember(class, size_of(window))
    end
  end)
  hl.unbind("SUPER + V")
  M.bind("float", {
    group = "windows", description = "Let the window float, or tile it", keys = "SUPER + V",
    run = function()
      local window = hl.get_active_window()
      if not window then return end
      local before = window.floating
      let_float(window, not before)
      local class = window.initial_class or ""
      -- The shell's windows share a class, and each of them has its way.
      if window.floating == before or tagged(window, itself) or class == "" or class:find("%c")
        or class == "ai.skyarch.Shell" then
        return
      end
      given[window.address] = window.floating and size_of(window) or nil
      remember(class, window.floating and (floating[class] or "0x0") or nil)
    end,
  })

  -- Super + F: the window alone in all of the room under the bar, and again as it was with the others.
  M.bind("maximize", {
    group = "windows", description = "Maximize the window, or put it back beside the others",
    keys = "SUPER + F", run = hl.dsp.window.fullscreen({ mode = "maximized", action = "toggle" }),
  })

  -- What the agent does to windows (skyarch-hypr's arrange.rs), on any workspace, shown or not: the same as the keys, but
  -- for the windows it names, and set instead of toggled. Neither the pointer nor the focus goes along.
  skyarch_windows = {}
  local function find(address)
    return hl.get_window("address:" .. address) or error("no window " .. address .. " is open", 0)
  end
  -- Runs `f` with these options, and puts back those that were set, whatever happens.
  local function with(options, f)
    local before = {}
    for name in pairs(options) do before[name] = hl.get_config(name) end
    hl.config(options)
    local ok, result = pcall(f)
    hl.config(before)
    if not ok then error(result, 0) end
    return result
  end
  local function quietly(f)
    with({ ["cursor.no_warps"] = true, ["binds.window_direction_monitor_fallback"] = false }, function()
      local monitor = hl.get_active_monitor()
      local ok, why = pcall(f)
      -- The screen of a window that moves counts as the one in use from then on. Where the pointer is on another, empty one, the
      -- keyboard is still in a window here, and to go back there would take it from that.
      local now, front = hl.get_active_monitor(), hl.get_active_window()
      local elsewhere = front and front.monitor and monitor and front.monitor.name ~= monitor.name
      if monitor and now and now.name ~= monitor.name and not elsewhere then
        hl.dispatch(hl.dsp.focus({ monitor = monitor.name }))
      end
      if not ok then error(why, 0) end
    end)
  end
  -- `level` as Hyprland counts: 1 is maximized, 2 is the full screen of the program's own (F11), over the bar too, 0 neither.
  function skyarch_windows.maximize(address, level)
    local window, on = find(address), level > 0
    if window.fullscreen == level then return end
    quietly(function()
      local front = hl.get_active_window()
      -- Only what it has can be taken from it: "maximized" leaves a full screen of the program's own as it is.
      if window.fullscreen > 0 then
        local mode = window.fullscreen == 1 and "maximized" or "fullscreen"
        hl.dispatch(hl.dsp.window.fullscreen({ mode = mode, action = "unset", window = window }))
      end
      if on then
        local mode = level == 1 and "maximized" or "fullscreen"
        hl.dispatch(hl.dsp.window.fullscreen({ mode = mode, action = "set", window = window }))
      end
      -- The one with the focus is behind it now, and nobody could see what is typed there.
      if on and front and front.address ~= window.address and front.workspace and window.workspace
        and front.workspace.id == window.workspace.id and not front.floating then
        hl.dispatch(hl.dsp.focus({ window = window }))
      end
    end)
  end
  function skyarch_windows.float(address, on)
    local window = find(address)
    quietly(function() let_float(window, on) end)
  end
  -- A floating window's place.
  function skyarch_windows.place(address, x, y, width, height)
    local window = find(address)
    quietly(function()
      hl.dispatch(hl.dsp.window.resize({ x = width, y = height, window = window }))
      hl.dispatch(hl.dsp.window.move({ x = x, y = y, window = window }))
    end)
  end
  function skyarch_windows.hide(address)
    local window = find(address)
    quietly(function() hide(window) end)
  end
  -- To a workspace, by its number; a hidden window is shown there again.
  function skyarch_windows.move(address, workspace)
    local window = find(address)
    quietly(function()
      hl.dispatch(hl.dsp.window.move({ workspace = tostring(workspace), follow = false, window = window }))
      for _, tag in ipairs(window.tags) do
        if tag == pinned then
          hl.dispatch(hl.dsp.window.tag({ tag = "-" .. pinned, window = window }))
          hl.dispatch(hl.dsp.window.pin({ action = "on", window = window }))
        end
      end
    end)
  end
  -- Two tiles change places.
  function skyarch_windows.swap(address, other)
    local window, with_it = find(address), find(other)
    quietly(function()
      local front = hl.get_active_window()
      hl.dispatch(hl.dsp.window.swap({ target = "address:" .. with_it.address, window = window }))
      if front and window.workspace.id ~= with_it.workspace.id then
        -- The focus stays on the workspace where it was.
        local came = front.address == window.address and with_it or front.address == with_it.address and window
        if came then hl.dispatch(hl.dsp.focus({ window = came })) end
      end
    end)
  end

  -- Tiles the windows of a workspace as `tree` says: an address, or { "row" or "column", share of the first, first, second }.
  -- All tiles of the workspace are in it, and nothing there is maximized.
  --
  -- Hyprland's own commands for its layout only reach the window with the focus on the workspace in sight. But a window that is
  -- put back into the layout goes beside the one with the focus there, or the one closest to the pointer, and from there it
  -- moves to the tile next to it by a direction, both on any workspace. Which way a tile is divided, for whom and
  -- how, are options. So all but the first leave the layout, and come back one by one, each walking to the tile that it is to
  -- share. Every step is looked at, as Hyprland says at once where windows will be, and all of it is one picture on the screen.
  local function box(window)
    return { l = window.at.x, t = window.at.y, r = window.at.x + window.size.x, b = window.at.y + window.size.y }
  end
  local function same(a, b)
    return math.abs(a.l - b.l) < 3 and math.abs(a.t - b.t) < 3 and math.abs(a.r - b.r) < 3 and math.abs(a.b - b.b) < 3
  end
  -- The next tile takes `share` of the one it goes to, side by side with it in a "row", as its first or second. One more
  -- than three times as wide as high is always divided into a row, except by `smart`: then above or below, as it came.
  local WIDE = 2.95
  local function divides(axis, share, first, smart)
    hl.config({
      ["dwindle.split_width_multiplier"] = axis == "row" and 0.11 or 2.99,
      ["dwindle.default_split_ratio"] = math.max(0.11, math.min(1.89, 2 * (1 - share))),
      ["dwindle.force_split"] = first and 1 or 2,
      ["dwindle.smart_split"] = smart or false,
    })
  end
  local OPPOSITE = { left = "right", right = "left", up = "down", down = "up" }
  local LEVEL = { left = true, right = true }
  -- Whether `b` is next to `a`: the direction, and from where to where along that side, from 0 to 1.
  local GAP = 60
  local function beside(a, b)
    local function along(from, to, other_from, other_to)
      local first, last = math.max(from, other_from), math.min(to, other_to)
      if last - first > 40 then return (first - from) / (to - from), (last - from) / (to - from) end
    end
    local first, last = along(a.t, a.b, b.t, b.b)
    if first and b.l >= a.r - 3 and b.l - a.r < GAP then return "right", first, last end
    if first and a.l >= b.r - 3 and a.l - b.r < GAP then return "left", first, last end
    first, last = along(a.l, a.r, b.l, b.r)
    if first and b.t >= a.b - 3 and b.t - a.b < GAP then return "down", first, last end
    if first and a.t >= b.b - 3 and a.t - b.b < GAP then return "up", first, last end
  end
  -- How a tile that came into another by the direction `came` stands there to leave it for `there`.
  local function stand(here, came, there)
    local side, from, to = beside(here, there)
    if not side then return nil end
    local wide = here.r - here.l > WIDE * (here.b - here.t)
    if LEVEL[side] and wide and (not came or LEVEL[came]) then
      -- It has all of the height, so it leaves in the middle of that.
      if from > 0.45 or to < 0.55 then return nil end
      return { side = side, axis = "row", first = side == "left", share = 0.5 }
    end
    local middle = (from + to) / 2
    local first = middle <= 0.5
    local share = math.max(0.06, math.min(0.94, 2 * (first and middle or 1 - middle)))
    return { side = side, axis = LEVEL[side] and "column" or "row", first = first, share = share, smart = LEVEL[side] and wide }
  end
  -- The tiles to go through from one to another, each with how to stand there; the last as the second along `axis`.
  local function way(boxes, from, to, axis, share)
    local wide = boxes[to].r - boxes[to].l > WIDE * (boxes[to].b - boxes[to].t)
    local queue, seen = { { at = from } }, {}
    for _, here in ipairs(queue) do
      if here.at == to and (axis == "row" or not wide or here.came and not LEVEL[here.came]) then
        local path = { { at = to, axis = axis, first = false, share = share, smart = axis == "column" and wide } }
        while here.before do
          here.stands.at = here.before.at
          table.insert(path, 1, here.stands)
          here = here.before
        end
        return path
      end
      for there, its in pairs(boxes) do
        local stands = there ~= here.at and stand(boxes[here.at], here.came, its)
        if stands and not seen[there .. stands.side] then
          seen[there .. stands.side] = true
          queue[#queue + 1] = { at = there, came = stands.side, before = here, stands = stands }
        end
      end
    end
  end
  -- Puts the floating `new` beside the tile `at`, as the second of the two.
  local function join(new, at, axis, share, tiled)
    local boxes = {}
    for _, window in ipairs(tiled) do boxes[window.address] = box(window) end
    local function tile(how)
      divides(how.axis, how.share, how.first)
      hl.dispatch(hl.dsp.window.float({ action = "disable", window = new }))
      if new.floating then error(new.address .. " can't be tiled", 0) end
    end
    -- Whose tile it took a part of.
    local function host()
      for _, window in ipairs(tiled) do
        if not same(box(window), boxes[window.address]) then return window end
      end
    end
    tile({ axis = axis, share = share, first = false })
    local here = host()
    if not here then error("Hyprland didn't make room for " .. new.address, 0) end
    local path = way(boxes, here.address, at.address, axis, share)
    if not path then error("no way to " .. at.address, 0) end
    if #path == 1 then return end
    hl.dispatch(hl.dsp.window.float({ action = "enable", window = new }))
    tile(path[1])
    for i = 2, #path do
      local stands = path[i]
      divides(stands.axis, stands.share, stands.first, stands.smart)
      hl.dispatch(hl.dsp.window.move({ direction = path[i - 1].side, window = new }))
      here = host()
      if not here or here.address ~= stands.at then error(new.address .. " didn't come to " .. stands.at, 0) end
      -- It came in at the side it was nearer to.
      local mine, its = box(new), box(here)
      local first = mine.l < its.l - 3
      if stands.axis == "column" then first = mine.t < its.t - 3 end
      if first ~= stands.first then
        local back = stands.axis == "row" and "left" or "up"
        hl.dispatch(hl.dsp.window.move({ direction = stands.first and back or OPPOSITE[back], window = new }))
      end
    end
  end
  function skyarch_windows.arrange(tree)
    local function first_of(node)
      return type(node) == "string" and node or first_of(node[3])
    end
    local windows = {}
    local function each(node)
      if type(node) == "string" then
        windows[#windows + 1] = find(node)
      else
        each(node[3])
        each(node[4])
      end
    end
    each(tree)
    local tiled = { windows[1] }
    local function build(node)
      if type(node) == "string" then return end
      local new = find(first_of(node[4]))
      join(new, find(first_of(node[3])), node[1], 1 - node[2], tiled)
      tiled[#tiled + 1] = new
      build(node[3])
      build(node[4])
    end
    local options = { ["dwindle.use_active_for_splits"] = true, ["dwindle.split_bias"] = 1 }
    for _, name in ipairs({ "smart_split", "split_width_multiplier", "default_split_ratio", "force_split" }) do
      options["dwindle." .. name] = hl.get_config("dwindle." .. name)
    end
    quietly(function()
      with(options, function()
        for i, window in ipairs(windows) do
          if i > 1 and not window.floating then
            hl.dispatch(hl.dsp.window.float({ action = "enable", window = window }))
          end
        end
        if windows[1].floating then
          hl.dispatch(hl.dsp.window.float({ action = "disable", window = windows[1] }))
        end
        local ok, why = pcall(build, tree)
        if not ok then
          -- All are in the layout again, if not in their places.
          for _, window in ipairs(windows) do
            if window.floating then hl.dispatch(hl.dsp.window.float({ action = "disable", window = window })) end
          end
          error(why, 0)
        end
      end)
    end)
  end

  -- Closing a window (Super + W, and Close in the shell's menus) takes it out of sight at once, and only after WAIT is it
  -- asked to close: until then Super + Shift + W brings it back as it was. Then the application may have a question of its
  -- own (what isn't saved), or stay for another reason: the window comes back to its place by itself, and nothing is ever
  -- killed. Meanwhile it is on a special workspace of its own, as a hidden one is, named closing-3-…: no bar has it, and
  -- should this file be read again it comes back too. The shell is told by events, and says what happened (closing.rs).
  -- What is known to have something open is asked in its place, at once; and a window that only the pointer chose, or a
  -- terminal where a command runs, closes when the keys are pressed again.
  local practice = "skyarch-practice" -- the tag of the windows of the shell's tour of the shortcuts
  local lit = "3b82f6" -- the accent, as the shell says it (skyarch_drop_preview)
  do
    local WAIT = 20000 -- how long a closed window waits
    local TRIED = 600000 -- and one to practise on
    local ANSWERS = 2000 -- one that is there for longer after it was asked to close stays
    local SURE = 4000 -- within that the keys are pressed again
    local LOOK = 250 -- the longest the shell may take to say what runs in a window
    local LATER = 60000 -- how long one that asked something is asked in its place
    local KEPT = 10 -- as many closed windows can be opened again
    local dialog = "skyarch-dialog"
    local closed, waiting = {}, {} -- all in the order they were closed; and those still there, by address
    local reopening = {}
    local sure, looking, asked = {}, {}, {} -- by address

    local function tell(...)
      hl.dispatch(hl.dsp.event("skyarch-close " .. (table.concat({ ... }, "\t"):gsub("[\r\n]", " "))))
    end
    local function closing_from(workspace)
      return workspace and workspace.addressable_name:match("^special:closing%-(%d+)%-")
    end
    local function forget(entry)
      if waiting[entry.address] == entry then waiting[entry.address] = nil end
      for at, other in ipairs(closed) do
        if other == entry then return table.remove(closed, at) end
      end
    end
    local function keep(entry)
      closed[#closed + 1] = entry
      local gone = 0
      for at = #closed, 1, -1 do
        gone = gone + (closed[at].gone and 1 or 0)
        if closed[at].gone and gone > KEPT then table.remove(closed, at) end
      end
    end

    -- The tiles of a workspace, by address; of a group the one that is seen.
    local function tiles(name)
      local all = {}
      for _, window in ipairs(hl.get_windows()) do
        if window.mapped and not window.floating and not window.hidden and window.workspace
          and window.workspace.addressable_name == name then
          all[window.address] = box(window)
        end
      end
      return all
    end
    local function around(boxes)
      local all
      for _, one in pairs(boxes) do
        all = all and { l = math.min(all.l, one.l), t = math.min(all.t, one.t), r = math.max(all.r, one.r), b = math.max(all.b, one.b) }
          or { l = one.l, t = one.t, r = one.r, b = one.b }
      end
      return all
    end
    local function border()
      return hl.get_config("general.border_size") or 0
    end
    -- Beside which tiles one was, as those took its room when it went: `share` is that of the first of the two.
    local function beside_which(mine, before, after)
      local took = {}
      for address, its in pairs(after) do
        if before[address] and not same(its, before[address]) then took[address] = before[address] end
      end
      local other, all = around(took), around(after)
      if not other then return nil end
      local both = around({ mine, other })
      local row = other.l >= mine.r - 3 or mine.l >= other.r - 3
      local from, to = row and "l" or "t", row and "r" or "b"
      local first = mine[from] < other[from]
      local one, two = first and mine or other, first and other or mine
      -- Half of the gap belongs to each; at the edge of all there is but the border.
      local cut, gap = (one[to] + two[from]) / 2, (two[from] - one[to]) / 2
      local starts = both[from] - (both[from] - all[from] > 3 and gap or border())
      local ends = both[to] + (all[to] - both[to] > 3 and gap or border())
      local addresses = {}
      for address in pairs(took) do addresses[#addresses + 1] = address end
      return { axis = row and "row" or "column", first = first, share = (cut - starts) / (ends - starts), tiles = addresses }
    end
    -- The layout that these boxes show in the room that `starts` is, for skyarch_windows.arrange. A box may stand for
    -- several tiles, whose `tree` it says for its room.
    local function tree_of(boxes, starts)
      if #boxes == 1 then return boxes[1].tree and boxes[1].tree(starts) or boxes[1].address end
      for axis, side in pairs({ row = { "l", "r" }, column = { "t", "b" } }) do
        local from, to = side[1], side[2]
        table.sort(boxes, function(a, b) return a.box[from] < b.box[from] end)
        local ends = boxes[1].box[to]
        for at = 2, #boxes do
          if boxes[at].box[from] >= ends - 3 then
            local cut = (ends + boxes[at].box[from]) / 2
            local one, two = { table.unpack(boxes, 1, at - 1) }, { table.unpack(boxes, at) }
            local left, right = {}, {}
            for name, value in pairs(starts) do left[name], right[name] = value, value end
            left[to], right[from] = cut, cut
            local share = (cut - starts[from]) / (starts[to] - starts[from])
            return { axis, share, tree_of(one, left), tree_of(two, right) }
          end
          ends = math.max(ends, boxes[at].box[to])
        end
      end
      error("no layout has these windows", 0)
    end
    -- The present layout, with the tile `address` beside those that `beside` names.
    local function tree_with(address, beside, boxes)
      local theirs, count = {}, 0
      for _, other in ipairs(beside.tiles) do
        if boxes[other] then theirs[other], count = boxes[other], count + 1 end
      end
      if count == 0 then return nil end
      local room = around(theirs)
      for other, its in pairs(boxes) do
        if not theirs[other] and its.l < room.r - 3 and its.r > room.l + 3 and its.t < room.b - 3 and its.b > room.t + 3 then
          -- They aren't together any more: beside the largest of them, then.
          local size = 0
          for one, its_box in pairs(theirs) do
            local area = (its_box.r - its_box.l) * (its_box.b - its_box.t)
            if area > size then size, room, theirs = area, its_box, { [one] = its_box } end
          end
          break
        end
      end
      local function list(some, but)
        local all = {}
        for other, its in pairs(some) do
          if not (but and but[other]) then all[#all + 1] = { address = other, box = its } end
        end
        return all
      end
      local share = math.max(0.06, math.min(0.94, beside.share))
      local all = list(boxes, theirs)
      all[#all + 1] = { box = room, tree = function(starts)
        local with_it = tree_of(list(theirs), starts)
        return beside.first and { beside.axis, share, address, with_it } or { beside.axis, share, with_it, address }
      end }
      local whole, edge = around(boxes), border()
      return tree_of(all, { l = whole.l - edge, t = whole.t - edge, r = whole.r + edge, b = whole.b + edge })
    end

    -- Runs `f` while nothing on the workspace is maximized: the tiles behind such a window have no places else.
    local function uncovered(name, f)
      local front, mode
      for _, window in ipairs(hl.get_windows()) do
        if window.workspace and window.workspace.addressable_name == name and window.fullscreen > 0 then
          front, mode = window, window.fullscreen
          hl.dispatch(hl.dsp.window.fullscreen({ mode = mode == 1 and "maximized" or "fullscreen", action = "unset", window = window }))
        end
      end
      f()
      if front and front.workspace and front.workspace.addressable_name == name then
        hl.dispatch(hl.dsp.window.fullscreen({ mode = mode == 1 and "maximized" or "fullscreen", action = "set", window = front }))
      end
    end
    local function screen_of(monitor)
      return monitor and ("%s %d %d %s"):format(monitor.name, monitor.width, monitor.height, monitor.scale)
    end
    -- What there is to know of a window's place, but for the tiles beside it.
    local function place_of(window)
      local workspace = window.workspace
      local place = {
        workspace = hidden_from(workspace) or workspace.addressable_name,
        monitor = window.monitor and window.monitor.name, screen = screen_of(window.monitor),
        floating = window.floating, at = window.at, size = window.size, fullscreen = window.fullscreen, pinned = window.pinned,
      }
      local group = window.group
      for at, member in ipairs(group and group.members or {}) do
        place.group = place.group or {}
        if member.address == window.address then place.index = at else table.insert(place.group, member.address) end
      end
      return place
    end
    local function entry_of(window)
      return { address = window.address, class = window.class, pid = window.pid, place = place_of(window) }
    end

    -- Puts `window` where `entry` was. With `focus` the person goes there; without it they stay in what they do.
    local function put_back(entry, window, focus)
      local place = entry.place
      local name = place.workspace
      local new = not hl.get_workspace(name)
      quietly(function()
        uncovered(name, function()
          if window.floating ~= place.floating then
            hl.dispatch(hl.dsp.window.float({ action = place.floating and "enable" or "disable", window = window }))
          end
          -- What opened for it goes along.
          local with_it = window.workspace
          with_it = closing_from(with_it) and with_it.addressable_name
          hl.dispatch(hl.dsp.window.move({ workspace = name, follow = false, window = window }))
          for _, other in ipairs(with_it and hl.get_windows() or {}) do
            if other.workspace and other.workspace.addressable_name == with_it then
              hl.dispatch(hl.dsp.window.move({ workspace = name, follow = false, window = other }))
              entry.brings = other
            end
          end
          if new and place.monitor and window.monitor and window.monitor.name ~= place.monitor and hl.get_monitor(place.monitor) then
            hl.dispatch(hl.dsp.workspace.move({ workspace = name, monitor = place.monitor }))
          end
          local group
          for _, address in ipairs(place.group or {}) do
            local member = hl.get_window("address:" .. address)
            group = group or member and member.group
          end
          if group and not window.group then
            group:add(window, math.min(place.index, group.size + 1))
          elseif place.floating then
            hl.dispatch(hl.dsp.window.resize({ x = place.size.x, y = place.size.y, window = window }))
            hl.dispatch(hl.dsp.window.move({ x = place.at.x, y = place.at.y, window = window }))
            if window.monitor and screen_of(window.monitor) ~= place.screen then keep_on_screen(window, window.monitor) end
          elseif place.beside and window.workspace.tiled_layout == "dwindle" then
            -- First as the others are without it.
            hl.dispatch(hl.dsp.window.float({ action = "enable", window = window }))
            local boxes = tiles(name)
            local ok, tree = pcall(tree_with, window.address, place.beside, boxes)
            hl.dispatch(hl.dsp.window.float({ action = "disable", window = window }))
            if ok and tree then pcall(skyarch_windows.arrange, tree) end
          end
          -- A dialog is in the middle of the window it is for.
          local other = entry.brings
          entry.brings = nil
          if other and other.floating then
            hl.dispatch(hl.dsp.window.move({ window = other, x = math.floor(window.at.x + (window.size.x - other.size.x) / 2),
              y = math.floor(window.at.y + (window.size.y - other.size.y) / 2) }))
          end
        end)
        if place.fullscreen > 0 then
          hl.dispatch(hl.dsp.window.fullscreen({ mode = place.fullscreen == 1 and "maximized" or "fullscreen", action = "set", window = window }))
        end
        if place.pinned then hl.dispatch(hl.dsp.window.pin({ action = "on", window = window })) end
      end)
      if focus then hl.dispatch(hl.dsp.focus({ window = "address:" .. window.address })) end
    end
    local function there(entry)
      local window = waiting[entry.address] == entry and hl.get_window("address:" .. entry.address)
      return window and window.mapped and window or nil
    end
    -- It is still there, or has something to ask: back it goes, and waits for the person.
    local function comes_back(entry)
      local window = there(entry)
      if not window then return end
      forget(entry)
      asked[entry.address] = true
      later(LATER, function() asked[entry.address] = nil end)
      -- Nobody types anywhere where there is no window.
      local idle = not hl.get_active_window() and present() == entry.place.workspace
      put_back(entry, window, idle)
      tell(idle and "back" or "asks", entry.address)
    end
    local function ask(entry)
      local window = there(entry)
      if not window or entry.asked then return end
      entry.asked = true
      -- Its question comes up beside it, and takes no keys from anybody.
      hl.dispatch(hl.dsp.open_behind({ seconds = 10, window = "address:" .. entry.address }))
      hl.dispatch(hl.dsp.window.close({ window = window }))
      later(ANSWERS, function() comes_back(entry) end)
    end
    local function put_aside(window)
      local entry = entry_of(window)
      local place = entry.place
      entry.aside = ("special:closing-%d-%s"):format(tonumber(place.workspace) or 0, window.stable_id)
      quietly(function()
        if window.pinned then hl.dispatch(hl.dsp.window.pin({ action = "off", window = window })) end
        uncovered(window.workspace.addressable_name, function()
          local from = window.workspace.addressable_name
          if window.group then window.group:remove(window) end
          local before = tiles(from)
          hl.dispatch(hl.dsp.window.move({ workspace = entry.aside, follow = false, window = window }))
          if not place.floating and not place.group and before[entry.address] then
            place.beside = beside_which(before[entry.address], before, tiles(from))
          end
        end)
      end)
      if not closing_from(window.workspace) then return end
      waiting[entry.address] = entry
      keep(entry)
      -- The tour's own wait for as long as somebody may take to try it.
      later(tagged(window, practice .. "*") and TRIED or WAIT, function() ask(entry) end)
      tell("gone", entry.address, entry.class)
    end

    -- Dialogs are answered, and not put aside: the window they are for would wait for them. Nor is what sets skyarch up.
    hl.window_rule({ name = dialog, match = { modal = true }, tag = "+" .. dialog })
    local function is_dialog(window)
      if tagged(window, dialog) or tagged(window, dialog .. "*") or (window.class or "") == ""
        or window.class:match("^xdg%-desktop%-portal")
        or window.class == "ai.skyarch.Shell" and (window.title == "Set up skyarch" or window.title == "Install skyarch") then
        return true
      end
      for _, other in ipairs(tagged(window, itself) and hl.get_windows() or {}) do
        if other.pid == window.pid and other.address ~= window.address then return true end
      end
      return false
    end
    -- Many applications mark a file that isn't saved so, before or after its name. Where it means something else, the
    -- window is only asked at once, as its own close button would.
    local function is_marked(title)
      for part in (title:gsub(" [-|] ", "\0"):gsub(" — ", "\0"):gsub(" – ", "\0") .. "\0"):gmatch("(%Z*)%z") do
        local name = part:match("^%s*(.-)%s*$")
        for _, mark in ipairs({ "*", "•", "●" }) do
          if #name > #mark and (name:sub(1, #mark) == mark or name:sub(-#mark) == mark) then return true end
        end
      end
      return false
    end

    -- Shows which window is meant: only the one with the focus is drawn so.
    local lights = 0
    local function light()
      lights = lights + 1
      local turn = lights
      hl.config({ decoration = { glow = { enabled = true, range = 14, render_power = 2, color = "rgba(" .. lit .. "e6)", color_inactive = "rgba(00000000)" } } })
      later(1200, function()
        if turn == lights then hl.config({ decoration = { glow = { enabled = false } } }) end
      end)
    end

    -- `why` is what the shell found: "runs", with the program that does in the terminal, or "hears" the microphone, as
    -- in a call. `keys` says that the person pressed them, and `hovers` that only the pointer chose the window.
    local function decide(window, look, why, name)
      local address = window.address
      if not look.sure and (why ~= "" or look.hovers) then
        local mine = { why = why }
        sure[address] = mine
        -- In a menu it takes longer.
        later(look.keys and SURE or 2 * SURE, function() if sure[address] == mine then sure[address] = nil end end)
        local active = hl.get_active_window()
        if active and active.address == address then light() end
        tell("sure", address, window.class, look.keys and "keys" or "", why, name)
      elseif why == "hears" or asked[address] or is_marked(window.title or "") then
        hl.dispatch(hl.dsp.window.close({ window = window }))
      else
        put_aside(window)
      end
    end
    local function close(window, look)
      local address = window and window.address
      if not address or not window.workspace or waiting[address] then return end
      if is_dialog(window) then
        hl.dispatch(hl.dsp.window.close({ window = window }))
      elseif sure[address] then
        local why = sure[address].why
        sure[address] = nil
        decide(window, { sure = true }, why, "")
      elseif not looking[address] then
        looking[address] = look
        tell("look", address, tostring(window.pid))
        later(LOOK, function() if looking[address] == look then skyarch_close_known(address, "", "") end end)
      end
    end
    -- The shell's answer to "look".
    function skyarch_close_known(address, why, name)
      local look, window = looking[address], hl.get_window("address:" .. address)
      looking[address] = nil
      if look and window and window.mapped and window.workspace then decide(window, look, why, name) end
    end
    -- For the shell's menus: skyarch_close("0x…").
    function skyarch_close(address)
      close(hl.get_window("address:" .. address), {})
    end
    -- All are there again: before the session ends every window is asked, and this file may be read again.
    function skyarch_close_none()
      for _, entry in ipairs({ table.unpack(closed) }) do
        local window = there(entry)
        if window then
          forget(entry)
          put_back(entry, window, false)
          tell("back", entry.address)
        end
      end
    end

    -- Whether only the pointer brought the focus to the window. A click, the wheel or a key in it makes it meant. That
    -- Hyprland looks again what is under a pointer that rests, as windows move, isn't the person's doing either way.
    local hovered, last, rested, super
    hl.on("window.active", function(window, reason)
      if not window then return end
      local at = hl.get_cursor_pos()
      local moved = not (at and rested) or math.abs(at.x - rested.x) + math.abs(at.y - rested.y) > 2
      rested = at
      hovered = reason == 1 and (moved or window.address == last) and window.address or nil
      last = hovered
    end)
    local HOLDS = { [37] = true, [50] = true, [62] = true, [64] = true, [66] = true, [92] = true, [105] = true, [108] = true }
    hl.on("input.keyboard.key", function(code, _, state)
      if code == 133 or code == 134 then
        super = state == 1
      elseif hovered and state == 1 and not super and code < 120 and not HOLDS[code] then
        for _, layer in ipairs(hl.get_layers()) do
          if layer.mapped and layer.keyboard_interactivity == 1 then return end
        end
        hovered, last = nil, nil
      end
    end)
    for _, what in ipairs({ "mouse:272", "mouse:273", "mouse:274", "mouse_up", "mouse_down", "mouse_left", "mouse_right" }) do
      listening[#listening + 1] = hl.bind(what, function()
        if hovered and not on_layer() then hovered, last = nil, nil end
      end, { non_consuming = true, ignore_mods = true, submap_universal = true, device = { inclusive = false, list = agent } })
    end

    -- Also what the application or the agent closed can be opened again.
    hl.on("window.close", function(window)
      local address = window.address
      sure[address], looking[address], asked[address] = nil, nil, nil
      local entry = waiting[address]
      if entry then
        waiting[address], entry.gone = nil, true
        tell("closed", address)
      elseif window.workspace and not is_dialog(window) and window.class ~= "ai.skyarch.Shell" then
        entry = entry_of(window)
        entry.gone = true
        keep(entry)
        local before = tiles(window.workspace.addressable_name)
        if not entry.place.floating and before[address] then
          later(50, function() entry.place.beside = beside_which(before[address], before, tiles(entry.place.workspace)) end)
        end
      end
      -- The shell's own have no application to start.
      if entry and entry.class == "ai.skyarch.Shell" then forget(entry) end
    end)
    hl.on("window.open", function(window)
      for _, entry in pairs(waiting) do
        if window.workspace and window.workspace.addressable_name == entry.aside
          or entry.asked and window.pid == entry.pid and is_dialog(window) then
          comes_back(entry)
          return
        end
      end
      for at, entry in ipairs(reopening) do
        if (window.class or ""):lower() == entry.class:lower() and not is_dialog(window) then
          table.remove(reopening, at)
          -- It is the same one for those that were beside it.
          for _, other in ipairs(closed) do
            for _, list in ipairs({ other.place.group or {}, other.place.beside and other.place.beside.tiles or {} }) do
              for i, address in ipairs(list) do
                if address == entry.address then list[i] = window.address end
              end
            end
          end
          return put_back(entry, window, present() == entry.place.workspace)
        end
      end
    end)
    -- Whatever focuses one that waits brings it back, as a hidden one; and an application started again its window.
    hl.on("workspace.special_active", function(workspace)
      for _, entry in pairs(closing_from(workspace) and waiting or {}) do
        local window = entry.aside == workspace.addressable_name and there(entry)
        if window then
          forget(entry)
          hl.dispatch(hl.dsp.window.move({ workspace = entry.place.workspace, window = window }))
          put_back(entry, window, true)
          tell("back", entry.address)
          return
        end
      end
    end)
    hl.on("window.move_to_workspace", function(window, workspace)
      local entry = window and waiting[window.address]
      if entry and workspace and workspace.addressable_name ~= entry.aside and window.workspace then
        forget(entry)
        tell("back", entry.address)
      end
    end)

    local function reopen()
      while closed[1] do
        local entry = table.remove(closed)
        local window = there(entry)
        if window then
          waiting[entry.address] = nil
          put_back(entry, window, true)
          return tell("back", entry.address)
        elseif entry.gone then
          hl.dispatch(hl.dsp.focus({ workspace = entry.place.workspace }))
          reopening[#reopening + 1] = entry
          later(AWAITED, function()
            for at, other in ipairs(reopening) do
              if other == entry then return table.remove(reopening, at) end
            end
          end)
          return tell("reopen", entry.class)
        end
      end
      tell("none")
    end
    M.bind("reopen", {
      group = "windows", description = "Reopen the closed window", keys = "SUPER + SHIFT + W", run = reopen,
    })
    -- Whatever keys it has here, or on this kind of machine.
    local shortcut = shortcuts.close
    if shortcut then
      shortcut.acts[shortcut.main].run = function()
        local window = hl.get_active_window()
        close(window, { keys = true, hovers = window and window.address == hovered })
      end
      rebind(shortcut, { table.unpack(shortcut.now) })
    end

    hl.on("config.unload", skyarch_close_none)
    -- Should that have failed, none is lost: they go where their workspace's name says.
    for _, window in ipairs(hl.get_windows()) do
      local from = closing_from(window.workspace)
      if from then
        local to = from ~= "0" and from or hl.get_active_workspace().addressable_name
        hl.dispatch(hl.dsp.window.move({ workspace = to, follow = false, window = window }))
      end
    end
  end

  -- Super + A, or Super alone, tapped, opens and closes the Apps menu in the bar (the running shell's toggle-apps
  -- action): the pinned apps, and a search of all installed apps.
  M.bind("apps", {
    group = "apps", description = "Open the Apps menu", keys = "SUPER + a, SUPER",
    run = hl.dsp.exec_cmd(shell .. " --apps"),
    -- Without a program started for it. The shell looks once more whether it may.
    tap = function() hl.dispatch(hl.dsp.event("skyarch-tap")) end,
  })

  -- Super + B, for the bar, opens and closes the list of what stands at its end (the running shell's
  -- toggle-status action): network, Bluetooth, sound, battery, and the background apps.
  M.bind("status", {
    group = "desktop", description = "Show the status icons and background apps",
    keys = "SUPER + b", run = hl.dsp.exec_cmd(shell .. " --status"),
  })

  -- Super + Shift + B: the same for what the agent's card shows of the models (the shell's toggle-load action), which a pointer
  -- that rests on the card opens.
  M.bind("load", {
    group = "desktop", description = "Show the models, their memory and processor use",
    keys = "SUPER + SHIFT + b", run = hl.dsp.exec_cmd(shell .. " --load"),
  })

  -- Super + Tab opens and closes the map of all workspaces, and so do three fingers on the touchpad:
  -- drawn together it opens, spread it closes, as soon as Hyprland knows the gesture (`start`; a plain
  -- function runs once the fingers are lifted). Hyprland names them the other way round: "pinchout" is
  -- for fingers that come together. They come from a locked screen too: the shell doesn't open it there.
  M.bind("overview", {
    group = "workspaces", description = "Show all workspaces",
    keys = "SUPER + Tab", run = hl.dsp.exec_cmd(shell .. " --overview"),
  })
  for direction, what in pairs({ pinchout = "open", pinchin = "close" }) do
    hl.gesture({
      fingers = 3,
      direction = direction,
      action = {
        start = function()
          other()
          hl.dispatch(hl.dsp.exec_cmd(shell .. " --overview=" .. what))
        end,
      },
    })
  end

  -- Screenshots, as on a Mac but with Ctrl for Command, as Super + Shift and a digit moves the window to that workspace. The
  -- few programs that have these keys too (kitty's panes, number formats in spreadsheets) don't get them. 3 takes the
  -- whole screen, 4 has the user draw an area, 5 opens the bar to choose. The keys are named
  -- by where they are, as a digit needs Shift on some layouts and not on others. The shell is told over Hyprland's
  -- events and not by running it: that is sooner, and it has nothing on the bus that takes a picture. The agent's
  -- keyboard has no bindings anyway (above), and is left out of every shortcut here too.
  for i, shot in ipairs({
    { "screen", "Take a screenshot of the whole screen" },
    { "area", "Take a screenshot of an area or a window" },
    { "menu", "Choose what to take a screenshot of" },
  }) do
    local what, description = table.unpack(shot)
    M.bind("screenshot-" .. what, {
      group = "screenshots", description = description, keys = "CTRL + SHIFT + code:" .. 11 + i,
      run = function()
        hl.dispatch(hl.dsp.event("skyarch-screenshot " .. what))
      end,
    })
  end

  -- The computer's own power button opens the shell's power menu, as keys of the user's do, and Super + Shift + M has it ask whether to log
  -- out. It is told over Hyprland's events, as of a screenshot: nothing on the bus and no command does what the menu does.
  -- logind leaves a short press alone while the shell runs, which holds an inhibitor for it. On a locked computer it
  -- does nothing (no `locked`). Without the shell's bar nobody could ask, and logging out is the way to get it back.
  local function menu()
    hl.dispatch(hl.dsp.event("skyarch-power menu"))
  end
  -- Not among those to change: no other shortcut may have that button, and it needs a place to go.
  listening[#listening + 1] = hl.bind("XF86PowerOff", menu, {
    description = "The computer's power button: open the power menu", device = { inclusive = false, list = agent },
  })
  -- An older configuration logs out with these without asking.
  hl.unbind("SUPER + SHIFT + M")
  M.bind("power-menu", { group = "desktop", description = "Open the power menu", keys = "none", run = menu })
  M.bind("log-out", { group = "desktop", description = "Log out", needed = true, keys = "SUPER + SHIFT + M", run = function()
    for _, layer in ipairs(hl.get_layers() or {}) do
      if layer.namespace == "skyarch-bar" then
        hl.dispatch(hl.dsp.event("skyarch-power log-out"))
        return
      end
    end
    hl.dispatch(hl.dsp.exit())
  end })

  -- After the keys that change how loud or bright it is, the running shell shows for a moment how much that is
  -- now (its show-level action). What changes it is bound by itself: whatever that is, the shell reads what came of it.
  for name, what in pairs({
    ["volume-up"] = { "XF86AudioRaiseVolume", "volume" },
    ["volume-down"] = { "XF86AudioLowerVolume", "volume" },
    ["mute"] = { "XF86AudioMute", "volume" },
    ["mute-microphone"] = { "XF86AudioMicMute", "microphone" },
    ["brightness-up"] = { "XF86MonBrightnessUp", "brightness" },
    ["brightness-down"] = { "XF86MonBrightnessDown", "brightness" },
    ["keyboard-light-up"] = { "XF86KbdBrightnessUp, SHIFT + XF86MonBrightnessUp", "keyboard-light" },
    ["keyboard-light-down"] = { "XF86KbdBrightnessDown, SHIFT + XF86MonBrightnessDown", "keyboard-light" },
  }) do
    also(name, what[1], { run = hl.dsp.exec_cmd(shell .. " --level=" .. what[2]), flags = { repeating = true } })
  end

  -- Super + Y approves the action waiting for approval, Super + N denies it: an answer by hand,
  -- which tier 2 actions need. The agent's keyboard can't trigger these bindings (above).
  M.bind("approve", {
    group = "agent", description = "Approve the agent's waiting action", needed = "answers",
    keys = "SUPER + y", run = hl.dsp.exec_cmd(shell .. " --approve"),
  })
  M.bind("deny", {
    group = "agent", description = "Deny the agent's waiting action", needed = "answers",
    keys = "SUPER + n", run = hl.dsp.exec_cmd(shell .. " --deny"),
  })

  -- Super + R gives the keyboard to the agent's questions, to answer them there. It answers nothing.
  M.bind("question", {
    group = "agent", description = "Answer the agent's questions",
    keys = "SUPER + r", run = hl.dsp.exec_cmd(shell .. " --question"),
  })

  -- Super + L locks. As the kill switch, it doesn't need any of skyarch's programs. It starts the lock
  -- screen anew: one that hangs since the right password would keep a `start` from doing anything. But
  -- on a locked computer it only starts it should it be gone, as `restart` would show the desktop for a
  -- moment, until the new one has drawn its first picture.
  -- Which of the two it is, Hyprland tells: a binding without `locked` isn't run on a locked computer,
  -- and those of one key are run in the order they are made here.
  local open = false
  M.bind("lock", {
    group = "desktop", description = "Lock the screen", keys = "SUPER + l",
    before = function() open = true end,
    run = function()
      local how = open and "restart" or "start"
      open = false
      hl.dispatch(hl.dsp.exec_cmd("systemctl --user " .. how .. " skyarch-lock.service"))
    end,
    flags = { locked = true },
  })

  -- A lock screen that crashed may be started again; until then the session stays locked. And a key
  -- or the mouse wakes the screens that skyarch-idle turned off, also if it's gone by then: this works
  -- only for screens turned off by Hyprland's own dispatcher (hl.dsp.dpms).
  hl.config({
    misc = {
      allow_session_lock_restore = true,
      key_press_enables_dpms = true,
      mouse_move_enables_dpms = true,
    },
  })

  -- Glass: what is behind the shell's glass is blurred by Hyprland. GTK asks for it itself (CSS
  -- backdrop-filter becomes an ext-background-effect blur region, which Hyprland prefers to any
  -- layer rule), so this only sets how the blur looks: wide, a little darker, colours kept
  -- vivid, so text on glass stays readable over any wallpaper. A later hl.config in
  -- hyprland.lua can set it otherwise.
  -- Windows match the glass: a light hairline instead of a coloured border (brighter on the
  -- focused window), corners rounded like the shell's sheets, and a soft deep shadow that sets
  -- the focused window off the rest.
  -- The margin around the windows matches the gap between them: Hyprland insets each window by
  -- gaps_in, so two windows are 2 × gaps_in apart, and gaps_out is that much from the edges.
  hl.config({
    general = {
      gaps_in = 5,
      gaps_out = 10,
      border_size = 1,
      col = {
        active_border = "rgba(ffffff40)",
        inactive_border = "rgba(ffffff18)",
      },
    },
    decoration = {
      rounding = 12,
      shadow = {
        enabled = true,
        range = 28,
        render_power = 3,
        offset = "0 8",
        color = "rgba(000000a0)",
        color_inactive = "rgba(00000055)",
      },
      blur = {
        enabled = true,
        size = 12,
        passes = 3,
        noise = 0.015,
        contrast = 1.0,
        brightness = 0.8,
        vibrancy = 0.3,
        popups = true,
      },
    },
  })

  -- When the last display that is on goes, the built-in one comes on, though it was turned off in
  -- the settings, and goes off again when another comes: skyarchd does so too, but the kill switch may
  -- have stopped it. Decided a moment later, since swapping two displays in one go looks for that long
  -- as if none were left. A rule for an output keeps what isn't named here.
  local turned_on, changes = {}, 0
  local function settle(gone)
    local built_in, another = { ["eDP-1"] = true }, false
    for _, monitor in ipairs(hl.get_monitors({ all = true })) do
      local name = monitor.name
      if name:match("^eDP") or name:match("^LVDS") or name:match("^DSI") then
        built_in[name] = true
      end
      -- FALLBACK is the one that Hyprland makes up while there is none; HEADLESS-1 has no picture either.
      if monitor.enabled and name ~= "FALLBACK" and not name:match("^HEADLESS%-") and not turned_on[name] then
        another = true
      end
    end
    if another then
      for name in pairs(turned_on) do
        hl.monitor({ output = name, disabled = true })
      end
      turned_on = {}
      return
    end
    for name in pairs(built_in) do
      if not turned_on[name] then
        hl.monitor({ output = name, disabled = false })
        -- One that was on until it went itself isn't turned off later.
        turned_on[name] = name ~= gone or nil
      end
    end
  end
  local function settle_soon(gone)
    changes = changes + 1
    local change = changes
    hl.timer(function()
      if change == changes then
        settle(gone)
      end
    end, { timeout = 700, type = "oneshot" })
  end
  hl.on("monitor.removed", function(monitor)
    settle_soon(monitor and monitor.name)
  end)
  hl.on("monitor.added", function()
    if next(turned_on) then
      settle_soon()
    end
  end)

  -- What sets skyarch up opens floating, in the middle, at the size it gives itself, instead of as a tile. All of
  -- the shell's windows share its class, and a pinned chat is one that tiles, so these are told by their title too.
  hl.window_rule({
    name = "skyarch-onboarding",
    match = { class = "^ai\\.skyarch\\.Shell$", title = "^(Install|Set up) skyarch$" },
    float = true,
    center = true,
  })

  -- The windows of the shell's tour of the shortcuts, to practise on: tiles, whatever they'd be otherwise.
  hl.window_rule({
    name = practice,
    match = { class = "^ai\\.skyarch\\.Shell$", title = "^Practice window [12]$" },
    tile = true,
    tag = "+" .. practice,
  })

  -- The window in which the folder for a developer agent is picked. The card that asks for it is no window it could belong
  -- to, so Hyprland takes it for one of its own and would tile it.
  hl.window_rule({
    name = "skyarch-folder",
    match = { title = "^The folder your developer agent works in$", class = "^(ai\\.skyarch\\.Shell|xdg-desktop-portal-gtk)$" },
    float = true,
    size = { 900, 600 },
    center = true,
  })

  -- Two fingers move everything about as far. Every app gets the same touchpad events and scales them itself: GTK
  -- by 2.5, Firefox by 4, Chromium by 12. Firefox is taken down to GTK's here, Chromium further, as it felt right by
  -- hand on a Mac; kitty's, which is 1, is raised in kitty.conf. A mouse's wheel is left as it is.
  hl.window_rule({
    name = "skyarch-scroll-chromium",
    match = { class = "^(brave-browser|com\\.brave\\.Browser|chromium|org\\.chromium\\.Chromium|google-chrome)$" },
    scroll_touchpad = 0.1,
  })
  hl.window_rule({
    name = "skyarch-scroll-firefox",
    match = { class = "^(firefox|org\\.mozilla\\.firefox)$" },
    scroll_touchpad = 0.6,
  })

  -- The window that asks for the password is in no picture and no shared screen, whoever takes it:
  -- Hyprland draws a black box there.
  hl.layer_rule({
    name = "skyarch-password",
    match = { namespace = "^skyarch-password$" },
    no_screen_share = true,
  })
  -- The frozen screen that a screenshot is chosen on comes at once and goes at once, or the next one would show it.
  hl.layer_rule({
    name = "skyarch-screenshot",
    match = { namespace = "^skyarch-screenshot(-.*)?$" },
    no_anim = true,
  })
  -- The agent's pointer moves and fades by itself, and is where it says.
  hl.layer_rule({
    name = "skyarch-pointer",
    match = { namespace = "^skyarch-pointer$" },
    no_anim = true,
  })

  -- The wallpaper is the shell's (a sunset under the real night sky, on the background layer).
  -- Under it, and before the shell starts, a plain ground in its dark colour: never Hyprland's
  -- stock wallpapers or logo.
  hl.config({
    misc = {
      disable_hyprland_logo = true,
      force_default_wallpaper = 0,
      background_color = "rgb(09090b)",
    },
  })

  -- Switching workspaces swipes left or right (by workspace number) instead of Hyprland's stock
  -- fade: both workspaces move together, fast at first and easing into place, like a swipe that
  -- lets go. All three leaves are set, because the stock config sets workspacesIn and
  -- workspacesOut themselves and those win over workspaces.
  hl.curve("skyarchSwipe", { type = "bezier", points = { {0.16, 1}, {0.3, 1} } })
  for _, leaf in ipairs({ "workspaces", "workspacesIn", "workspacesOut" }) do
    hl.animation({ leaf = leaf, enabled = true, speed = 4.5, bezier = "skyarchSwipe", style = "slide" })
  end

  -- While a tile is dragged, a see-through box in the accent shows where it would go if it was let go now, and
  -- slides from one place to the next. Hyprland draws it, as it decides where (a patch of hyprland-skyarch; without it
  -- there is none). The shell tells the accent, and whether things slide, by the desktop's own settings: at its start,
  -- as they change, and after this file was read again.
  function skyarch_drop_preview(accent, slides)
    lit = accent
    if hl.get_config("decoration.drop_preview") == nil then
      return
    end
    hl.config({ decoration = { drop_preview = "rgba(" .. accent .. "47)" } })
    hl.animation({ leaf = "dropPreview", enabled = slides, speed = 2, bezier = "skyarchSwipe" })
  end
  skyarch_drop_preview("3b82f6", true)

  -- A new window has the focus, but opens beside the tile in use (dwindle.split_unfocused), where the pointer mostly is. So that
  -- a touch of the mouse doesn't take the focus back at once, the pointer changes it only by going into another window, or
  -- with a click, until the focus has changed once more.
  local rests = false
  hl.on("window.open", function(window)
    if hl.get_config("dwindle.split_unfocused") ~= true or hl.get_config("input.mouse_refocus") ~= true or window.floating then
      return
    end
    local active, pointer = hl.get_active_window(), hl.get_cursor_pos()
    if not active or active.address ~= window.address or not pointer then return end
    local at, size = window.at, window.size
    if pointer.x < at.x or pointer.x >= at.x + size.x or pointer.y < at.y or pointer.y >= at.y + size.y then
      rests = true
      hl.config({ input = { mouse_refocus = false } })
    end
  end)
  hl.on("window.active", function()
    if rests then
      rests = false
      hl.config({ input = { mouse_refocus = true } })
    end
  end)

  -- Super + Ctrl + Left / Right goes to the workspace on the left or right; with Shift as well it takes the focused
  -- window along, and so does Super + Shift + Left / Right. Right of the last workspace is a new, empty one. (Super + Left /
  -- Right move focus between windows in the stock config.)
  local sides = { { "r-1", "left" }, { "r+1", "right" } }
  M.bind("workspace-beside", {
    group = "workspaces", description = "Go to the workspace on the left or right", keys = "SUPER + CTRL + sides",
    each = function(i)
      local to, side = table.unpack(sides[i])
      return hl.dsp.focus({ workspace = to }), "Go to the workspace on the " .. side
    end,
  })
  M.bind("move-beside", {
    group = "workspaces", description = "Move the window to the workspace on the left or right",
    keys = "SUPER + CTRL + SHIFT + sides, SUPER + SHIFT + sides",
    each = function(i)
      local to, side = table.unpack(sides[i])
      return hl.dsp.window.move({ workspace = to }), "Move the window to the workspace on the " .. side
    end,
  })

  -- With Shift held, the three fingers that switch workspaces take the focused window along, the same way round:
  -- to the left is on to the next. It goes as soon as they have come as far as a switch takes (hyprland.lua: a fifth of
  -- 600), once for each time they are put down. Hyprland takes the gesture whose modifiers are held, and no other.
  local came, gone = 0, false
  hl.gesture({
    fingers = 3, direction = "horizontal", mods = "SHIFT",
    action = {
      start = function()
        other()
        came, gone = 0, false
      end,
      update = function(event)
        came = came + event.delta.x
        if gone or math.abs(came) < 120 then return end
        gone = true
        if hl.get_active_window() then hl.dispatch(hl.dsp.window.move({ workspace = came < 0 and "r+1" or "r-1" })) end
      end,
    },
  })

  -- Last, so that the defaults of all are known.
  give_keys()
  if problems[1] then
    hl.timer(function()
      hl.notification.create({ text = "Shortcuts: " .. table.concat(problems, " "), timeout = 15000, icon = "warning" })
    end, { timeout = 1000, type = "oneshot" })
  end
end

return M
