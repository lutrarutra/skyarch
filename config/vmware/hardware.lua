-- skyarch in a VMware virtual machine, installed as /usr/share/skyarch/hypr/hardware.lua by
-- skyarch-hw-vmware. On any other machine it does nothing, so the live medium can carry it.

local file = io.open("/sys/class/dmi/id/sys_vendor", "r")
local vendor = file and file:read("l")
if file then
  file:close()
end

if vendor == "VMware, Inc." then
  -- The vmwgfx driver's cursor plane doesn't follow the pointer.
  hl.config({ cursor = { no_hardware_cursors = 1 } })

  -- Hyprland refuses the GPU buffers apps make with vmwgfx ("invalid arguments for
  -- wl_surface.attach"), so apps draw in software. Once Hyprland runs, not before: Hyprland itself
  -- needs the GPU. Apps that systemd starts get it from skyarch-vmware-graphics.service.
  hl.on("hyprland.start", function()
    hl.env("LIBGL_ALWAYS_SOFTWARE", "1")
  end)
end
