-- skyarch on an Apple Silicon Mac, installed as /usr/share/skyarch/hypr/hardware.lua by
-- skyarch-hw-asahi. On any other machine it does nothing. Hyprland's configuration loads it after its
-- own key bindings; what you put in your own ~/.config/hypr/hyprland.lua comes after this.

local file = io.open("/proc/device-tree/compatible", "r")
local compatible = file and file:read("a") or ""
if file then
  file:close()
end

if compatible:find("apple,", 1, true) then
  hl.config({
    -- A full-screen window goes black with direct scanout on Apple's display controller
    -- (hyprwm/Hyprland issue 17145). Off is Hyprland's default too.
    render = { direct_scanout = 0 },
    -- The trackpad has no areas for the buttons: two fingers click the right one, three the
    -- middle one, as in macOS.
    input = { touchpad = { clickfinger_behavior = true } },
  })

  -- Command is Super. What a hand used to macOS presses to copy must not close the window: that is
  -- Command+W here.
  hl.unbind("SUPER + C")
  hl.bind("SUPER + W", hl.dsp.window.close(), { description = "Close the window" })

  -- By name, as a Touch Bar has backlights too.
  local function light(key, device, change)
    hl.unbind(key)
    hl.bind(key, hl.dsp.exec_cmd("brightnessctl -d " .. device .. " " .. change), { locked = true, repeating = true })
  end
  light("XF86MonBrightnessUp", "apple-panel-bl", "-e4 -n2 set 5%+")
  light("XF86MonBrightnessDown", "apple-panel-bl", "-e4 -n2 set 5%-")
  light("XF86KbdBrightnessUp", "kbd_backlight", "set 10%+")
  light("XF86KbdBrightnessDown", "kbd_backlight", "set 10%-")
end
