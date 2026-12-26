//! The configuration that Hyprland runs, `config/hypr` and what a kind of hardware adds: here with
//! stand-ins for what Hyprland gives it.

use std::collections::BTreeMap;

use mlua::{Function, Lua, Table};

/// `hl` that takes everything, and keeps what was told: the monitor rules, the key bindings, who
/// hears of events, and what is to be done later.
const HYPRLAND: &str = r#"
rules, heard, monitors, layers, timers, binds, gestures, set = {}, {}, {}, {}, {}, {}, {}, {}
-- Every option by its name, `general.gaps_in`, as it was set last.
local function keep(options, under)
  for name, value in pairs(options) do
    if type(value) == "table" then keep(value, under .. name .. ".") else set[under .. name] = value end
  end
end
local function anything()
  return setmetatable({}, {
    __index = function() return anything() end,
    __call = function() return anything() end,
  })
end
-- The user's changes to the shortcuts and the windows that float, never those of whoever runs this.
local open, floating_new = io.open, nil
os.rename = function(from, to)
  assert(from:match("/skyarch/floating%.new$") and to == from:gsub("%.new$", ""))
  floating_file, writes = floating_new, (writes or 0) + 1
end
own_build = function() return nil end
io.open = function(path, mode)
  -- Nor whether they have a skyarch of their own.
  if path:match("/skyarch%-own$") or path:match("/skyarch/own/on/build.json$") then return own_build(path, mode) end
  if path:match("/skyarch/floating%.new$") then
    assert(mode == "w")
    return { write = function(_, text) floating_new = text return true end, close = function() return true end }
  elseif path:match("/skyarch/floating$") then
    if not floating_file then return nil, "there is none", 2 end
    return { read = function() return floating_file end, close = function() end }
  end
  if not path:match("/skyarch/shortcuts$") then return open(path, mode) end
  if not changed then return nil, "there is none", 2 end
  return { read = function() return changed end, close = function() end }
