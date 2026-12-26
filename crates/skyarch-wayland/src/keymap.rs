//! A generated XKB keymap holding exactly the keys one request needs.
//!
//! The virtual keyboard uploads its own keymap, so any character can be typed without the
//! clipboard. Each keysym goes on the key position the user's layout has it on (at the same
//! level: base, or Shift), so the compositor, which reads positions through the user's layout,
//! sees the key the application sees. Keysyms the layout lacks go on positions the layout leaves
//! empty. The modifier keys sit where the layout has them, with their modifier maps, so
//! applications see Shift, Control, Alt and Super as usual.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use crate::keys::{Keysym, Modifiers};
use crate::layout::{Layout, Level};

/// XKB keycodes are evdev codes plus 8.
const EVDEV_OFFSET: u32 = 8;

const MODIFIER_KEYS: [(Modifiers, Keysym, &str); 4] = [
    (Modifiers::SHIFT, 0xffe1, "Shift"),  // Shift_L
    (Modifiers::CTRL, 0xffe3, "Control"), // Control_L
    (Modifiers::ALT, 0xffe9, "Mod1"),     // Alt_L
    (Modifiers::SUPER, 0xffeb, "Mod4"),   // Super_L
];

/// How to produce one keysym with the uploaded keymap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Press {
    /// The evdev key code to press.
    pub code: u32,
    /// Whether Shift must be held.
    pub shift: bool,
}

/// A keymap and how to press each keysym in it.
#[derive(Debug, Clone)]
pub struct Keymap {
    text: String,
    presses: HashMap<Keysym, Press>,
    modifiers: HashMap<u32, u32>,
}

#[derive(Debug, Default)]
struct KeyDef {
    levels: [Option<Keysym>; 2],
    modifier: Option<&'static str>,
}

/// More keysyms missing from the layout than it has free positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Full;

impl Keymap {
    /// A keymap with the modifier keys and `keysyms` (duplicates ignored).
    pub fn new(layout: &Layout, keysyms: impl IntoIterator<Item = Keysym>) -> Result<Keymap, Full> {
        let mut keys: BTreeMap<u32, KeyDef> = BTreeMap::new();
        let mut free = layout.free().iter().copied();
        let mut modifiers = HashMap::new();
        for (modifier, keysym, map) in MODIFIER_KEYS {
            let keycode = match layout.position(keysym) {
                Some((keycode, Level::Base)) => keycode,
                _ => free.next().ok_or(Full)?,
            };
            let key = keys.entry(keycode).or_default();
            key.levels = [Some(keysym), None];
            key.modifier = Some(map);
            modifiers.insert(modifier.mask(), keycode - EVDEV_OFFSET);
        }
        let mut presses = HashMap::new();
        for keysym in keysyms {
            if presses.contains_key(&keysym) {
                continue;
            }
            let press = match layout.position(keysym) {
                Some((keycode, level))
                    if !keys.get(&keycode).is_some_and(|k| k.modifier.is_some()) =>
                {
                    // Mirror the layout's key, so both its levels behave as the user's key does.
                    keys.entry(keycode).or_default().levels = layout.levels(keycode);
                    Press {
                        code: keycode - EVDEV_OFFSET,
                        shift: level == Level::Shift,
                    }
                }
                _ => {
                    let keycode = free
                        .by_ref()
                        .find(|keycode| !keys.contains_key(keycode))
                        .ok_or(Full)?;
                    keys.insert(
                        keycode,
                        KeyDef {
                            levels: [Some(keysym), None],
                            modifier: None,
                        },
                    );
                    Press {
                        code: keycode - EVDEV_OFFSET,
                        shift: false,
                    }
                }
            };
            presses.insert(keysym, press);
        }
        Ok(Keymap {
            text: render(&keys),
            presses,
            modifiers,
        })
    }

    /// The keymap in XKB text format.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// How to press `keysym`.
    pub fn press(&self, keysym: Keysym) -> Option<Press> {
        self.presses.get(&keysym).copied()
    }

    /// The evdev codes of the modifier keys held in `modifiers`, in the order to press them.
    pub fn modifier_codes(&self, modifiers: Modifiers) -> Vec<u32> {
        modifiers
            .iter()
            .filter_map(|m| self.modifiers.get(&m.mask()).copied())
            .collect()
    }
}

/// Splits `keysyms` into consecutive parts whose keymaps fit the layout's free positions.
pub fn split<'a>(layout: &Layout, keysyms: &'a [Keysym]) -> Result<Vec<&'a [Keysym]>, Full> {
    // Mirrors the allocation in `Keymap::new`: modifier keys the layout lacks take free positions
    // first, then each distinct keysym the layout lacks (or has only on a modifier key) takes one.
    let modifier_keycodes: Vec<u32> = MODIFIER_KEYS
        .iter()
        .filter_map(|(_, keysym, _)| match layout.position(*keysym) {
            Some((keycode, Level::Base)) => Some(keycode),
            _ => None,
        })
        .collect();
    let reserved = MODIFIER_KEYS.len() - modifier_keycodes.len();
    let capacity = layout.free().len().checked_sub(reserved).ok_or(Full)?;
    let needs_free = |keysym: Keysym| match layout.position(keysym) {
        Some((keycode, _)) => modifier_keycodes.contains(&keycode),
        None => true,
    };
    let mut parts = Vec::new();
    let mut start = 0;
    let mut placed = std::collections::HashSet::new();
    for (i, keysym) in keysyms.iter().enumerate() {
        if !needs_free(*keysym) || placed.contains(keysym) {
            continue;
        }
        if capacity == 0 {
            return Err(Full);
        }
        if placed.len() == capacity {
            parts.push(&keysyms[start..i]);
            start = i;
            placed.clear();
        }
        placed.insert(*keysym);
    }
    if start < keysyms.len() {
        parts.push(&keysyms[start..]);
    }
    Ok(parts)
}

