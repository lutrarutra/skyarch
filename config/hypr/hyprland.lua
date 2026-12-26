-- skyarch's Hyprland, installed as /etc/xdg/hypr/hyprland.lua. Hyprland reads it for every account
-- without a ~/.config/hypr/hyprland.lua of its own. To change something, write that file and load
-- this one first, then add yours below it:
--
--   require("/etc/xdg/hypr/hyprland.lua")
--
-- Key bindings and rules start from Hyprland's example config (BSD-3-Clause, hyprwm), so what its
-- documentation says about them holds here. What the agent and the shell need, and how windows
-- look, is in /usr/share/skyarch/hypr/skyarch.lua, set up at the end.

-- First of all: from here on programs need permission to capture the screen, also when something
-- further down fails. skyarch.lua says which ones have it.
hl.config({ ecosystem = { enforce_permissions = true } })

-- A file that loads this one can name another build of skyarch first, as `cargo xtask deploy` does:
--   skyarch_build = { module = "…/skyarch.lua", daemon = "…/skyarchd", shell = "…/skyarch-shell" }
local build = skyarch_build or {}
local loaded, skyarch = pcall(require, build.module or "/usr/share/skyarch/hypr/skyarch.lua")

-- skyarch's shortcuts have names, by which Settings, Shortcuts changes their keys (skyarch.lua says how). Should that
-- file be broken, those with one key each work all the same.
local bind = loaded and skyarch.bind or function(_, what)
  for keys in what.keys:gmatch("[^,]+") do
    if what.run then
      hl.bind(keys, what.run, what.flags)
    end
  end
end

-- The default terminal (Settings, Default apps); kitty where nothing can tell which that is.
local terminal = "if command -v xdg-terminal-exec >/dev/null; then exec xdg-terminal-exec; else exec kitty; fi"
local files = 'xdg-open "$HOME"' -- the default file manager

-- The keyboard layout chosen for this computer (/etc/vconsole.conf, kept by systemd-localed:
-- localectl set-x11-keymap). US when none is.
local function keyboard()
  local xkb = {}
  local file = io.open("/etc/vconsole.conf", "r")
  if file then
    for line in file:lines() do
      local key, value = line:match("^%s*XKB(%u+)%s*=%s*(.-)%s*$")
      if key then
        xkb[key] = value:gsub("^(['\"])(.*)%1$", "%2")
      end
    end
    file:close()
  end
  return xkb
end

local xkb = keyboard()

hl.monitor({ output = "", mode = "preferred", position = "auto", scale = "auto" })

hl.env("XCURSOR_SIZE", "24")
hl.env("HYPRCURSOR_SIZE", "24")

hl.config({
  general = {
    layout = "dwindle",
  },
  dwindle = {
    preserve_split = true,
    -- A window dropped on another goes to the side of it that the pointer is nearest to.
    precise_mouse_move = true,
  },
  input = {
    kb_layout = xkb.LAYOUT or "us",
    kb_variant = xkb.VARIANT or "",
    kb_model = xkb.MODEL or "",
    kb_options = xkb.OPTIONS or "",
    follow_mouse = 1,
    touchpad = {
      natural_scroll = true,
    },
  },
})

-- A new window takes half of a tile that isn't in use, so the one that is stays as it is (a patch of hyprland-skyarch;
-- without it the one in use is halved, and so it is with false).
if hl.get_config("dwindle.split_unfocused") ~= nil then
  hl.config({ dwindle = { split_unfocused = true } })
end

hl.gesture({ fingers = 3, direction = "horizontal", action = "workspace" })
-- Tuned by hand on a MacBook's trackpad. The fingers go twice as far as by default for the same way on the
-- screen, but a fifth of it is enough to switch, or a flick; and a start in the wrong direction can be put right.
hl.config({
  gestures = {
    workspace_swipe_distance = 600,
    workspace_swipe_cancel_ratio = 0.2,
    workspace_swipe_min_speed_to_force = 15,
    workspace_swipe_direction_lock = false,
  },
})

-- Windows and layers appear quickly and leave faster.
hl.curve("easeOutQuint", { type = "bezier", points = { {0.23, 1}, {0.32, 1} } })
hl.curve("almostLinear", { type = "bezier", points = { {0.5, 0.5}, {0.75, 1} } })
hl.curve("linear", { type = "bezier", points = { {0, 0}, {1, 1} } })
hl.curve("easy", { type = "spring", mass = 1, stiffness = 238.1191, damping = 24.21279333 })
hl.animation({ leaf = "windows", enabled = true, speed = 4.79, spring = "easy" })
hl.animation({ leaf = "windowsIn", enabled = true, speed = 4.1, spring = "easy", style = "popin 87%" })
hl.animation({ leaf = "windowsOut", enabled = true, speed = 1.49, bezier = "linear", style = "popin 87%" })
hl.animation({ leaf = "fadeIn", enabled = true, speed = 1.73, bezier = "almostLinear" })
hl.animation({ leaf = "fadeOut", enabled = true, speed = 1.46, bezier = "almostLinear" })
hl.animation({ leaf = "layers", enabled = true, speed = 3.81, bezier = "easeOutQuint" })
hl.animation({ leaf = "layersIn", enabled = true, speed = 4, bezier = "easeOutQuint", style = "fade" })
hl.animation({ leaf = "layersOut", enabled = true, speed = 1.5, bezier = "linear", style = "fade" })

