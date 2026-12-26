//! Compiling an XKB layout with the system's libxkbcommon.
//!
//! libxkbcommon is loaded when first needed (`xkbcommon-dl`), as Wayland toolkits do, so building
//! skyarch needs no XKB development files, and the layout is compiled by the same library and
//! rules the compositor uses.
//!
//! This is the crate's only foreign-function boundary, so the only place `unsafe` is allowed.
#![allow(unsafe_code)]

use std::ffi::CString;
use std::ptr;

use xkbcommon_dl::{
    xkb_context_flags, xkb_keymap_compile_flags, xkb_keysym_flags, xkb_keysym_t, xkb_rule_names,
    xkbcommon_option,
};

use crate::keys::Keysym;
use crate::layout::{Layout, LayoutNames, MAX_KEYCODE};

pub(crate) fn compile(names: &LayoutNames) -> Result<Layout, String> {
    let xkb = xkbcommon_option().ok_or("libxkbcommon.so.0 could not be loaded")?;
    let c_string = |s: &str| CString::new(s).map_err(|_| format!("{s:?} contains a NUL character"));
    let rules = c_string(&names.rules)?;
    let model = c_string(&names.model)?;
    let layout = c_string(&names.layout)?;
    let variant = c_string(&names.variant)?;
    let options = c_string(&names.options)?;
    // Empty strings select libxkbcommon's defaults, as they do for the compositor.
    let rule_names = xkb_rule_names {
        rules: rules.as_ptr(),
        model: model.as_ptr(),
        layout: layout.as_ptr(),
        variant: variant.as_ptr(),
        options: options.as_ptr(),
    };

    // SAFETY: the function pointers come from the loaded libxkbcommon and are called with their
    // documented arguments. `rule_names` and the strings it points to outlive the calls that use
    // them. The context is released once the keymap holds its own reference, and the keymap is
    // released after the last call on it. `syms` is only read when libxkbcommon reports that many
    // keysyms behind it, and before the keymap is released.
    unsafe {
        let context = (xkb.xkb_context_new)(xkb_context_flags::XKB_CONTEXT_NO_FLAGS);
        if context.is_null() {
            return Err("libxkbcommon could not create a context".into());
        }
        let keymap = (xkb.xkb_keymap_new_from_names)(
            context,
            &rule_names,
            xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS,
        );
        (xkb.xkb_context_unref)(context);
        if keymap.is_null() {
            return Err(format!(
                "libxkbcommon could not compile the layout {:?} (variant {:?}, options {:?})",
                names.layout, names.variant, names.options
            ));
        }
        let min = (xkb.xkb_keymap_min_keycode)(keymap);
        let max = (xkb.xkb_keymap_max_keycode)(keymap).min(MAX_KEYCODE);
        let mut keys = Vec::new();
        for keycode in min..=max {
            let mut levels: [Option<Keysym>; 2] = [None, None];
            let mut has_symbols = false;
            if (xkb.xkb_keymap_num_layouts_for_key)(keymap, keycode) > 0 {
                let num_levels = (xkb.xkb_keymap_num_levels_for_key)(keymap, keycode, 0);
                for level in 0..num_levels {
                    let mut syms: *const xkb_keysym_t = ptr::null();
                    let count = (xkb.xkb_keymap_key_get_syms_by_level)(
                        keymap, keycode, 0, level, &mut syms,
                    );
                    if count > 0 {
                        has_symbols = true;
                        if count == 1 && level < 2 {
                            levels[level as usize] = Some(*syms);
                        }
                    }
                }
            }
            keys.push((keycode, levels, has_symbols));
        }
        (xkb.xkb_keymap_unref)(keymap);
        Ok(Layout::from_keys(keys))
    }
}

/// The keysym that xkb calls `name`, such as `quotedbl` or `3`. None if there is none.
pub fn keysym_named(name: &str) -> Option<Keysym> {
    let xkb = xkbcommon_option()?;
    let name = CString::new(name).ok()?;
    // SAFETY: the function pointer comes from the loaded libxkbcommon, and `name` outlives the call.
    let found =
        unsafe { (xkb.xkb_keysym_from_name)(name.as_ptr(), xkb_keysym_flags::XKB_KEYSYM_NO_FLAGS) };
    (found != 0).then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Level;

    /// Compiles the default US layout with the system's libxkbcommon, where it can be loaded.
    #[test]
    fn compiles_the_us_layout() {
        if xkbcommon_option().is_none() {
            eprintln!("libxkbcommon.so.0 not available; skipping");
            return;
        }
        let us = compile(&LayoutNames {
            layout: "us".into(),
            ..LayoutNames::default()
        })
        .unwrap();
        // evdev KEY_Q is 16, so XKB keycode 24.
        assert_eq!(us.position(0x71), Some((24, Level::Base)));
        assert_eq!(us.position(0x51), Some((24, Level::Shift)));
        assert_eq!(us.position(0x34), Some((13, Level::Base)));
        assert_eq!(us.position(0xff08), Some((22, Level::Base)));
        assert_eq!(us.position(0xffeb), Some((133, Level::Base)));
        assert_eq!(us.position(0x20ac), None);
        // As the screenshots' keys are bound, and the talk key named.
        assert_eq!(us.levels(12)[0], keysym_named("3"));
        assert_eq!(keysym_named("quotedbl"), Some(0x22));
        assert_eq!(keysym_named("no such key"), None);
        assert!(!us.free().is_empty());
        assert!(!us.free().contains(&24));
    }
}