fn render(keys: &BTreeMap<u32, KeyDef>) -> String {
    let keysym = |k: Option<Keysym>| k.map_or_else(|| "NoSymbol".to_owned(), |k| format!("{k:#x}"));
    let mut text = String::new();
    let _ = writeln!(text, "xkb_keymap {{");
    let _ = writeln!(text, "xkb_keycodes \"skyarch\" {{");
    let _ = writeln!(text, "    minimum = 8;");
    let _ = writeln!(text, "    maximum = 255;");
    for keycode in keys.keys() {
        let _ = writeln!(text, "    <K{keycode}> = {keycode};");
    }
    let _ = writeln!(text, "}};");
    let _ = writeln!(text, "xkb_types \"skyarch\" {{ include \"complete\" }};");
    let _ = writeln!(text, "xkb_compat \"skyarch\" {{ include \"complete\" }};");
    let _ = writeln!(text, "xkb_symbols \"skyarch\" {{");
    for (keycode, key) in keys {
        // Keysyms are written as hex numbers: XKB reads 0–9 as digit keys, and every keysym here
        // is at least 0x20, so hex is always read as a keysym value.
        let symbols = match key.levels {
            [base, None] => keysym(base),
            [base, shift] => format!("{}, {}", keysym(base), keysym(shift)),
        };
        let _ = writeln!(text, "    key <K{keycode}> {{ [ {symbols} ] }};");
        if let Some(modifier) = key.modifier {
            let _ = writeln!(text, "    modifier_map {modifier} {{ <K{keycode}> }};");
        }
    }
    let _ = writeln!(text, "}};");
    let _ = writeln!(text, "}};");
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small US-like layout: q/Q, 4/$, Backspace, Return, the four modifiers, and three free
    /// positions, 200–202 (every other keycode is marked as having symbols).
    fn layout() -> Layout {
        let keys = [
            (24, [Some(0x71), Some(0x51)], true),
            (13, [Some(0x34), Some(0x24)], true),
            (22, [Some(0xff08), None], true),
            (36, [Some(0xff0d), None], true),
            (50, [Some(0xffe1), None], true),
            (37, [Some(0xffe3), None], true),
            (64, [Some(0xffe9), None], true),
            (133, [Some(0xffeb), None], true),
        ];
        let free = [200, 201, 202];
        let all = (9..=255).map(|keycode| {
            keys.iter()
                .find(|(k, _, _)| *k == keycode)
                .copied()
                .unwrap_or((keycode, [None, None], !free.contains(&keycode)))
        });
        Layout::from_keys(all)
    }

    #[test]
    fn keysyms_go_where_the_layout_has_them() {
        let keymap = Keymap::new(&layout(), [0x71, 0x51, 0x24]).unwrap();
        assert_eq!(
            keymap.press(0x71),
            Some(Press {
                code: 16,
                shift: false
            })
        );
        assert_eq!(
            keymap.press(0x51),
            Some(Press {
                code: 16,
                shift: true
            })
        );
        assert_eq!(
            keymap.press(0x24),
            Some(Press {
                code: 5,
                shift: true
            })
        );
        assert!(keymap.text().contains("key <K24> { [ 0x71, 0x51 ] };"));
        assert!(keymap.text().contains("modifier_map Mod4 { <K133> };"));
    }

    #[test]
    fn missing_keysyms_go_on_free_positions() {
        let keymap = Keymap::new(&layout(), [0x0100_20ac, 0x0101_f600]).unwrap();
        assert_eq!(
            keymap.press(0x0100_20ac),
            Some(Press {
                code: 192,
                shift: false
            })
        );
        assert_eq!(
            keymap.press(0x0101_f600),
            Some(Press {
                code: 193,
                shift: false
            })
        );
        assert_eq!(Keymap::new(&layout(), [1, 2, 3, 4]).err(), Some(Full));
    }

    #[test]
    fn modifiers_are_where_the_layout_has_them() {
        let keymap = Keymap::new(&layout(), []).unwrap();
        assert_eq!(
            keymap.modifier_codes(Modifiers::CTRL | Modifiers::SUPER),
            vec![125, 29]
        );
    }

    #[test]
    fn long_texts_split_when_free_positions_run_out() {
        let text = [0x71, 1, 2, 0x71, 3, 4, 0x51];
        let parts = split(&layout(), &text).unwrap();
        assert_eq!(parts, vec![&[0x71, 1, 2, 0x71, 3][..], &[4, 0x51][..]]);
    }
}
