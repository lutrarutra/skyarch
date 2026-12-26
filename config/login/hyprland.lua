-- Hyprland for skyarch's login screen, installed as /usr/share/skyarch/login/hyprland.lua. skyarch-login starts it as
-- the user greeter; nobody's own configuration is read. It has no keys but Hyprland's own (Ctrl+Alt+F2 goes to a
-- console), starts no program and lets none see the screen.

hl.config({ ecosystem = { enforce_permissions = true, no_update_news = true, no_donation_nag = true } })

-- As /etc/xdg/hypr/hyprland.lua: the keyboard layout chosen for this computer. A US one comes after it: a
-- password may have been chosen with that, as while the system was installed.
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
local layout, variant = xkb.LAYOUT or "", xkb.VARIANT or ""
if layout == "" then
  layout, variant = "us", ""
elseif not ("," .. layout .. ","):find(",us,", 1, true) then
  local _, commas = layout:gsub(",", "")
  local _, given = variant:gsub(",", "")
  -- xkb has room for four, and each variant is for the layout at its place.
  if commas < 3 then
    layout, variant = layout .. ",us", variant .. (","):rep(commas - given + 1)
  end
end

hl.monitor({ output = "", mode = "preferred", position = "auto", scale = "auto" })
hl.env("XCURSOR_SIZE", "24")

hl.config({
  input = {
    kb_layout = layout,
    kb_variant = variant,
    kb_model = xkb.MODEL or "",
    kb_options = xkb.OPTIONS or "",
    touchpad = { natural_scroll = true },
  },
  animations = { enabled = false },
  -- The window of the first start fills the screen.
  general = { gaps_in = 0, gaps_out = 0, border_size = 0 },
  decoration = { blur = { enabled = false } },
  xwayland = { enabled = false },
  cursor = { inactive_timeout = 3 },
  misc = {
    disable_hyprland_logo = true,
    disable_splash_rendering = true,
    background_color = 0xff000000,
    disable_autoreload = true,
    -- skyarch-login watches it instead of start-hyprland.
    disable_watchdog_warning = true,
  },
})

-- Its dialogs are rounded like its panel.
hl.window_rule({ match = { float = true }, rounding = 14 })

-- What this kind of computer needs (skyarch-hw-asahi, skyarch-hw-vmware). None on most.
pcall(dofile, "/usr/share/skyarch/hypr/hardware.lua")
