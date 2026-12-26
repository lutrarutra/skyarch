-- skyarch's development build: written by `cargo xtask deploy` on a computer with skyarch's packages, and
-- replaced by it. For settings of your own, change this first line: then the file stays as it is.
-- `cargo xtask deploy --undo` goes back to the packages.

local home = os.getenv("HOME")
local build = home .. "/.cache/skyarch/target/release/"
skyarch_build = {
  module = home .. "/.local/share/skyarch/hypr/skyarch.lua",
  daemon = build .. "skyarchd",
  shell = build .. "skyarch-shell",
}
-- The build's own too: the packages' may be older than the module above, and both would bind the same keys.
require(home .. "/.local/share/skyarch/hypr/hyprland.lua")
