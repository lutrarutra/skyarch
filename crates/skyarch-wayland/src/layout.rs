//! The user's keyboard layout: which key position produces which keysym.
//!
//! Hyprland matches its key bindings by key position, read through the layout configured in
//! `input:kb_*`, whichever keyboard sent the key. So the virtual keyboard puts every keysym on the
//! position the user's layout has it on (the compositor then sees the key the application sees),
//! and keysyms the layout lacks on positions the layout leaves empty (the compositor sees no key at
//! all there, so no binding can fire by accident).

use std::collections::{BTreeMap, HashMap};

use crate::keys::Keysym;

/// The names an XKB layout is compiled from (rules, model, layout, variant, options), as in
/// Hyprland's `input:kb_rules`, `input:kb_model` and so on. Empty strings mean the defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayoutNames {
    /// XKB rules, normally empty (`evdev`).
    pub rules: String,
    /// Keyboard model, normally empty (`pc105`).
    pub model: String,
    /// Layouts, comma separated, for example `us` or `fi,us`. Only the first is used.
    pub layout: String,
    /// Layout variants, comma separated.
    pub variant: String,
    /// XKB options, comma separated, for example `caps:escape`.
    pub options: String,
}

/// The shift level a keysym sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// The key alone.
    Base,
    /// The key with Shift.
    Shift,
}

/// A compiled layout, reduced to what the virtual keyboard needs: the base and Shift level of
/// each key of the first layout group, and the key positions without any symbol.
#[derive(Debug, Clone)]
pub struct Layout {
    keys: BTreeMap<u32, [Option<Keysym>; 2]>,
    positions: HashMap<Keysym, (u32, Level)>,
    free: Vec<u32>,
}

/// Lowest and highest XKB keycodes the virtual keyboard uses. XKB keycodes are evdev codes
/// plus 8; 8 itself is evdev's reserved code 0.
pub(crate) const MIN_KEYCODE: u32 = 9;
pub(crate) const MAX_KEYCODE: u32 = 255;

impl Layout {
    /// Compiles a layout with the system's libxkbcommon, as the compositor does.
    pub fn compile(names: &LayoutNames) -> Result<Layout, String> {
        crate::xkb::compile(names)
    }

    /// Builds a layout from its keys: each XKB keycode with its keysyms at the base and Shift
    /// levels, and whether it has any symbol at all (at any level). Keycodes with no symbol become
    /// free positions.
    pub fn from_keys(keys: impl IntoIterator<Item = (u32, [Option<Keysym>; 2], bool)>) -> Layout {
        let mut layout = Layout {
            keys: BTreeMap::new(),
            positions: HashMap::new(),
            free: Vec::new(),
        };
        let mut seen = std::collections::HashSet::new();
        for (keycode, levels, has_symbols) in keys {
            if !(MIN_KEYCODE..=MAX_KEYCODE).contains(&keycode) {
                continue;
            }
            seen.insert(keycode);
            if !has_symbols {
                layout.free.push(keycode);
                continue;
            }
            layout.keys.insert(keycode, levels);
        }
        // Keycodes the keymap doesn't define at all are free too.
        layout
            .free
            .extend((MIN_KEYCODE..=MAX_KEYCODE).filter(|keycode| !seen.contains(keycode)));
        layout.free.sort_unstable();
        // Where a keysym appears on several keys, the lowest keycode and base level win: the
        // ordinary key rather than a keypad or extra key.
        for level in [Level::Base, Level::Shift] {
            for (keycode, levels) in &layout.keys {
                let keysym = levels[level as usize];
                if let Some(keysym) = keysym {
                    layout.positions.entry(keysym).or_insert((*keycode, level));
                }
            }
        }
        layout
    }

    /// Where the layout has `keysym`: its XKB keycode and level.
    pub fn position(&self, keysym: Keysym) -> Option<(u32, Level)> {
        self.positions.get(&keysym).copied()
    }

    /// The keysyms at the base and Shift level of `keycode`.
    pub fn levels(&self, keycode: u32) -> [Option<Keysym>; 2] {
        self.keys.get(&keycode).copied().unwrap_or([None, None])
    }

    /// XKB keycodes with no symbol in the layout, ascending.
    pub fn free(&self) -> &[u32] {
        &self.free
    }
}