end
hl = setmetatable({
  config = function(options) keep(options, "") end,
  monitor = function(rule) rules[#rules + 1] = rule end,
  on = function(event, f)
    local before = heard[event] or function() end
    heard[event] = function(...) before(...) f(...) end
  end,
  timer = function(f, when)
    assert(when.type == "oneshot" and (when.timeout >= 500 and when.timeout <= 1000 or when.timeout == 25000))
    timers[#timers + 1] = f
  end,
  bind = function(keys, what, options)
    local bind = { keys = keys, what = what, options = options or {}, enabled = true }
    function bind:set_enabled(enabled) self.enabled = enabled end
    -- One that is gone is there for whoever has it, and knows nothing any more.
    function bind:remove()
      for i, other in ipairs(binds) do
        if other == self then table.remove(binds, i) end
      end
      self.arg = nil
    end
    made = (made or 0) + 1
    bind.arg = tostring(made)
    binds[#binds + 1] = bind
    return bind
  end,
  dsp = setmetatable({
    exec_cmd = function(command) return command end,
    exit = function() return "exit" end,
    global = function(name) return name end,
    event = function(data) return data end,
    window = setmetatable({
      drag = function() return "drag" end,
      resize = function() return "resize" end,
    }, { __index = function() return anything end }),
  }, { __index = function() return anything() end }),
  gesture = function(gesture) gestures[#gestures + 1] = gesture end,
  dispatch = function(command) ran[#ran + 1] = command end,
  get_cursor_pos = function() return { x = 12.5, y = -40 } end,
  get_layers = function() return layers end,
  get_windows = function() return {} end,
  get_monitors = function(which) assert(which.all) return monitors end,
}, { __index = function() return anything() end })
"#;

/// A monitor comes or goes, and these are there then.
fn event(lua: &Lua, what: &str, name: &str, monitors: &str) {
    let code = format!(
        "monitors = {{ {monitors} }}\nheard[\"monitor.{what}\"]({{ name = \"{name}\", enabled = false }})"
    );
    lua.load(code).exec().unwrap();
}

/// What is told of monitors a moment later: the names of those turned on, or off with a `-`.
fn told(lua: &Lua) -> Vec<String> {
    let later = "rules = {}\nlocal due = timers\ntimers = {}\nfor _, f in ipairs(due) do f() end";
    lua.load(later).exec().unwrap();
    let rules: Table = lua.globals().get("rules").unwrap();
    let rules = rules.sequence_values::<Table>().map(|rule| {
        let rule = rule.unwrap();
        // Nothing else: what was set stays.
        assert_eq!(rule.pairs::<String, mlua::Value>().count(), 2);
        let sign = if rule.get("disabled").unwrap() {
            "-"
        } else {
            ""
        };
        format!("{sign}{}", rule.get::<String>("output").unwrap())
    });
    let mut names: Vec<String> = rules.collect();
    names.sort();
    names
}

fn config() -> Lua {
    set_up("")
}

/// The config, set up while `layers` are there.
fn set_up(layers: &str) -> Lua {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/hypr/skyarch.lua");
    let lua = Lua::new();
    lua.load(HYPRLAND).exec().unwrap();
    lua.load(format!("layers = {{ {layers} }}")).exec().unwrap();
    let module: Table = lua
        .load(std::fs::read_to_string(path).unwrap())
        .eval()
        .unwrap();
    module
        .get::<Function>("setup")
        .unwrap()
        .call::<()>(())
        .unwrap();
    lua
}

const BUILT_IN: &str = r#"{ name = "eDP-2", enabled = false }"#;
const BUILT_IN_ON: &str = r#"{ name = "eDP-2", enabled = true }"#;
const MADE_UP: &str = r#"{ name = "FALLBACK", enabled = true }"#;
const OTHER: &str = r#"{ name = "HDMI-A-1", enabled = true }"#;

#[test]
fn the_built_in_display_is_on_while_there_is_no_other() {
    let lua = config();
    let gone = r#"{ name = "DP-1", enabled = false }"#;
    event(
        &lua,
        "removed",
        "DP-1",
        &format!("{BUILT_IN}, {OTHER}, {gone}"),
    );
    assert!(told(&lua).is_empty());
    event(
        &lua,
        "removed",
        "DP-1",
        &format!("{BUILT_IN}, {gone}, {MADE_UP}"),
    );
    assert_eq!(told(&lua), ["eDP-1", "eDP-2"]);
    // One without a picture is no other.
    let headless = r#"{ name = "HEADLESS-2", enabled = true }"#;
    let shown = format!("{BUILT_IN_ON}, {headless}");
    event(&lua, "added", "HEADLESS-2", &shown);
    assert!(told(&lua).is_empty());
    // It comes on itself; then another does, and it goes off again, once.
    event(&lua, "added", "eDP-2", BUILT_IN_ON);
    assert!(told(&lua).is_empty());
    event(
        &lua,
        "added",
        "HDMI-A-1",
        &format!("{BUILT_IN_ON}, {OTHER}"),
    );
    assert_eq!(told(&lua), ["-eDP-1", "-eDP-2"]);
    event(&lua, "removed", "eDP-2", &format!("{BUILT_IN}, {OTHER}"));
    assert!(told(&lua).is_empty());
}

#[test]
fn a_display_that_is_kept_off_stays_so_when_two_others_are_swapped() {
    let lua = config();
    event(&lua, "removed", "DP-1", &format!("{BUILT_IN}, {MADE_UP}"));
    event(&lua, "added", "HDMI-A-1", &format!("{BUILT_IN}, {OTHER}"));
    assert!(told(&lua).is_empty());
}

#[test]
fn a_built_in_display_that_went_itself_is_not_turned_off_later() {
    let lua = config();
    event(&lua, "removed", "eDP-2", &format!("{BUILT_IN}, {MADE_UP}"));
    assert_eq!(told(&lua), ["eDP-1", "eDP-2"]);
    event(
        &lua,
        "added",
        "HDMI-A-1",
        &format!("{BUILT_IN_ON}, {OTHER}"),
    );
    assert_eq!(told(&lua), ["-eDP-1"]);
}

/// What the key does, as Hyprland runs it (`CKeybindManager::processEvent`): each binding that may be
/// run now, in their order.
fn pressed(lua: &Lua, keys: &str, locked: bool) -> Vec<String> {
    let press = format!(
        r#"ran = {{}}
        for _, bind in ipairs(binds) do
          if bind.keys == "{keys}" and (bind.options.locked or not {locked}) then
            if type(bind.what) == "function" then bind.what() else hl.dispatch(bind.what) end
          end
        end"#
    );
    lua.load(press).exec().unwrap();
    let ran: Table = lua.globals().get("ran").unwrap();
    ran.sequence_values().map(Result::unwrap).collect()
}

#[test]
fn super_b_opens_the_list_of_status_icons_and_no_other_binding_has_that_key() {
    let lua = config();
    let list = ["/usr/bin/skyarch-shell --status"];
    assert_eq!(pressed(&lua, "SUPER + b", false), list);
    assert!(pressed(&lua, "SUPER + b", true).is_empty());
    let all = bindings(None);
    let same = |keys: &&String| keys.eq_ignore_ascii_case("SUPER + B");
    assert_eq!(all.keys().filter(same).count(), 1);
    assert_eq!(
        all["SUPER + b"],
        "Show the status icons and background apps"
    );
}

/// Fingers that come together open it. Hyprland 0.57 calls that "pinchout": in its TrackpadGestures.cpp a pinch
/// with a scale below 1 is `TRACKPAD_GESTURE_DIR_PINCH_OUT`.
#[test]
fn the_map_of_all_workspaces_opens_with_a_key_and_with_three_fingers() {
    let lua = config();
    let shell = |what: &str| [format!("/usr/bin/skyarch-shell --overview{what}")];
    assert_eq!(pressed(&lua, "SUPER + Tab", false), shell(""));
    assert!(pressed(&lua, "SUPER + Tab", true).is_empty());
    let gestures: Table = lua.globals().get("gestures").unwrap();
    let mut told = BTreeMap::new();
    for gesture in gestures.sequence_values::<Table>().map(Result::unwrap) {
        assert_eq!(gesture.get::<i64>("fingers").unwrap(), 3);
        if gesture.get::<Option<String>>("mods").unwrap().is_some() {
            continue;
        }
        let action: Table = gesture.get("action").unwrap();
        lua.load("ran = {}").exec().unwrap();
        action
            .get::<Function>("start")
            .unwrap()
            .call::<()>(())
            .unwrap();
        let ran: Vec<String> = lua.globals().get("ran").unwrap();
        told.insert(gesture.get::<String>("direction").unwrap(), ran);
    }
    assert_eq!(told.len(), 2);
    assert_eq!(told["pinchout"], shell("=open"));
    assert_eq!(told["pinchin"], shell("=close"));
}

/// Fingers that go left bring the next workspace, as without Shift.
#[test]
fn three_fingers_with_shift_take_the_window_to_the_workspace_beside_once() {
    let lua = config();
    lua.load(
        r#"
        hl.dsp.window.move = function(how) return how.workspace end
        local swipe
        for _, gesture in ipairs(gestures) do
            if gesture.mods == "SHIFT" then assert(not swipe) swipe = gesture end
        end
        assert(swipe.fingers == 3 and swipe.direction == "horizontal")
        function swiped(window, ...)
            hl.get_active_window = function() return window end
            ran = {}
            swipe.action.start({})
            for _, x in ipairs({ ... }) do swipe.action.update({ delta = { x = x, y = 3 } }) end
            return table.concat(ran, " ")
        end
        assert(swiped({}, -50, -50) == "")
        assert(swiped({}, -50, -50, -30, -400) == "r+1")
        assert(swiped({}, 100, 40, -900) == "r-1")
        assert(swiped({}, -90, 60, -80) == "")
        assert(swiped(nil, -500) == "")
        "#,
    )
    .exec()
    .unwrap();
}

#[test]
fn super_l_starts_the_lock_screen_anew_but_not_on_a_locked_computer() {
    let lua = config();
    let run = |how: &str| [format!("systemctl --user {how} skyarch-lock.service")];
    for _ in 0..2 {
        assert_eq!(pressed(&lua, "SUPER + l", false), run("restart"));
        assert_eq!(pressed(&lua, "SUPER + l", true), run("start"));
        assert_eq!(pressed(&lua, "SUPER + l", true), run("start"));
    }
}

/// What the shell is told when the person holds Super and presses the left button on a window, lets go,
/// turns the wheel, and asks for the window on the left; and none of it is kept from the rest, nor told
/// on a locked computer.
fn tells(lua: &Lua) -> Vec<String> {
    lua.load(
        r#"
        ran = {}
        local function happens(keys, release)
          for _, bind in ipairs(binds) do
            if bind.enabled and bind.keys == keys and (bind.options.release or false) == release then
              assert(bind.options.non_consuming and not bind.options.locked)
              -- What is pressed with keys held is a press too.
              assert(bind.options.ignore_mods == (keys ~= "SUPER + left"))
              assert(bind.options.submap_universal)
              assert(not bind.options.device.inclusive)
              local left_out = {}
              for _, device in ipairs(bind.options.device.list) do left_out[device] = true end
              assert(left_out["unknown-device"] and left_out["unknown-device-9"])
              assert(left_out["hl-virtual-keyboard-skyarchd"] and left_out["hl-virtual-keyboard-skyarchd-1"])
              bind.what()
            end
          end
        end
        happens("mouse:272", false)
        happens("mouse:272", true)
        happens("mouse_down", false)
        happens("SUPER + left", false)
        "#,
    )
    .exec()
    .unwrap();
    lua.globals().get("ran").unwrap()
}

/// `namespace`'s layer opens or closes (`event`).
fn happens(lua: &Lua, event: &str, namespace: &str) {
    lua.load(format!(
        r#"heard["{event}"]({{ namespace = "{namespace}" }})"#
    ))
    .exec()
    .unwrap();
}

#[test]
fn the_shell_hears_of_presses_while_the_card_shows() {
    let lua = set_up("");
    happens(&lua, "layer.opened", "skyarch-bar");
    assert!(tells(&lua).is_empty());
    let pressed = "skyarch-elsewhere pressed 12.5 -40.0";
    let let_go = "skyarch-elsewhere let-go";
    let all = [pressed, let_go, pressed, let_go, "skyarch-elsewhere focus"];
    happens(&lua, "layer.opened", "skyarch-conversation");
    assert_eq!(tells(&lua), all);
    // Another layer that closes changes nothing.
    happens(&lua, "layer.closed", "skyarch-apps");
    assert_eq!(tells(&lua), all);
    happens(&lua, "layer.closed", "skyarch-conversation");
    assert!(tells(&lua).is_empty());

    // The config is read again.
    let card = |mapped| format!(r#"{{ namespace = "skyarch-conversation", mapped = {mapped} }}"#);
    assert_eq!(tells(&set_up(&card(true))), all);
    assert!(tells(&set_up(&card(false))).is_empty());
}

/// What the person does by pressing `button` with Super held, the pointer being at 12.5, -40, and whether the
/// press goes on to what is there.
fn arranges(lua: &Lua, button: u32) -> (Vec<String>, bool) {
    let press = format!(
        r#"
        ran = {{}}
        local passes, found = false, 0
        for _, bind in ipairs(binds) do
          if bind.keys == "SUPER + mouse:{button}" then
            found = found + 1
            assert(bind.options.mouse and bind.options.description)
            assert(not bind.options.locked and not bind.options.non_consuming)
            assert(not bind.options.device.inclusive)
            local left_out = {{}}
            for _, device in ipairs(bind.options.device.list) do left_out[device] = true end
            assert(left_out["unknown-device"] and left_out["unknown-device-9"])
            local result = bind.what()
            passes = result ~= nil and result.pass_event == true
          end
        end
        assert(found == 1)
        return passes"#
    );
    let passes = lua.load(press).eval().unwrap();
    (lua.globals().get("ran").unwrap(), passes)
}

#[test]
fn super_and_a_drag_arrange_windows_but_not_through_what_lies_over_them() {
    let lua = config();
    assert_eq!(arranges(&lua, 272), (vec!["drag".into()], false));
    assert_eq!(arranges(&lua, 273), (vec!["resize".into()], false));

    let layer = |namespace: &str, level: u8, x: i32, mapped: bool| {
        format!(
            r#"{{ namespace = "{namespace}", layer = {level}, mapped = {mapped},
                 x = {x}, y = -100, w = 100, h = 100 }}"#
        )
    };
    for over in ["skyarch-conversation", "skyarch-bar", "skyarch-dock", "any"] {
        let there = set_up(&layer(over, 2, 0, true));
        for button in [272, 273] {
            assert_eq!(arranges(&there, button), (vec![], true), "{over}");
        }
        assert!(arranges(&set_up(&layer(over, 3, 0, true)), 272).1);
        // Beside it, gone, or under the windows.
        for elsewhere in [
            layer(over, 2, 13, true),
            layer(over, 2, -88, true),
            layer(over, 2, 0, false),
            layer(over, 1, 0, true),
        ] {
            let lua = set_up(&elsewhere);
            assert_eq!(arranges(&lua, 272), (vec!["drag".into()], false));
        }
    }
    // The map of all workspaces has windows of its own to drag, over all of the screen, also with Super held.
    let map = r#"{ namespace = "skyarch-overview", layer = 3, mapped = true, x = 0, y = -1080, w = 1920, h = 1080 }"#;
    for button in [272, 273] {
        assert_eq!(arranges(&set_up(map), button), (vec![], true));
    }
    // So has the panel at a status icon or a background app's menu: a press beside it closes it.
    let panel = map.replace("skyarch-overview", "skyarch-panel");
    for button in [272, 273] {
        assert_eq!(arranges(&set_up(&panel), button), (vec![], true));
    }
    // Clicks go through these.
    for name in ["skyarch-progress", skyarch_hypr::AGENT_POINTER] {
        let through = set_up(&layer(name, 3, 0, true));
        assert_eq!(arranges(&through, 272), (vec!["drag".into()], false));
    }
}

#[test]
fn the_gap_between_windows_can_be_dragged() {
    let lua = config();
    let set: Table = lua.globals().get("set").unwrap();
    let number = |name: &str| set.get::<i32>(name).unwrap();
    assert!(set.get::<bool>("general.resize_on_border").unwrap());
    assert!(set.get::<bool>("general.hover_icon_on_border").unwrap());
    let (gap, border) = (number("general.gaps_in"), number("general.border_size"));
    let reach = border + number("general.extend_border_grab_area");
    // All of the way from one window to the next, and not as much as a scrollbar beside a floating one.
    assert!(reach >= gap + border && reach < 10, "{reach}");
    // A click isn't a drag.
    assert!((3..=10).contains(&number("binds.drag_threshold")));
}

#[test]
fn where_a_dragged_window_would_go_is_shown_in_the_accent() {
    let lua = config();
    let shown = || -> (String, bool) {
        let code = r#"return set["decoration.drop_preview"], slides"#;
        lua.load(code).eval().unwrap()
    };
    lua.load(
        "hl.animation = function(one) assert(one.leaf == 'dropPreview') slides = one.enabled end",
    )
    .exec()
    .unwrap();
    // Before the shell says which.
    assert_eq!(shown().0, "rgba(3b82f647)");
    lua.load("skyarch_drop_preview('a855f7', false)")
        .exec()
        .unwrap();
    assert_eq!(shown(), ("rgba(a855f747)".into(), false));
    // A Hyprland without it is asked for nothing: it would show an error.
    lua.load("hl.get_config = function() return nil, 'unknown' end; set = {}")
        .exec()
        .unwrap();
    lua.load("skyarch_drop_preview('a855f7', true)")
        .exec()
        .unwrap();
    assert!(
        lua.load("return next(set) == nil and not slides")
            .eval::<bool>()
            .unwrap()
    );
}

#[test]
fn the_pointer_leaves_the_focus_to_a_window_that_opened_beside_it() {
    let lua = config();
    // Opens a window of 100 by 100 at 0, 0, and tells whether the pointer changes the focus within a window: then, and
    // after the focus changed.
    let opens = |set_up: &str| -> (bool, bool) {
        let code = format!(
            r#"
            options = {{ ["dwindle.split_unfocused"] = true, ["input.mouse_refocus"] = true }}
            hl.get_config = function(name) return options[name] end
            set, ran = {{}}, {{}}
            local window = {{ address = "0x1", at = {{ x = 0, y = 0 }}, size = {{ x = 100, y = 100 }}, tags = {{}} }}
            local active, pointer = window, {{ x = 100, y = 50 }}
            {set_up}
            hl.get_active_window = function() return active end
            hl.get_cursor_pos = function() return pointer end
            heard["window.open"](window)
            local opened = set["input.mouse_refocus"] ~= false
            heard["window.active"](nil)
            return opened, set["input.mouse_refocus"] ~= false"#
        );
        lua.load(code).eval().unwrap()
    };
    assert_eq!(opens(""), (false, true));
    for as_ever in [
        "pointer.x = 99",
        "window.floating = true",
        "active = nil",
        "active = { address = '0x2', tags = {} }",
        // As the person has it, or without the patch.
        "options['dwindle.split_unfocused'] = false",
        "options['dwindle.split_unfocused'] = nil",
    ] {
        assert_eq!(opens(as_ever), (true, true), "{as_ever}");
    }
    // Who has it off all the time keeps it so.
    opens("options['input.mouse_refocus'] = false");
    assert!(lua.load("return next(set) == nil").eval::<bool>().unwrap());
}

/// The whole configuration as on a computer with skyarch-hw-asahi: each key binding's description.
/// `compatible` is what the device tree says the computer is; a PC has none.
const WITH_HARDWARE: &str = r#"
local compatible = ...
hl.unbind = function(keys)
  for at = #binds, 1, -1 do
    if binds[at].keys:lower() == keys:lower() then binds[at]:remove() end
  end
end
local files = {
  ["/usr/share/skyarch/hypr/hardware.lua"] = hardware,
  ["/usr/share/skyarch/hypr/skyarch.lua"] = skyarch,
  ["/proc/device-tree/compatible"] = compatible,
}
local open = io.open
io.open = function(path)
  local text = files[path]
  if not text then
    -- Nothing of the computer that this runs on.
    if path:match("/skyarch/shortcuts$") then return open(path) end
    return nil
  end
  return { read = function() return text end, close = function() end }
end
local loaded = {}
require = function(path)
  loaded[path] = loaded[path] or assert(load(files[path], path))()
  return loaded[path]
end
assert(load(hyprland, "hyprland.lua"))()
"#;

/// Each key's description, once no key does two things.
const DESCRIBED: &str = r#"
-- What a key does on an unlocked computer, and what it does on a locked one too, may be two bindings.
local described, made = {}, {}
for _, bind in ipairs(binds) do
  local keys, locked = bind.keys, bind.options.locked or false
  -- One that only tells the shell what a key or a button is pressed for: both are run.
  if bind.options.non_consuming then
    -- And the buttons that end a tap of Super.
    assert(not bind.enabled or bind.options.ignore_mods)
  -- So are a key's own work and the level that shows then.
  elseif not (type(bind.what) == "string" and bind.what:find("--level=", 1, true)) then
    made[keys] = made[keys] or {}
    assert(not made[keys][locked], keys .. " does two things")
    made[keys][locked] = true
    described[keys] = bind.options.description or described[keys] or ""
  end
end
return described
"#;

fn bindings(compatible: Option<&str>) -> BTreeMap<String, String> {
    let lua = whole(compatible, None);
    lua.load(DESCRIBED).eval().unwrap()
}

/// The whole configuration, with what the user's file of changed shortcuts says.
fn whole(compatible: Option<&str>, changed: Option<&str>) -> Lua {
    whole_with(compatible, changed, "")
}

/// The same with more in the file for the hardware.
fn whole_with(compatible: Option<&str>, changed: Option<&str>, more: &str) -> Lua {
    let lua = Lua::new();
    lua.load(HYPRLAND).exec().unwrap();
    lua.globals().set("changed", changed).unwrap();
    for (name, path) in [
        ("hyprland", "hypr/hyprland.lua"),
        ("skyarch", "hypr/skyarch.lua"),
        ("hardware", "asahi/hardware.lua"),
    ] {
        let path = format!("{}/../../config/{path}", env!("CARGO_MANIFEST_DIR"));
        let mut text = std::fs::read_to_string(path).unwrap();
        if name == "hardware" {
            text.push_str(more);
        }
        lua.globals().set(name, text).unwrap();
    }
    lua.load(WITH_HARDWARE).call::<()>(compatible).unwrap();
    lua
}

/// The keys that the shortcuts have, as skyarch's settings are told, and what is wrong.
fn shortcuts(lua: &Lua) -> (BTreeMap<String, String>, Vec<String>) {
    let text: String = lua.load("return skyarch_shortcuts()").eval().unwrap();
    let (mut keys, mut problems) = (BTreeMap::new(), Vec::new());
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[0] {
            "shortcut" => {
                assert_eq!(fields.len(), 9, "{line}");
                assert!(!fields[2].is_empty() && !fields[8].is_empty(), "{line}");
                keys.insert(fields[1].to_owned(), fields[6].to_owned());
            }
            "problem" => problems.push(fields[1].to_owned()),
            what => assert_eq!(what, "quiet"),
        }
    }
    (keys, problems)
}

/// Of the shortcuts that `text` changes, against those that nothing does.
fn differ(text: &str) -> (Vec<String>, Vec<String>) {
    let (before, none) = shortcuts(&whole(None, None));
    assert!(none.is_empty());
    let (after, problems) = shortcuts(&whole(None, Some(text)));
    let differs = after
        .iter()
        .filter(|(name, keys)| before.get(*name) != Some(keys));
    let differs = differs.map(|(name, keys)| format!("{name} = {keys}"));
    (differs.collect(), problems)
}

#[test]
fn the_users_keys_take_the_place_of_the_defaults() {
    let text = "# mine\nclose = SUPER + F4\nhide = none\r\nworkspace = CTRL + ALT + digits\n\
                apps = SUPER, SUPER + z\nfiles = SUPER + 7\n\
                open org.gnome.Maps.desktop = SUPER + F1\nof-a-later-version = SUPER + F2";
    let (changed, problems) = differ(text);
    assert_eq!(problems, Vec::<String>::new());
    assert_eq!(
        changed,
        [
            "apps = SUPER, SUPER + z",
            "close = SUPER + F4",
            "files = SUPER + code:16",
            "hide = none",
            "open org.gnome.Maps.desktop = SUPER + F1",
            "workspace = CTRL + ALT + digits",
        ]
    );
    let lua = whole(None, Some(text));
    let has: BTreeMap<String, String> = lua.load(DESCRIBED).eval().unwrap();
    assert_eq!(has["SUPER + F4"], "Close the window");
    assert_eq!(has["CTRL + ALT + code:19"], "Go to workspace 10");
    for gone in ["SUPER + C", "SUPER + M", "SUPER + code:10"] {
        assert!(!has.contains_key(gone), "{gone}");
    }
    let open = ["skyarch-open org.gnome.Maps.desktop"];
    assert_eq!(pressed(&lua, "SUPER + F1", false), open);
    // A tap is told by the key that comes up, on both sides.
    let taps = r#"
        local found = {}
        for _, bind in ipairs(binds) do
          if bind.keys:match("^SUPER_") then
            assert(bind.options.release and not bind.options.repeating)
            found[#found + 1] = bind.keys
          end
        end
        return table.concat(found, " ")"#;
    assert_eq!(lua.load(taps).eval::<String>().unwrap(), "SUPER_L SUPER_R");
}

#[test]
fn every_shortcut_is_kept_from_the_agents_devices() {
    let text = "close = SUPER + F4\napps = SUPER\nopen a.desktop = SUPER + F1\nlock = SUPER + F2";
    whole(None, Some(text))
        .load(
            r#"
            assert(#binds > 90)
            for _, bind in ipairs(binds) do
              local device = assert(bind.options.device, bind.keys)
              local left_out = {}
              for _, name in ipairs(device.list) do left_out[name] = true end
              assert(not device.inclusive and left_out["unknown-device"] and left_out["hl-virtual-keyboard-skyarchd"])
            end"#,
        )
        .exec()
        .unwrap();
}

#[test]
fn a_broken_file_leaves_nobody_without_keys() {
    for text in [
        "",
        "\0\u{1}",
        "{\"close\": 3}",
        "= = =\n===",
        "\u{fffd}\n\n#",
    ] {
        let (changed, _) = differ(text);
        assert!(changed.is_empty(), "{text:?}: {changed:?}");
    }
    // Line by line: what is understood counts.
    let text = "files = SUPER + F9\nclose = none\nterminal = c\nstop = SUPER\nmaximize = HYPER + f\nnonsense\ndeny = CTRL + ALT + F2";
    let (changed, problems) = differ(text);
    assert_eq!(changed, ["files = SUPER + F9"]);
    assert_eq!(problems.len(), 6, "{problems:?}");
    // No command, and no code.
    for own in [
        "open x = SUPER + F1",
        "open ../a.desktop = SUPER + F1",
        "open a\") os.exit(\".desktop = SUPER + F1",
    ] {
        assert!(differ(own).0.is_empty(), "{own}");
    }
}

#[test]
fn what_one_cant_do_without_keeps_its_keys() {
    // Taken from one of the others: it goes without.
    let (changed, problems) = differ("files = SUPER + c");
    assert!(changed.is_empty(), "{changed:?}");
    assert_eq!(problems.len(), 1);
    // Two want the same.
    let (changed, problems) = differ("approve = SUPER + n");
    assert!(changed.is_empty(), "{changed:?}");
    assert_eq!(problems.len(), 1);
    // Swapped they are fine.
    let (changed, problems) = differ("approve = SUPER + n\ndeny = SUPER + y");
    assert_eq!(changed, ["approve = SUPER + n", "deny = SUPER + y"]);
    assert!(problems.is_empty());
    // A key that apps have says no yes, whoever wrote it there.
    for keys in [
        "CTRL + c",
        "CTRL + ALT + y",
        "SHIFT + F9",
        "SUPER + j, CTRL + c",
    ] {
        let (changed, problems) = differ(&format!("approve = {keys}"));
        assert!(changed.is_empty(), "{changed:?}");
        assert_eq!(problems.len(), 1);
    }
    // A default gives way to what the user chose.
    let (changed, problems) = differ("open a.desktop = SUPER + e");
    assert_eq!(changed, ["files = none", "open a.desktop = SUPER + e"]);
    assert!(problems.is_empty());
}

#[test]
fn a_change_is_there_at_once_and_touches_no_other_binding() {
    let lua = whole(None, None);
    let numbers =
        "local all = {} for _, bind in ipairs(binds) do all[#all + 1] = bind.arg end return all";
    let now = || lua.load(numbers).eval::<Vec<String>>().unwrap();
    let read = |text: Option<&str>| {
        lua.globals().set("changed", text).unwrap();
        assert_eq!(
            done(&lua, "skyarch_shortcuts_read()"),
            ["skyarch-shortcuts"]
        );
    };
    let before = now();
    read(Some("lock = SUPER + F2\nopen a.desktop = SUPER + F1"));
    let after = now();
    let gone: Vec<&String> = before.iter().filter(|n| !after.contains(n)).collect();
    // The lock has one for before it, too.
    assert_eq!((gone.len(), after.len()), (2, before.len() + 1));
    let locks = ["systemctl --user restart skyarch-lock.service"];
    assert_eq!(pressed(&lua, "SUPER + F2", false), locks);
    assert!(pressed(&lua, "SUPER + l", false).is_empty());
    read(None);
    assert_eq!(now().len(), before.len());
    assert_eq!(shortcuts(&lua), shortcuts(&whole(None, None)));
    // One that the user's own config took away stays away.
    lua.load(r#"hl.unbind("SUPER + E")"#).exec().unwrap();
    read(Some("lock = SUPER + F2"));
    assert_eq!(shortcuts(&lua).0["files"], "none");
}

#[test]
fn a_macs_keys_are_its_defaults() {
    let mac = Some("apple,j413\0apple,t8112\0apple,arm-platform\0");
    let keys = |text| shortcuts(&whole(mac, text)).0["close"].clone();
    assert_eq!(keys(None), "SUPER + W");
    assert_eq!(keys(Some("close = SUPER + c")), "SUPER + c");
    assert_eq!(keys(Some("close = none")), "SUPER + W");
}

#[test]
fn without_skyarchs_part_there_are_still_a_terminal_and_a_way_out() {
    let lua = Lua::new();
    lua.load(HYPRLAND).exec().unwrap();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../config/hypr/hyprland.lua"
    );
    let text = std::fs::read_to_string(path).unwrap();
    lua.load(r#"require = function(path) error("no " .. path) end"#)
        .exec()
        .unwrap();
    // Hyprland shows why.
    assert!(lua.load(text).exec().is_err());
    let has: BTreeMap<String, String> = lua.load(DESCRIBED).eval().unwrap();
    for keys in ["SUPER + Q", "SUPER + C", "SUPER + SHIFT + M"] {
        assert!(has.contains_key(keys), "{keys}");
    }
}

#[test]
fn a_development_build_is_the_one_that_sees_the_screen() {
    let lua = Lua::new();
    lua.load(HYPRLAND).exec().unwrap();
    for name in ["development", "hyprland", "skyarch"] {
        let path = format!(
            "{}/../../config/hypr/{name}.lua",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(path).unwrap();
        lua.globals().set(name, text).unwrap();
    }
    let (allowed, ran): (String, String) = lua
        .load(
            r#"
            local allowed, ran = {}, {}
            os.getenv = function() return "/home/me" end
            io.open = function() end
            hl.permission = function(path) allowed[#allowed + 1] = path end
            hl.dsp.exec_cmd = function(command) ran[#ran + 1] = command end
            hl.bind = function() return { set_enabled = function() end, remove = function() end } end
            local files = {
              ["/home/me/.local/share/skyarch/hypr/hyprland.lua"] = hyprland,
              ["/home/me/.local/share/skyarch/hypr/skyarch.lua"] = skyarch,
            }
            -- Once, as the keys of a second setup() would do everything twice.
            require = function(path)
              local text = assert(files[path], path)
              files[path] = nil
              return load(text, path)()
            end
            assert(load(development, "development.lua"))()
            return table.concat(allowed, "\n"), table.concat(ran, "\n")
            "#,
        )
        .eval()
        .unwrap();
    let build = "/home/me/.cache/skyarch/target/release";
    let escaped = build.replace('.', r"\.");
    assert!(
        allowed.lines().any(|p| p == format!("{escaped}/skyarchd")),
        "{allowed}"
    );
    assert!(!allowed.contains("/usr/bin/skyarchd"), "{allowed}");
    assert!(
        ran.contains(&format!("{build}/skyarch-shell --conversation")),
        "{ran}"
    );
}

#[test]
fn on_a_mac_copy_doesnt_close_and_everywhere_minimize_hides() {
    let pc = bindings(None);
    assert_eq!(pc["SUPER + C"], "Close the window");
    assert!(pc["SUPER + M"].starts_with("Hide the window"));
    assert_eq!(pc["SUPER + H"], pc["SUPER + M"]);
    assert!(pc["SUPER + F"].starts_with("Maximize the window"));
    assert_eq!(pc["SUPER + SHIFT + M"], "Log out");
    // Another computer with a device tree is no Mac.
    assert_eq!(bindings(Some("raspberrypi,5-model-b\0brcm,bcm2712\0")), pc);

    let moves = "Move the window to where it is dropped";
    assert_eq!(pc["SUPER + mouse:272"], moves);
    assert_eq!(pc["SUPER + mouse:273"], "Resize the window");

    let mut mac = bindings(Some("apple,j413\0apple,t8112\0apple,arm-platform\0"));
    assert_eq!(mac.remove("SUPER + W").unwrap(), "Close the window");
    // Everything else is as on a PC.
    let mut rest = pc;
    rest.remove("SUPER + C");
    assert_eq!(mac, rest);
}

/// Windows for `hide` and what brings them back, by name: `a` and `b` hidden together from workspace 3
/// with `b` in front, `c` on workspace 3, `d` on the one of Super + S and `e` on a named one. What is done
/// with them is kept as text.
const WINDOWS: &str = r#"
local function kept(what, more)
  hl.dsp.window[what] = function(o) return what .. " " .. o.window.address .. " " .. more(o) end
end
kept("move", function(o) return tostring(o.workspace) .. (o.follow == false and " unseen" or "") end)
kept("tag", function(o) return o.tag end)
kept("pin", function(o) return o.action end)
kept("fullscreen", function(o) return o.mode .. " " .. o.action end)
hl.dsp.workspace = { toggle_special = function(name) return "toggle " .. name end }
local function on(workspace, window)
  window.workspace, window.stable_id, window.tags = workspace, "s" .. window.address, window.tags or {}
  window.fullscreen = window.fullscreen or 0
  return window
end
away = { special = true, addressable_name = "special:hidden-3-sb" }
local three = { special = false, id = 3, addressable_name = "3" }
magic = { special = true, addressable_name = "special:magic", get_windows = function() error("not its") end }
windows = {
  a = on(away, { address = "a", tags = { "other", "skyarch-pinned" } }),
  b = on(away, { address = "b", fullscreen = 1 }),
  c = on(three, { address = "c" }),
  d = on(magic, { address = "d" }),
  e = on({ special = false, addressable_name = "name:mail" }, { address = "e" }),
}
away.last_window = windows.b
away.get_windows = function() return { windows.b, windows.a } end
hl.get_active_window = function() return active end
hl.get_window = function(which) return windows[which] end
-- As Hyprland does, which ends the fullscreen of a window that comes in from elsewhere.
local dispatch = hl.dispatch
hl.dispatch = function(command)
  dispatch(command)
  if command == "move b 3" then windows.b.fullscreen = 0 end
end
"#;

fn with_windows() -> Lua {
    let lua = config();
    lua.load(WINDOWS).exec().unwrap();
    lua
}

/// What Hyprland is told to do while `code` runs.
fn done(lua: &Lua, code: &str) -> Vec<String> {
    lua.load(format!("ran = {{}}\n{code}")).exec().unwrap();
    let ran: Table = lua.globals().get("ran").unwrap();
    ran.sequence_values().map(Result::unwrap).collect()
}

#[test]
fn super_m_hides_a_window_on_a_workspace_of_its_own_that_says_where_it_was() {
    let lua = with_windows();
    let press = |active: &str| {
        done(&lua, &format!("active = {active}"));
        pressed(&lua, "SUPER + M", false)
    };
    let hidden = ["move c special:hidden-3-sc unseen"];
    assert_eq!(press("windows.c"), hidden);
    assert_eq!(pressed(&lua, "SUPER + H", false), hidden);
    assert_eq!(done(&lua, r#"skyarch_hide("c")"#), hidden);
    assert!(press("nil").is_empty());
    assert!(pressed(&lua, "SUPER + M", true).is_empty());
    // The one of Super + S goes with its workspace, and one that no bar would show stays.
    assert_eq!(press("windows.d"), ["toggle magic"]);
    assert!(press("windows.e").is_empty());
    // Not from the shell either, nor one that is hidden or gone.
    for window in ["a", "d", "e", "gone"] {
        assert!(done(&lua, &format!("skyarch_hide({window:?})")).is_empty());
    }
    // One on all workspaces is on one first, and is marked to be on all again.
    assert_eq!(
        done(&lua, "windows.c.pinned = true; skyarch_hide('c')"),
        ["tag c +skyarch-pinned", "pin c off", hidden[0]]
    );
}

#[test]
fn a_hidden_window_that_gets_the_focus_goes_back_where_it_was() {
    let lua = with_windows();
    let shows = |which: &str| {
        let code = format!(r#"heard["workspace.special_active"]({which})"#);
        done(&lua, &code)
    };
    // The one in front last, and so with the focus; and all as they were.
    assert_eq!(
        shows("away"),
        [
            "move a 3 unseen",
            "move b 3",
            "fullscreen b maximized set",
            "tag a -skyarch-pinned",
            "pin a on",
        ]
    );
    // Super + S, and a special workspace that closes.
    assert!(shows("magic").is_empty());
    assert!(shows("nil").is_empty());
}

#[test]
fn a_programs_own_full_screen_ends_by_its_name_when_the_agent_arranges_it() {
    let lua = with_windows();
    done(
        &lua,
        r#"local get = hl.get_window
        hl.get_window = function(which) return get((which:gsub("^address:", ""))) end
        local monitor = { name = "one" }
        hl.get_active_monitor = function() return monitor end"#,
    );
    let becomes = |now: u8, level: u8| {
        let code = format!("windows.c.fullscreen = {now}; skyarch_windows.maximize('c', {level})");
        done(&lua, &code)
    };
    // Hyprland leaves a full screen as it is when told to end "maximized", and the other way round.
    let ends = [
        "fullscreen c maximized unset",
        "fullscreen c fullscreen unset",
    ];
    let begins = ["fullscreen c maximized set", "fullscreen c fullscreen set"];
    assert_eq!(becomes(2, 0), [ends[1]]);
    assert_eq!(becomes(1, 0), [ends[0]]);
    assert_eq!(becomes(2, 1), [ends[1], begins[0]]);
    assert_eq!(becomes(1, 2), [ends[0], begins[1]]);
    assert_eq!(becomes(0, 1), [begins[0]]);
    assert_eq!(becomes(0, 2), [begins[1]]);
    for level in 0..3 {
        assert!(becomes(level, level).is_empty());
    }
}

/// Windows, the workspace in use and window rules, for what is started. A rule that is on has its name in
/// `on`, as `1 (?i)^(app)$`.
const STARTS: &str = r#"
all, here, on, due = {}, "1", {}, {}
hl.get_active_special_workspace = function() end
hl.get_active_workspace = function() return { addressable_name = here } end
hl.get_windows = function() return all end
hl.get_window = function(which)
  for _, window in ipairs(all) do
    if "address:" .. window.address == which then return window end
  end
end
hl.window_rule = function(rule)
  assert(rule.name == "skyarch-opens " .. rule.workspace:gsub(" silent$", "") .. " " .. rule.match.class)
  assert(rule.no_initial_focus)
  local name = rule.name:gsub("^skyarch%-opens ", "")
  return { set_enabled = function(_, enabled) on[name] = enabled or nil end }
end
hl.timer = function(f, when) due[when.timeout] = due[when.timeout] or {} table.insert(due[when.timeout], f) end
hl.dsp.window.move = function(o) o.window.workspace = { addressable_name = o.workspace }
  return "move " .. o.window.address .. " " .. o.workspace end
hl.dsp.window.tag = function() end
hl.get_active_window = function() end
hl.dsp.focus = function(o) return "focus " .. o.window end
function pass(time)
  local now = due[time] or {}
  due[time] = nil
  for _, f in ipairs(now) do f() end
end
function go(to) here = to heard["workspace.active"]({}) end
function has(address, class, workspace, pid)
  local window = { address = address, class = class, pid = pid or 1, focus_history_id = #all, tags = {},
    workspace = { addressable_name = workspace } }
  all[#all + 1] = window
  return window
end
function opens(...) heard["window.open"](has(...)) end
function start(o) o.classes = { "app" } skyarch_opens(o) end
function rules() local names = {} for name in pairs(on) do names[#names + 1] = name end table.sort(names)
  return table.concat(names, ",") end
"#;

fn with_starts() -> Lua {
    let lua = config();
    lua.load(STARTS).exec().unwrap();
    lua
}

fn rules(lua: &Lua, code: &str) -> String {
    lua.load(format!("ran = {{}}\n{code}\nreturn rules()"))
        .eval()
        .unwrap()
}

#[test]
fn what_is_started_opens_there_though_the_person_goes_elsewhere() {
    let lua = with_starts();
    let rule = "1 (?i)^(app)$";
    // Where they are nothing is changed; elsewhere the window has a place, and back again none.
    assert_eq!(rules(&lua, r#"start({ workspace = "1" })"#), "");
    assert_eq!(rules(&lua, r#"go("2")"#), rule);
    assert_eq!(rules(&lua, r#"go("1")"#), "");
    assert_eq!(rules(&lua, r#"go("2")"#), rule);
    // Another application's window isn't it. One that starts may show several.
    assert_eq!(rules(&lua, r#"opens("x", "Other", "2")"#), rule);
    assert_eq!(rules(&lua, r#"opens("a", "App", "1", 7)"#), rule);
    assert_eq!(rules(&lua, "pass(2000)"), "");
    let more = done(
        &lua,
        r#"opens("b", "app", "2", 7) opens("c", "app", "2", 8)"#,
    );
    assert_eq!(more, ["move b 1"], "of that process alone");
    assert!(done(&lua, r#"pass(8000) opens("d", "app", "2", 7)"#).is_empty());
}

#[test]
fn a_start_that_never_shows_a_window_is_given_up() {
    let lua = with_starts();
    rules(&lua, r#"start({ workspace = "1" }) go("2")"#);
    assert_eq!(rules(&lua, "pass(40000)"), "");
    // Of one that runs already the window comes soon, or it showed what was asked for in one it has.
    rules(
        &lua,
        r#"go("1") has("a", "app", "1") start({ workspace = "1" }) go("2")"#,
    );
    assert_eq!(rules(&lua, "pass(10000)"), "");
    rules(
        &lua,
        r#"go("1") start({ workspace = "1" }) pass(3000) go("2")"#,
    );
    assert_eq!(rules(&lua, r#"start({ workspace = "2" })"#), "");
}

#[test]
fn of_one_that_runs_already_the_next_window_is_it() {
    let lua = with_starts();
    let rule = "1 (?i)^(app)$";
    rules(&lua, r#"has("a", "app", "3") start({ workspace = "1" })"#);
    assert_eq!(rules(&lua, r#"go("2")"#), rule);
    assert_eq!(rules(&lua, r#"opens("b", "app", "1")"#), "");
    // The agent's has its place wherever the person is.
    let behind = r#"start({ workspace = "1", behind = true })"#;
    assert_eq!(rules(&lua, behind), rule);
    assert_eq!(rules(&lua, r#"go("1")"#), rule);
    // Two starts of it: the first window that opens is the first's, and the rule stays for the other.
    assert_eq!(rules(&lua, behind), rule);
}

#[test]
fn an_app_with_one_window_has_it_brought() {
    let lua = with_starts();
    let start = r#"start({ workspace = "1", bring = true })"#;
    lua.load(r#"window = has("a", "app", "3")"#).exec().unwrap();
    // It asks for attention where it is, and no window opens.
    let asks = format!(r#"{start} heard["window.urgent"](window) pass(300)"#);
    assert_eq!(done(&lua, &asks), ["move a 1", "focus address:a"]);
    // Here already: it comes to the front. Then nothing is left to be done.
    assert_eq!(done(&lua, &asks), ["focus address:a"]);
    assert!(done(&lua, r#"pass(4000) heard["window.urgent"](window)"#).is_empty());
    // It says nothing at all.
    let silent = format!(r#"window.workspace.addressable_name = "3" {start} pass(4000)"#);
    assert_eq!(done(&lua, &silent), ["move a 1", "focus address:a"]);
    // The person went on: it comes without them.
    let gone =
        format!(r#"window.workspace.addressable_name = "3" {start} go("5") pass(4000) go("1")"#);
    assert_eq!(done(&lua, &gone), ["move a 1"]);
    // Known to have one only.
    let alone = r#"window.workspace.addressable_name = "3" start({ workspace = "1", bring = true, alone = true })"#;
    assert_eq!(done(&lua, alone), ["move a 1", "focus address:a"]);
}

#[test]
fn a_window_elsewhere_stays_when_another_opens() {
    let lua = with_starts();
    let opened = r#"window = has("a", "app", "3") start({ workspace = "1", bring = true })
        heard["window.urgent"](window) opens("b", "app", "1") pass(300) pass(4000)"#;
    assert!(done(&lua, opened).is_empty());
    // Nor is it brought for a link or for the agent.
    let link = r#"all = { window } start({ workspace = "1" }) heard["window.urgent"](window) pass(300) pass(4000)"#;
    assert!(done(&lua, link).is_empty());
}

#[test]
fn a_window_is_marked_until_the_person_has_been_in_it() {
    let lua = with_starts();
    let tags = |code: &str| -> Vec<String> {
        // What Hyprland does with a tag.
        lua.load(format!(
            r#"told, ran = {{}}, {{}}
            hl.dsp.window.tag = function(o)
              if o.tag:sub(2) ~= "skyarch-unseen" then return end
              told[#told + 1] = o.tag:sub(1, 1) .. o.window.address
              o.window.tags = o.tag:sub(1, 1) == "+" and {{ o.tag:sub(2) }} or {{}}
            end
            hl.get_active_window = function() return active end
            function goes(window) active = window heard["window.active"](window) end
            {code}
            return told"#
        ))
        .eval()
        .unwrap()
    };
    // Focused as it opens, and still a second later.
    let here = r#"local a = has("a", "app", "1") heard["window.open"](a) goes(a)"#;
    assert_eq!(tags(here), ["+a"]);
    assert_eq!(tags("pass(1000)"), ["-a"]);
    // The person left it at once, or never was there.
    let left =
        r#"local b = has("b", "app", "1") heard["window.open"](b) goes(b) goes(all[1]) pass(1000)"#;
    assert_eq!(tags(left), ["+b"]);
    // Its first focus goes unnoticed by some browsers: it counts once that ended.
    assert!(tags("goes(all[2])").is_empty());
    assert_eq!(tags("goes(all[1])"), ["-b"]);
}

#[test]
fn the_users_own_keys_take_screenshots_on_any_layout() {
    let lua = config();
    let press = r#"
        ran = {}
        for _, code in ipairs({ 12, 13, 14 }) do
          local found = 0
          for _, bind in ipairs(binds) do
            if bind.keys == "CTRL + SHIFT + code:" .. code then
              found = found + 1
              assert(bind.options.description and not bind.options.locked)
              assert(not bind.options.device.inclusive)
              local left_out = {}
              for _, device in ipairs(bind.options.device.list) do left_out[device] = true end
              assert(left_out["hl-virtual-keyboard-skyarchd"])
              assert(left_out["hl-virtual-keyboard-skyarchd-9"])
              bind.what()
            end
          end
          assert(found == 1)
        end"#;
    lua.load(press).exec().unwrap();
    let ran: Vec<String> = lua.globals().get("ran").unwrap();
    let words = ["screen", "area", "menu"].map(|what| format!("skyarch-screenshot {what}"));
    assert_eq!(ran, words);
}

#[test]
fn what_the_users_own_config_takes_away_isnt_a_change_of_theirs_in_settings() {
    let changed = |lua: &Lua, name: &str| {
        let text: String = lua.load("return skyarch_shortcuts()").eval().unwrap();
        let line = text
            .lines()
            .find(|line| line.starts_with(&format!("shortcut\t{name}\t")))
            .unwrap();
        let fields: Vec<&str> = line.split('\t').collect();
        (fields[4] == "changed", fields[6].to_owned())
    };
    let lua = whole(None, Some("apps = SUPER + F1"));
    lua.load(r#"hl.unbind("SUPER + E")"#).exec().unwrap();
    assert_eq!(changed(&lua, "files"), (false, "none".to_owned()));
    assert_eq!(changed(&lua, "apps"), (true, "SUPER + F1".to_owned()));
}

#[test]
fn an_older_file_for_the_hardware_binds_nothing_twice() {
    let older = r#"
hl.unbind("SUPER + M")
hl.bind("SUPER + SHIFT + M", hl.dsp.exec_cmd("exit"), { description = "Log out" })
"#;
    let lua = whole_with(Some("apple,j314s"), None, older);
    let has: BTreeMap<String, String> = lua.load(DESCRIBED).eval().unwrap();
    assert_eq!(has["SUPER + SHIFT + M"], "Log out");
    assert!(shortcuts(&lua).0["hide"].contains("SUPER + M"));
}

#[test]
fn while_keys_are_chosen_the_kill_switch_works_and_is_heard() {
    let lua = whole(None, Some("stop = CTRL + SHIFT + F9"));
    lua.load(
        r#"
-- Of what stops the agent, talks and drops what is said: which binds are on, and whether the window hears them, too.
function on()
  local is = {}
  for _, bind in ipairs(binds) do
    local what = tostring(bind.what)
    local name = what:find("stop skyarchd", 1, true) and "stop"
      or bind.options.description == "Talk to the agent" and "talk"
      or bind.options.description == "Drop what you are saying to the agent" and "cancel"
    if name then
      assert(bind.options.dont_inhibit and #bind.options.device.list > 1, name)
      if bind.enabled then
        assert(not is[name], name .. " twice")
        is[name] = bind.keys .. (bind.options.non_consuming and " heard" or "")
      end
    end
  end
  return ("%s, %s, %s"):format(is.stop, is.talk, is.cancel)
end
"#,
    )
    .exec()
    .unwrap();
    lua.load("ran = {}").exec().unwrap();
    let does = |code: &str| -> String {
        let code = format!("{code} return on()");
        lua.load(code).eval().unwrap()
    };
    let usual = "CTRL + SHIFT + F9, SUPER + t, SUPER + escape";
    let chosen = "CTRL + SHIFT + F9 heard, nil, SUPER + escape heard";
    assert_eq!(does(""), usual);
    assert_eq!(does("skyarch_choosing(true)"), chosen);
    assert_eq!(does("skyarch_choosing(false)"), usual);
    // Should the settings crash, the last of these ends it.
    assert_eq!(
        does("skyarch_choosing(true) skyarch_choosing(true)"),
        chosen
    );
    assert_eq!(does("timers[#timers - 1]()"), chosen);
    assert_eq!(does("timers[#timers]()"), usual);
    // Given other keys meanwhile, they are as the others.
    let new = "CTRL + F12 heard, nil, SUPER + escape heard";
    let give = r#"skyarch_choosing(true) changed = "stop = CTRL + F12" skyarch_shortcuts_read()"#;
    assert_eq!(does(give), new);
    let talk = r#"skyarch_talk_key("F9", { "SUPER + escape" })"#;
    assert_eq!(does(talk), new);
    let after = "CTRL + F12, F9, SUPER + escape";
    assert_eq!(does("skyarch_choosing(false)"), after);
}

#[test]
fn the_dictation_key_is_bound_as_the_talk_key_once_the_daemon_says_which() {
    let lua = config();
    lua.load(
        r#"
-- The keys of what is spoken, as they are bound now.
function voice()
  local all = {}
  for _, bind in ipairs(binds) do
    local what = tostring(bind.what)
    local name = what:match("ai%.skyarch:(%a+)")
    if name and bind.enabled then
      local options = bind.options
      assert(options.dont_inhibit and options.submap_universal and not options.locked)
      local left_out = {}
      for _, device in ipairs(options.device.list) do left_out[device] = true end
      assert(not options.device.inclusive and left_out["hl-virtual-keyboard-skyarchd"], name)
      all[#all + 1] = name .. " " .. bind.keys
    end
  end
  table.sort(all)
  return table.concat(all, ", ")
end
"#,
    )
    .exec()
    .unwrap();
    let after = |code: &str| -> String {
        let code = format!("{code} return voice()");
        lua.load(code).eval().unwrap()
    };
    // Super + D may be somebody's own: the daemon looks first.
    assert_eq!(after(""), "cancel SUPER + escape, talk SUPER + t");
    assert_eq!(
        after(r#"skyarch_dictation_key("SUPER + d", { "SUPER + escape" })"#),
        "cancel SUPER + escape, dictate SUPER + d, talk SUPER + t"
    );
    let right = r#"skyarch_dictation_key("Alt_R", { "SUPER + escape", "SUPER + ALT + escape" })"#;
    assert_eq!(
        after(right),
        "cancel SUPER + ALT + escape, cancel SUPER + escape, dictate Alt_R, talk SUPER + t"
    );
    // The one stays as the other changes.
    assert_eq!(
        after(r#"skyarch_talk_key("F9", { "SUPER + escape" })"#),
        "cancel SUPER + ALT + escape, cancel SUPER + escape, dictate Alt_R, talk F9"
    );
    let rests = "cancel SUPER + ALT + escape, cancel SUPER + escape";
    assert_eq!(after("skyarch_choosing(true)"), rests);
}

#[test]
fn the_power_button_and_logging_out_ask_the_shell_and_only_for_the_user() {
    let lua = config();
    let press = r#"
        ran = {}
        local function press(keys)
          local found = 0
          for _, bind in ipairs(binds) do
            if bind.keys == keys then
              found = found + 1
              -- Not on a locked computer, and not for the agent.
              assert(bind.options.description and not bind.options.locked)
              assert(not bind.options.device.inclusive)
              local left_out = {}
              for _, device in ipairs(bind.options.device.list) do left_out[device] = true end
              assert(left_out["hl-virtual-keyboard-skyarchd"])
              bind.what()
            end
          end
          assert(found == 1)
        end
        layers = { { namespace = "skyarch-wallpaper" }, { namespace = "skyarch-bar" } }
        press("XF86PowerOff")
        press("SUPER + SHIFT + M")
        -- Nobody there to ask.
        layers = {}
        press("SUPER + SHIFT + M")"#;
    lua.load(press).exec().unwrap();
    let ran: Vec<String> = lua.globals().get("ran").unwrap();
    assert_eq!(ran, ["skyarch-power menu", "skyarch-power log-out", "exit"]);
}

#[test]
fn other_keys_ask_before_logging_out_as_well_and_can_open_the_power_menu() {
    let without = whole(None, None);
    assert_eq!(shortcuts(&without).0["power-menu"], "none");
    let lua = whole(
        None,
        Some("log-out = CTRL + ALT + Delete\npower-menu = SUPER + F4"),
    );
    lua.load(
        r#"
ran, layers = {}, { { namespace = "skyarch-bar" } }
for _, keys in ipairs({ "SUPER + F4", "XF86PowerOff", "CTRL + ALT + Delete", "SUPER + SHIFT + M" }) do
  for _, bind in ipairs(binds) do
    if bind.keys == keys then
      assert(not bind.options.device.inclusive and #bind.options.device.list > 1)
      bind.what()
    end
  end
end
"#,
    )
    .exec()
    .unwrap();
    let ran: Vec<String> = lua.globals().get("ran").unwrap();
    assert_eq!(
        ran,
        [
            "skyarch-power menu",
            "skyarch-power menu",
            "skyarch-power log-out"
        ]
    );
}

#[test]
fn super_alone_opens_the_apps_menu_and_only_a_tap_does() {
    let lua = config();
    let setup = r#"
        local time = 0
        function key(code, state) heard["input.keyboard.key"](code, time, state) end
        function wait(ms) time = time + ms end
        -- As Hyprland runs a release bind.
        function let_go(name, code)
          key(code, 0)
          for _, bind in ipairs(binds) do
            if bind.keys == name and bind.options.release and bind.enabled then bind.what() end
          end
        end
        function mouse(what, release)
          for _, bind in ipairs(binds) do
            if bind.keys == what and (bind.options.release or false) == release
              and bind.options.submap_universal and bind.enabled then bind.what() end
          end
        end
        function clear() ran = {} end
        clear()"#;
    lua.load(setup).exec().unwrap();
    let taps = |code: &str| {
        lua.load(format!("clear() {code}")).exec().unwrap();
        let ran: Table = lua.globals().get("ran").unwrap();
        let all = ran.sequence_values::<String>().map(Result::unwrap);
        all.filter(|what| what == "skyarch-tap").count()
    };
    assert_eq!(taps(r#"key(133, 1) wait(90) let_go("SUPER_L", 133)"#), 1);
    assert_eq!(taps(r#"key(134, 1) wait(400) let_go("SUPER_R", 134)"#), 1);
    let not = [
        // Held for long, or with another key: also one that went to the program, or was down before.
        r#"key(133, 1) wait(401) let_go("SUPER_L", 133)"#,
        r#"key(133, 1) key(24, 1) key(24, 0) let_go("SUPER_L", 133)"#,
        r#"key(133, 1) key(24, 1) let_go("SUPER_L", 133)"#,
        r#"key(24, 1) key(133, 1) key(24, 0) let_go("SUPER_L", 133)"#,
        r#"key(133, 1) key(134, 1) let_go("SUPER_L", 133) let_go("SUPER_R", 134)"#,
        // The pointer, the wheel, and another workspace.
        r#"key(133, 1) mouse("mouse:272", false) mouse("mouse:272", true) let_go("SUPER_L", 133)"#,
        r#"mouse("mouse:272", false) key(133, 1) let_go("SUPER_L", 133) mouse("mouse:272", true)"#,
        r#"key(133, 1) mouse("mouse_down", false) let_go("SUPER_L", 133)"#,
        r#"key(133, 1) heard["workspace.active"]({}) let_go("SUPER_L", 133)"#,
        // Let go without having been pressed here.
        r#"let_go("SUPER_L", 133)"#,
    ];
    for code in not {
        assert_eq!(taps(code), 0, "{code}");
    }
    // While something asks or has the keyboard, and again once it has gone.
    let tap = r#"key(133, 1) let_go("SUPER_L", 133)"#;
    for over in [
        "approval",
        "question",
        "conversation",
        "password",
        "picture",
        "screenshot",
    ] {
        let layer = format!(r#"({{ namespace = "skyarch-{over}" }})"#);
        assert_eq!(taps(&format!(r#"heard["layer.opened"]{layer} {tap}"#)), 0);
        assert_eq!(taps(&format!(r#"heard["layer.closed"]{layer} {tap}"#)), 1);
    }
    let menu = r#"heard["layer.opened"]({ namespace = "skyarch-apps" })"#;
    assert_eq!(taps(&format!("{menu} {tap}")), 1, "it closes it");
}

#[test]
fn a_programs_latest_window_is_known() {
    let lua = with_starts();
    let latest = |code: &str| -> String {
        lua.load(format!(
            r#"hl.dsp.window.tag = function(o)
              local kept = {{}}
              for _, tag in ipairs(o.window.tags) do
                if tag ~= o.tag:sub(2) then kept[#kept + 1] = tag end
              end
              if o.tag:sub(1, 1) == "+" then kept[#kept + 1] = o.tag:sub(2) end
              o.window.tags = kept
              return ""
            end
            {code}
            local names = ""
            for _, window in ipairs(all) do
              for _, tag in ipairs(window.tags) do
                if tag == "skyarch-latest" then names = names .. window.address end
              end
            end
            return names"#
        ))
        .eval()
        .unwrap()
    };
    assert_eq!(
        latest(r#"ran = {} opens("a", "app", "1", 7) opens("x", "other", "1", 8)"#),
        "ax"
    );
    assert_eq!(
        latest(r#"opens("b", "app", "2", 7)"#),
        "xb",
        "one for each process"
    );
    // The first focus of one that opened out of sight is no sure sign, the next one is.
    let to = |window: u8| format!(r#"pass(1000) heard["window.active"](all[{window}])"#);
    assert_eq!(latest(&to(1)), "x");
    assert_eq!(latest(&to(2)), "x");
    assert_eq!(latest(&to(1)), "ax");
}

#[test]
fn a_tap_of_super_can_be_another_shortcuts_or_nobodys() {
    let tap = r#"
ran = {}
local function tap(ms)
  heard["input.keyboard.key"](133, 0, 1)
  heard["input.keyboard.key"](133, ms, 0)
  for _, bind in ipairs(binds) do
    if bind.keys == "SUPER_L" and bind.enabled then bind.what() end
  end
end
tap(90)
tap(900)
heard["layer.opened"]({ namespace = "skyarch-approval" })
tap(90)
heard["layer.closed"]({ namespace = "skyarch-approval" })
return table.concat(ran, ", ")"#;
    let does = |changed: &str| -> String {
        let lua = whole(None, Some(changed));
        lua.load(tap).eval().unwrap()
    };
    assert_eq!(does(""), "skyarch-tap");
    assert_eq!(does("apps = SUPER + a"), "");
    let other = "apps = SUPER + a\npower-menu = SUPER";
    assert_eq!(does(other), "skyarch-power menu");
    let own = "apps = SUPER + a\nopen firefox.desktop = SUPER";
    assert_eq!(does(own), "skyarch-open firefox.desktop");
    // One that is a command, and does something else before.
    assert!(does("apps = none\nlock = SUPER").contains("skyarch-lock.service"));
    // Given away while something is over it, it stays off until that has gone.
    let lua = whole(None, None);
    let on: bool = lua
        .load(
            r#"
heard["layer.opened"]({ namespace = "skyarch-approval" })
ran, changed = {}, "apps = SUPER + a\npower-menu = SUPER"
skyarch_shortcuts_read()
for _, bind in ipairs(binds) do
  if bind.keys == "SUPER_L" and bind.enabled then return true end
end
return false"#,
        )
        .eval()
        .unwrap();
    assert!(!on);
}

#[test]
fn an_own_build_sees_the_screen_only_in_a_session_that_began_with_it() {
    let allowed = |files: &str| -> (String, Option<String>) {
        let lua = Lua::new();
        lua.load(HYPRLAND).exec().unwrap();
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/hypr/skyarch.lua");
        let module = std::fs::read_to_string(path).unwrap();
        lua.globals().set("module", module).unwrap();
        lua.load(format!("files = {{ {files} }}")).exec().unwrap();
        lua.load(
            r#"
            local allowed = {}
            local has = {
              HOME = "/home/me", XDG_RUNTIME_DIR = "/run/user/7", HYPRLAND_INSTANCE_SIGNATURE = "sig",
            }
            os.getenv = function(name) return has[name] end
            hl.permission = function(path) allowed[#allowed + 1] = path end
            own_build = function(path, mode)
              if mode == "w" then
                return { write = function(_, said) files[path] = said end, close = function() end }
              end
              return files[path] and { read = function() return files[path] end, close = function() end }
            end
            load(module, "skyarch.lua")().setup()
            return table.concat(allowed, "\n"), files["/run/user/7/hypr/sig/skyarch-own"]
            "#,
        )
        .eval()
        .unwrap()
    };
    let own = r"/home/me/\.local/share/skyarch/own/builds/[0-9a-f]+/bin/skyarchd";
    let chosen = r#"["/home/me/.local/share/skyarch/own/on/build.json"] = "{}""#;
    let (none, said) = allowed("");
    assert!(!none.contains("/own/"), "{none}");
    assert_eq!(said.as_deref(), Some("no"));
    let (now, said) = allowed(chosen);
    assert!(now.lines().any(|path| path == own), "{now}");
    assert!(now.lines().any(|path| path == "/usr/bin/skyarchd"), "{now}");
    assert_eq!(said.as_deref(), Some("yes"));
    // Chosen later, when Hyprland reads its configuration again: not in this session.
    let later = format!(r#"["/run/user/7/hypr/sig/skyarch-own"] = "no", {chosen}"#);
    assert!(!allowed(&later).0.contains("/own/"));
}

/// Windows that Super + V floats and tiles, and the rules for those that open. One opens with `opens(class, itself)`,
/// where `itself` is that it floats anyway; what became of it is `shows`.
const FLOATS: &str = r#"
ruled = {}
hl.window_rule = function(rule)
  ruled[rule.name] = rule
  rule.on = true
  return { set_enabled = function(_, on) rule.on = on end }
end
hl.dsp.window.float = function(o) return function()
  o.window.floating = not o.window.floating
  if o.window.floating then
    o.window.size = floats_with or { x = 2000, y = 1200 }
    o.window.at = { x = tile.x - o.window.size.x / 2, y = tile.y - o.window.size.y / 2 }
  end
end end
tile = { x = 750, y = 520 } -- the middle of the tile that floats
hl.dsp.window.move = function(o) return function() if o.x then o.window.at = { x = o.x, y = o.y } end end end
hl.dsp.window.resize = function(o) return function() o.window.size = { x = o.x, y = o.y } end end
hl.dsp.window.center = function() return function() end end
hl.dsp.window.tag = function(o) return function()
  if o.tag:sub(1, 1) == "+" then table.insert(o.window.tags, o.tag:sub(2)) end
end end
hl.dispatch = function(f) if type(f) == "function" then f() end end
hl.get_windows = function() return {} end
hl.get_active_window = function() return active end
local count = 0
function opens(class, itself)
  count = count + 1
  local quoted = "^" .. class:gsub("%.", "\\.") .. "$"
  local window = { address = "w" .. count, class = class, initial_class = class, floating = itself or false, tags = {},
    fullscreen = 0, size = { x = 700, y = 500 }, at = { x = 10, y = 50 }, monitor = { x = 0, y = 0, width = 3000, height = 2000, scale = 2, transform = 0,
      reserved = { left = 0, top = 40, right = 0, bottom = 0 } } }
  local floats
  for _, rule in pairs(ruled) do
    if rule.on and rule.match.class == quoted and rule.match.float == window.floating then
      floats = floats or rule.float
      if rule.tag then table.insert(window.tags, rule.tag:sub(2) .. "*") end
    end
  end
  window.floating = floats or window.floating
  heard["window.open_early"](window)
  heard["window.open"](window)
  active = window
  return window
end
function closes(window) heard["window.close"](window) end
"#;

/// What `code` returns, in a session that starts with `file` as what was remembered.
fn floats(file: Option<&str>, code: &str) -> (String, Option<String>) {
    let lua = Lua::new();
    lua.load(HYPRLAND).exec().unwrap();
    lua.globals().set("floating_file", file).unwrap();
    lua.load(FLOATS).exec().unwrap();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/hypr/skyarch.lua");
    let module: Table = lua
        .load(std::fs::read_to_string(path).unwrap())
        .eval()
        .unwrap();
    let set_up: Function = module.get("setup").unwrap();
    set_up.call::<()>(()).unwrap();
    let press = lua
        .create_function(|lua, ()| {
            pressed(lua, "SUPER + V", false);
            Ok(())
        })
        .unwrap();
    lua.globals().set("press", press).unwrap();
    let shows = "local function shows(w) return w.floating and 'floats' or 'tile' end\n";
    let said = lua.load(format!("{shows}{code}")).eval().unwrap();
    (said, lua.globals().get("floating_file").unwrap())
}

#[test]
fn an_app_opens_floating_or_as_a_tile_as_it_was_chosen_last() {
    let settings = "ai.skyarch.Settings";
    let choose = r#"local a = opens("ai.skyarch.Settings") local first = shows(a) press()
        assert(a.size.x == 1350 and a.size.y == 850, "it leaves the screen")
        return first .. " " .. shows(opens("ai.skyarch.Settings")) .. " " .. shows(opens("other"))"#;
    let (said, file) = floats(None, choose);
    assert_eq!(said, "tile floats tile");
    assert_eq!(file.as_deref(), Some("0x0 ai.skyarch.Settings\n"));
    // After signing out, with the size that the person gave it; closed as it opened, nothing is written.
    let resize = r#"local a = opens("ai.skyarch.Settings") closes(a) assert(not writes)
        a = opens("ai.skyarch.Settings") a.size = { x = 640, y = 480 } closes(a)
        return ruled["skyarch-floats ai.skyarch.Settings"].size[1]"#;
    let (said, file) = floats(file.as_deref(), resize);
    assert_eq!(said, "min(640,monitor_w*0.9)");
    assert_eq!(file, Some(format!("640x480 {settings}\n")));
    // Tiled again it is as if nothing had been chosen.
    let back = r#"opens("ai.skyarch.Settings") press() return shows(opens("ai.skyarch.Settings"))"#;
    let (said, file) = floats(file.as_deref(), back);
    assert_eq!((said.as_str(), file.as_deref()), ("tile", Some("")));
}

#[test]
fn a_window_that_leaves_the_layout_stays_on_the_screen() {
    // The middle of its tile, the size it floats with, and where it has to be then. 1500×1000 with a bar of 40.
    for (tile, size, at) in [
        ("x = 750, y = 520", "x = 600, y = 400", "450 320"), // in the middle: where Hyprland puts it
        ("x = 370, y = 280", "x = 900, y = 700", "10 50"),
        ("x = 1130, y = 760", "x = 900, y = 700", "590 290"),
        ("x = 1130, y = 520", "x = 900, y = 600", "590 220"),
    ] {
        let code = format!(
            r#"tile = {{ {tile} }} floats_with = {{ {size} }} local a = opens("app") press()
            return ("%d %d"):format(a.at.x, a.at.y)"#
        );
        assert_eq!(floats(None, &code).0, at, "{tile} {size}");
    }
    // On a second screen, to the right of the first and turned on its side: 1000×1500.
    let second = r#"local a = opens("app") a.monitor.x = 1500 a.monitor.transform = 1
        tile = { x = 2300, y = 1300 } floats_with = { x = 800, y = 600 } press()
        return ("%d %d"):format(a.at.x, a.at.y)"#;
    assert_eq!(floats(None, second).0, "1690 890");
}

#[test]
fn only_the_key_on_a_window_that_opened_as_a_tile_is_a_choice() {
    // A dialog, also one of an application that floats, and the shell's own windows.
    for code in [
        r#"opens("app", true) press() return shows(active)"#,
        r#"opens("app", true) press() press() return shows(active)"#,
        r#"opens("ai.skyarch.Shell") press() return shows(active)"#,
        r#"opens("") press() return shows(active)"#,
        r#"opens("app").floating = true closes(active) return shows(active)"#,
        "active = nil press() return ''",
    ] {
        assert_eq!(floats(None, code).1, None, "{code}");
    }
    let kept = Some("0x0 app\n");
    let dialog = r#"local dialog = opens("app", true) press() closes(dialog)
        dialog = opens("app", true) dialog.size = { x = 200, y = 100 } closes(dialog)
        return shows(opens("app"))"#;
    let (said, file) = floats(kept, dialog);
    assert_eq!((said.as_str(), file.as_deref()), ("floats", kept));
}

#[test]
fn a_broken_file_of_floating_windows_is_nothing_remembered() {
    let opens = r#"return shows(opens("app")) .. " " .. shows(opens("good"))"#;
    for file in ["", "\0\0\u{1}", "app\n", "x app", "9999999x1 app", "0x0 "] {
        assert_eq!(floats(Some(file), opens).0, "tile tile", "{file:?}");
    }
    assert_eq!(
        floats(Some("nonsense\n800x600 good\n"), opens).0,
        "tile floats"
    );
}

/// Windows beside each other on workspace 2. `close()` and `back()` press the keys and give what the shell was told,
/// `passes(ms)` lets time go by, and `knows` is the shell's answer to what runs in a window.
const CLOSES: &str = r#"
said, asked, now, pointer = {}, {}, 0, { x = 5, y = 5 }
local all, due = {}, {}
local monitor = { name = "ONE", width = 1000, height = 600, scale = 1, x = 0, y = 0, transform = 0,
  reserved = { left = 0, top = 0, right = 0, bottom = 0 } }
local function space(name) return { addressable_name = name, name = name, tiled_layout = "dwindle" } end
-- The tiles of workspace 2 in a row, as wide as they were made.
local function lay_out()
  local there, whole, x = {}, 0, 1
  for _, w in ipairs(all) do
    if w.workspace.name == "2" and not w.floating then there[#there + 1] = w whole = whole + w.wide end
  end
  for _, w in ipairs(there) do
    local wide = math.floor((1000 - 10 * (#there - 1)) * w.wide / whole)
    w.at, w.size = { x = x, y = 1 }, { x = wide - 2, y = 598 }
    x = x + wide + 10
  end
end
function opens(name, more)
  local w = { address = "0x" .. name, class = "app." .. name, title = name, pid = name, stable_id = name, tags = {},
    mapped = true, hidden = false, floating = false, fullscreen = 0, pinned = false, workspace = space("2"),
    monitor = monitor, wide = 1 }
  for key, value in pairs(more or {}) do w[key] = value end
  all[#all + 1] = w
  lay_out()
  if not w.at then w.at, w.size = { x = 100, y = 100 }, { x = 300, y = 200 } end
  heard["window.open"](w)
  return w
end
function goes(w)
  heard["window.close"](w)
  for i, other in ipairs(all) do if other == w then table.remove(all, i) break end end
  if active == w then active = nil end
  lay_out()
end
function focus(w, reason) active = w heard["window.active"](w, reason or 2) end
local function find(address)
  for _, w in ipairs(all) do if "address:" .. w.address == address then return w end end
end
hl.timer = function(f, when) due[#due + 1] = { at = now + when.timeout, f = f } end
function passes(ms)
  now = now + ms
  local before = due
  due = {}
  for _, one in ipairs(before) do if one.at <= now then one.f() else due[#due + 1] = one end end
end
hl.window_rule = function() return { set_enabled = function() end } end
hl.get_windows = function() return { table.unpack(all) } end
hl.get_window = find
hl.get_active_window = function() return active end
hl.get_active_workspace = function() return space(here or "2") end
hl.get_active_special_workspace = function() return nil end
hl.get_workspace = space
hl.get_config = function() return 1 end
hl.get_cursor_pos = function() return { x = pointer.x, y = pointer.y } end
hl.dispatch = function(what) if type(what) == "function" then what() end end
hl.dsp.event = function(data) return function()
  local words = data:match("^skyarch%-close (.*)$")
  if not words then return end
  local address = words:match("^look\t(%S+)")
  if address then
    if knows then skyarch_close_known(address, table.unpack(knows)) end
  else
    said[#said + 1] = (words:gsub("\t", " "):gsub(" +$", ""))
  end
end end
hl.dsp.focus = function(o) return function() if o.window then focus(find(o.window), 4) else here = o.workspace end end end
hl.dsp.window.close = function(o) return function() asked[#asked + 1] = o.window.title .. "@" .. o.window.workspace.name end end
hl.dsp.window.move = function(o) return function()
  if o.x then o.window.at = { x = o.x, y = o.y } end
  if not o.workspace then return end
  o.window.workspace = space(o.workspace)
  if active == o.window and o.follow == false then active = nil end
  lay_out()
  heard["window.move_to_workspace"](o.window, o.window.workspace)
end end
hl.dsp.window.float = function(o) return function() o.window.floating = o.action == "enable" lay_out() end end
hl.dsp.window.resize = function(o) return function() o.window.size = { x = o.x, y = o.y } end end
hl.dsp.window.fullscreen = function(o) return function()
  o.window.fullscreen = o.action == "set" and (o.mode == "maximized" and 1 or 2) or 0
end end
hl.dsp.window.pin = function(o) return function() o.window.pinned = o.action == "on" end end
"#;

/// What `code` returns, with the configuration set up over [`CLOSES`]; `before` runs ahead of that.
fn closing(before: &str, code: &str) -> String {
    let lua = Lua::new();
    lua.load(HYPRLAND).exec().unwrap();
    lua.load(CLOSES).exec().unwrap();
    lua.load(before).exec().unwrap();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/hypr/skyarch.lua");
    let module = std::fs::read_to_string(path).unwrap();
    lua.globals().set("module", module).unwrap();
    let press = lua
        .create_function(|lua, keys: String| {
            let code = "ran = {} for _, b in ipairs({ table.unpack(binds) }) do if b.keys == ... then b.what() end end";
            lua.load(code).call::<()>(keys)
        })
        .unwrap();
    lua.globals().set("press", press).unwrap();
    lua.load(format!(
        r#"
        local skyarch = load(module, "skyarch.lua")()
        skyarch.bind("close", {{ group = "windows", description = "Close the window", keys = "SUPER + C", run = "plain" }})
        skyarch.setup()
        knows = {{ "", "" }}
        local function tells() local all = table.concat(said, ", ") said = {{}} return all end
        local function close() said = {{}} press("SUPER + C") return tells() end
        local function back() said = {{}} press("SUPER + SHIFT + W") return tells() end
        {code}"#
    ))
    .eval()
    .unwrap()
}

#[test]
fn a_closed_window_is_away_at_once_and_asked_to_close_after_a_while() {
    let said = closing(
        "",
        r#"local a, b = opens("a", { wide = 3 }), opens("b") focus(a)
        local gone = close()
        assert(a.workspace.name == "special:closing-2-a" and b.size.x == 998)
        passes(19000) assert(#asked == 0)
        passes(1000) assert(asked[1] == "a@special:closing-2-a" and #asked == 1)
        goes(a)
        return gone .. "; " .. tells()"#,
    );
    assert_eq!(said, "gone 0xa app.a; closed 0xa");
}

#[test]
fn the_key_brings_the_last_back_where_it_was() {
    let said = closing(
        "",
        r#"local a, b = opens("a", { wide = 3 }), opens("b") focus(a)
        local tree
        skyarch_windows.arrange = function(one) tree = one end
        close() focus(b) close() passes(3000)
        assert(back() == "back 0xb" and active == b and b.workspace.name == "2" and a.workspace.name ~= "2")
        assert(back() == "back 0xa" and active == a and a.workspace.name == "2")
        assert(tree[1] == "row" and tree[3] == "0xa" and tree[4] == "0xb")
        passes(60000) assert(#asked == 0, "it isn't closed any more")
        -- Floating and pinned, from another workspace.
        local f = opens("f", { floating = true, pinned = true }) f.at = { x = 33, y = 44 } focus(f) close()
        assert(not f.pinned) f.at = { x = 0, y = 0 } here = "5" back()
        assert(f.pinned and f.at.x == 33 and f.workspace.name == "2")
        return ("%.2f"):format(tree[2])"#,
    );
    assert_eq!(said, "0.75");
}

#[test]
fn what_doesnt_close_comes_back_by_itself_and_takes_no_focus() {
    let said = closing(
        "",
        r#"local a, b = opens("a"), opens("b") focus(a) close() focus(b)
        passes(20000) passes(1900) assert(a.workspace.name ~= "2") passes(100)
        assert(a.workspace.name == "2" and active == b)
        local first = tells()
        -- It asked: the next time that is in its place.
        focus(a) assert(close() == "" and asked[2] == "a@2")
        -- One whose dialog opens is back with it at once. Nothing had the focus, where the person is.
        focus(b) close() passes(20000)
        local d = opens("d", { pid = b.pid, class = "", floating = true, workspace = b.workspace })
        assert(b.workspace.name == "2" and d.workspace.name == "2" and active == b)
        return first .. "; " .. tells()"#,
    );
    assert_eq!(said, "asks 0xa; back 0xb");
}

#[test]
fn what_is_known_to_be_open_is_asked_in_its_place() {
    let said = closing(
        "",
        r#"local all = {}
        for i, title in ipairs({ "*a.txt - Editor", "a.txt* - Editor", "● main.rs - code", "a.rs • - Kate" }) do
          local w = opens("w" .. i, { title = title }) focus(w)
          assert(close() == "" and #asked == i, title)
        end
        for i, title in ipairs({ "2 * 3 = 6", "Song • Album", "a-b", "*", "" }) do
          local w = opens("v" .. i, { title = title }) focus(w)
          assert(close():match("^gone"), title)
        end
        -- A dialog is answered.
        focus(opens("e", { tags = { "skyarch-dialog*" } })) assert(close() == "" and #asked == 5)
        -- A command runs: only the second time, and then it waits as all do.
        knows = { "runs", "make" }
        local t = opens("t") focus(t) all[1] = close() assert(t.workspace.name == "2") all[2] = close()
        -- The microphone: it doesn't go on hearing out of sight. Too late is again the first time.
        knows = { "hears", "" }
        local c = opens("c") focus(c) all[3] = close() assert(#asked == 5) assert(close() == "" and #asked == 6)
        all[4] = close() passes(4000) all[5] = close() passes(4000)
        -- From a menu.
        skyarch_close(c.address) all[6] = tells()
        -- A shell that doesn't answer is no reason.
        knows = nil
        focus(opens("n")) assert(close() == "") passes(250) all[7] = tells()
        return table.concat(all, "\n")"#,
    );
    let hears = "sure 0xc app.c keys hears";
    let all = [
        "sure 0xt app.t keys runs make",
        "gone 0xt app.t",
        hears,
        hears,
        hears,
        "sure 0xc app.c  hears",
        "gone 0xn app.n",
    ];
    assert_eq!(said, all.join("\n"));
}

#[test]
fn a_window_that_only_the_pointer_chose_takes_the_keys_twice() {
    let said = closing(
        "",
        r#"local a, b = opens("a"), opens("b") focus(b)
        local all = {}
        local function hover(w) pointer = { x = pointer.x + 90, y = 5 } focus(w, 1) end
        local function key(code) heard["input.keyboard.key"](code, 0, 1) heard["input.keyboard.key"](code, 0, 0) end
        hover(a) all[1] = close() assert(set["decoration.glow.enabled"]) passes(1200) assert(not set["decoration.glow.enabled"])
        all[2] = close() back()
        -- Super and Shift are no word to the window. A key, a click, or a choice of another kind is.
        hover(b) key(133) key(50) all[3] = close() passes(4000)
        hover(a) key(38) all[4] = close() back()
        hover(b) press("mouse:272") all[5] = close() back()
        hover(a) focus(a) all[6] = close() back()
        -- One that came under a pointer that rests, as the window over it closed.
        focus(b) focus(a, 1) all[7] = close()
        return table.concat(all, "\n")"#,
    );
    let all = [
        "sure 0xa app.a keys",
        "gone 0xa app.a",
        "sure 0xb app.b keys",
        "gone 0xa app.a",
        "gone 0xb app.b",
        "gone 0xa app.a",
        "gone 0xa app.a",
    ];
    assert_eq!(said, all.join("\n"));
}

#[test]
fn a_window_that_has_closed_is_opened_again_at_its_place() {
    let said = closing(
        "",
        r#"local a = opens("a", { floating = true }) opens("b") a.at = { x = 40, y = 50 }
        goes(a) here = "7"
        local reopen = back() assert(here == "2")
        local new = opens("new", { class = "app.a" })
        assert(new.floating and new.at.x == 40)
        -- Only so many; the shell's own windows and dialogs not at all.
        for i = 1, 12 do goes(opens("n" .. i)) end
        goes(opens("s", { class = "ai.skyarch.Shell" })) goes(opens("e", { class = "" }))
        local count = 0
        while back() ~= "none" do count = count + 1 end
        return reopen .. "; " .. count"#,
    );
    assert_eq!(said, "reopen app.a; 10");
}

#[test]
fn no_window_stays_lost_where_the_closed_ones_wait() {
    // The configuration is read again, or the session ends.
    let said = closing(
        "",
        r#"local a, b = opens("a"), opens("b") focus(a) close() focus(b) close()
        heard["config.unload"]()
        assert(a.workspace.name == "2" and b.workspace.name == "2")
        passes(60000) assert(#asked == 0)
        return tells()"#,
    );
    assert_eq!(said, "back 0xa, back 0xb");
    // Some are there as it starts, though none should.
    let before = r#"a = { address = "0xa", class = "app", title = "a", tags = {}, mapped = true, floating = true, fullscreen = 0,
        workspace = { addressable_name = "special:closing-3-a", name = "" } }
        hl.get_windows = function() return { a } end"#;
    assert_eq!(closing(before, "return a.workspace.name"), "3");
}

#[test]
fn whatever_brings_one_that_waits_ends_its_waiting() {
    let said = closing(
        "",
        r#"local a = opens("a") opens("b") focus(a) close()
        -- Its application, or the dock.
        heard["workspace.special_active"](a.workspace, a.monitor)
        assert(a.workspace.name == "2" and active == a)
        local first = tells() close()
        hl.dsp.window.move({ workspace = "4", window = a })()
        passes(60000) assert(#asked == 0 and a.workspace.name == "4")
        return first .. "; " .. tells()"#,
    );
    assert_eq!(said, "back 0xa; back 0xa");
}

#[test]
fn the_tour_hears_of_one_shortcut_and_of_no_other() {
    let said = closing(
        "",
        r#"local a = opens("a") focus(a)
        local function count() local n = 0 for _, b in ipairs(binds) do if b.keys == "SUPER + C" then n = n + 1 end end return n end
        local before, heard, event = count(), {}, hl.dsp.event
        hl.dsp.event = function(data) heard[#heard + 1] = data return event(data) end
        skyarch_tour("close")
        assert(count() == before + 1)
        local mine
        for _, b in ipairs(binds) do if b.keys == "SUPER + C" then mine = b end end
        assert(mine.options.non_consuming and mine.options.device.inclusive == false and #mine.options.device.list > 0)
        close()
        assert(a.workspace.name == "special:closing-2-a", "it closes all the same")
        assert(heard[#heard] == "skyarch-tour close")
        -- Another one, and none.
        skyarch_tour("reopen") assert(count() == before)
        back()
        local mine = {}
        for _, data in ipairs(heard) do if data:match("^skyarch%-tour") then mine[#mine + 1] = data end end
        assert(table.concat(mine, ", ") == "skyarch-tour close, skyarch-tour reopen", table.concat(mine, ", "))
        skyarch_tour("nothing of that name")
        skyarch_tour() assert(count() == before)
        return "ok""#,
    );
    assert_eq!(said, "ok");
}

#[test]
fn a_window_to_practise_on_waits_longer() {
    let said = closing(
        "",
        r#"local a, b = opens("a"), opens("b") a.tags = { "skyarch-practice*" }
        focus(a) close() focus(b) close()
        passes(20000) assert(#asked == 1 and asked[1]:match("^b@"))
        passes(570000) assert(#asked == 1)
        return "ok""#,
    );
    assert_eq!(said, "ok");
}