-- Programs and windows.
bind("terminal", {
  group = "apps", description = "Open a terminal", needed = true,
  keys = "SUPER + Q", run = hl.dsp.exec_cmd(terminal),
})
bind("files", { group = "apps", description = "Open your files", keys = "SUPER + E", run = hl.dsp.exec_cmd(files) })
bind("close", {
  group = "windows", description = "Close the window", needed = true,
  keys = "SUPER + C", run = hl.dsp.window.close(),
})
bind("float", {
  group = "windows", description = "Let the window float, or tile it",
  keys = "SUPER + V", run = hl.dsp.window.float({ action = "toggle" }),
})
bind("split", { group = "windows", description = "Turn the split", keys = "SUPER + J", run = hl.dsp.layout("togglesplit") })
-- Super + M hides the window. Before this logs out the shell asks, once it runs (both in skyarch.lua).
bind("log-out", {
  group = "desktop", description = "Log out", needed = true,
  keys = "SUPER + SHIFT + M", run = hl.dsp.exec_cmd("hyprctl dispatch 'hl.dsp.exit()'"),
})

bind("focus", {
  group = "windows", description = "Go to the window on that side", keys = "SUPER + arrows",
  each = function(i)
    local direction = ({ "left", "right", "up", "down" })[i]
    return hl.dsp.focus({ direction = direction }), "Go to the window " .. ({ "on the left", "on the right", "above", "below" })[i]
  end,
})

-- Workspaces 1 to 10 (10 is the 0 key), and one that slides in over the others.
bind("workspace", {
  group = "workspaces", description = "Go to workspace 1 to 10", keys = "SUPER + digits",
  each = function(i) return hl.dsp.focus({ workspace = i }), "Go to workspace " .. i end,
})
bind("move-to-workspace", {
  group = "workspaces", description = "Move the window to workspace 1 to 10", keys = "SUPER + SHIFT + digits",
  each = function(i) return hl.dsp.window.move({ workspace = i }), "Move the window to workspace " .. i end,
})
bind("drawer", {
  group = "workspaces", description = "Show or hide the workspace that slides in over the others",
  keys = "SUPER + S", run = hl.dsp.workspace.toggle_special("magic"),
})
bind("move-to-drawer", {
  group = "workspaces", description = "Move the window to the workspace that slides in",
  keys = "SUPER + SHIFT + S", run = hl.dsp.window.move({ workspace = "special:magic" }),
})
bind("workspace-wheel", {
  group = "workspaces", description = "Go through the workspaces with the wheel", keys = "SUPER + wheel",
  each = function(i)
    return hl.dsp.focus({ workspace = i == 1 and "e+1" or "e-1" }), i == 1 and "Go to the next workspace" or "Go to the workspace before"
  end,
})

-- Volume, brightness and playback keys, on the lock screen too.
local function media(name, description, keys, command, repeating)
  bind(name, {
    group = "sound", description = description, keys = keys, run = hl.dsp.exec_cmd(command),
    flags = { locked = true, repeating = repeating or false },
  })
end
media("volume-up", "Louder", "XF86AudioRaiseVolume", "wpctl set-volume -l 1 @DEFAULT_AUDIO_SINK@ 5%+", true)
media("volume-down", "Quieter", "XF86AudioLowerVolume", "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-", true)
media("mute", "Mute the sound, or turn it on again", "XF86AudioMute", "wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle")
media("mute-microphone", "Mute the microphone, or turn it on again", "XF86AudioMicMute", "wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle")
media("brightness-up", "Brighter screen", "XF86MonBrightnessUp", "brightnessctl -e4 -n2 set 5%+", true)
media("brightness-down", "Darker screen", "XF86MonBrightnessDown", "brightnessctl -e4 -n2 set 5%-", true)
-- The light under the keys, also with Shift and the screen's keys: a MacBook of 2021 or later has none for it.
media("keyboard-light-up", "Brighter keyboard light", "XF86KbdBrightnessUp, SHIFT + XF86MonBrightnessUp",
  "brightnessctl -d '*kbd_backlight' set 10%+", true)
media("keyboard-light-down", "Darker keyboard light", "XF86KbdBrightnessDown, SHIFT + XF86MonBrightnessDown",
  "brightnessctl -d '*kbd_backlight' set 10%-", true)
media("play", "Play or pause", "XF86AudioPlay, XF86AudioPause", "playerctl play-pause")
media("next", "Next track", "XF86AudioNext", "playerctl next")
media("previous", "Previous track", "XF86AudioPrev", "playerctl previous")

-- Windows don't get to maximize themselves, and XWayland's drag icons don't take the focus.
hl.window_rule({ name = "suppress-maximize-events", match = { class = ".*" }, suppress_event = "maximize" })
hl.window_rule({
  name = "fix-xwayland-drags",
  match = { class = "^$", title = "^$", xwayland = true, float = true, fullscreen = false, pin = false },
  no_focus = true,
})

-- Only where they are: what this kind of machine needs, from its own package (skyarch-hw-…), and
-- what the live medium does. The keys that these change are new defaults, which the user's own win over.
local function hardware()
  for _, name in ipairs({ "hardware", "medium" }) do
    local path = "/usr/share/skyarch/hypr/" .. name .. ".lua"
    local file = io.open(path, "r")
    if file then
      file:close()
      require(path)
    end
  end
end
if loaded and skyarch.with_defaults_of then
  skyarch.with_defaults_of(hardware)
else
  hardware()
end

if not loaded then
  error(skyarch, 0)
end
skyarch.setup(build)
