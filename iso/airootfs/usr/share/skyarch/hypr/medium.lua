-- On the live medium only. An install is confirmed with keys on a real keyboard, and whatever runs inside
-- Hyprland could press them: it has the keyboards open for writing. So Hyprland is told to take no plugins
-- here; elsewhere it asks. That is no wall: the rule stays until Hyprland ends, but whether rules count
-- (ecosystem.enforce_permissions) is read at each request, and any program of this user can switch it off.
hl.permission(".*", "plugin", "deny")
