//! The keyboard and the pointers, as Hyprland has them (`input:*`); what was chosen is kept with
//! the displays' settings, see [`crate::displays`].

use skyarch_hypr::{Instance, lua_string};
use skyarch_system::desktop::{Input, InputChange, Keyboard, Touchpad};

use crate::desktop::Error;
use crate::saved::Saved;
use crate::talk_key;

pub fn read(hyprland: &Instance) -> Result<Input, Error> {
    let number = |name: &str| hyprland.option_number(&format!("input:{name}"));
    let on = |name: &str| number(name).map(|value| value != 0.0);
    let keyboard = hyprland.keyboard_layout()?;
    let saved = Saved::load();
    let options = if talk_key::takes_caps_lock(&saved) {
        saved
            .keyboard_options
            .clone()
            .unwrap_or_else(|| talk_key::others(&keyboard.options))
    } else {
        keyboard.options
    };
    let touchpad = hyprland.pointers()?.iter().any(|name| is_touchpad(name));
    Ok(Input {
        layout: keyboard.layout,
        variant: keyboard.variant,
        options,
        repeat_rate: number("repeat_rate")? as u32,
        repeat_delay: number("repeat_delay")? as u32,
        speed: number("sensitivity")?,
        // Empty is the device's own, which for libinput is adaptive.
        acceleration: hyprland.option_string("input:accel_profile")? != "flat",
        left_handed: on("left_handed")?,
        natural_scroll: on("natural_scroll")?,
        touchpad: if touchpad {
            Some(Touchpad {
                natural_scroll: on("touchpad:natural_scroll")?,
                tap: on("touchpad:tap-to-click")?,
                off_while_typing: on("touchpad:disable_while_typing")?,
            })
        } else {
            None
        },
        kept: saved.has_input(),
        problem: Saved::problem(),
    })
}

/// Whether the pointer `name` is a touchpad. libinput tells them apart, but Hyprland only has their
/// names. The last is an M2 MacBook's: a touchscreen can be "multi-touch" too.
fn is_touchpad(name: &str) -> bool {
    let name = name.to_lowercase();
    [
        "touchpad",
        "trackpad",
        "synaptics",
        "glidepoint",
        "mtp-multi-touch",
    ]
    .iter()
    .any(|pad| name.contains(pad))
}

/// Makes a change, and keeps it.
pub fn change(hyprland: &Instance, change: InputChange) -> Result<(), Error> {
    check(&change)?;
    let mut wanted = change.clone();
    if let Some(keyboard) = &mut wanted.keyboard
        && talk_key::takes_caps_lock(&Saved::load())
    {
        keyboard.options = talk_key::without_caps(&keyboard.options);
    }
    let Some(code) = config(&wanted) else {
        return Ok(());
    };
    hyprland.eval(&code)?;
    Saved::change(|saved| keep(saved, change))
}

/// Applies what is kept where it differs.
pub fn apply(hyprland: &Instance, saved: &Saved) -> Result<(), Error> {
    let mut wanted = saved.input.clone();
    if let Some(layout) = &saved.keyboard_layout {
        let now = hyprland.keyboard_layout()?;
        let variant = saved.keyboard_variant.clone().unwrap_or_default();
        let mut options = saved
            .keyboard_options
            .as_ref()
            .unwrap_or(&now.options)
            .clone();
        if talk_key::takes_caps_lock(saved) {
            options = talk_key::without_caps(&options);
        }
        if (&now.layout, &now.variant, &now.options) != (layout, &variant, &options) {
            wanted.keyboard = Some(Keyboard {
                layout: layout.clone(),
                variant,
                options,
            });
        }
    }
    // Setting what is set already does nothing.
    if let Some(code) = config(&wanted) {
        hyprland.eval(&code)?;
    }
    talk_key::apply(hyprland, saved)
}

/// Whether nothing is to change.
pub fn nothing(change: &InputChange) -> bool {
    *change == InputChange::default()
}

fn check(change: &InputChange) -> Result<(), Error> {
    if let Some(keyboard) = &change.keyboard {
        // What xkb's names have; and a layout there must be.
        let plain = |text: &str| {
            text.chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-,:+".contains(c))
        };
        let Keyboard {
            layout,
            variant,
            options,
        } = keyboard;
        if layout.is_empty() || ![layout, variant, options].into_iter().all(|t| plain(t)) {
            return Err("That is no keyboard layout".into());
        }
    }
    let within = change.repeat_rate.is_none_or(|rate| rate <= 200)
        && change
            .repeat_delay
            .is_none_or(|delay| (100..=2000).contains(&delay))
        && change
            .speed
            .is_none_or(|speed| (-1.0..=1.0).contains(&speed));
    if within {
        Ok(())
    } else {
        Err("The value is out of its range".into())
    }
}

/// Hyprland's config for a change; none when nothing is to change.
fn config(change: &InputChange) -> Option<String> {
    let mut input: Vec<String> = Vec::new();
    if let Some(keyboard) = &change.keyboard {
        input.push(format!("kb_layout = {}", lua_string(&keyboard.layout)));
        input.push(format!("kb_variant = {}", lua_string(&keyboard.variant)));
        input.push(format!("kb_options = {}", lua_string(&keyboard.options)));
    }
    let number = |name: &str, value: Option<u32>| value.map(|value| format!("{name} = {value}"));
    let switch = |name: &str, value: Option<bool>| value.map(|value| format!("{name} = {value}"));
    let profile = |on: bool| {
        format!(
            "accel_profile = \"{}\"",
            if on { "adaptive" } else { "flat" }
        )
    };
    input.extend(number("repeat_rate", change.repeat_rate));
    input.extend(number("repeat_delay", change.repeat_delay));
    input.extend(change.speed.map(|speed| format!("sensitivity = {speed}")));
    input.extend(change.acceleration.map(profile));
    input.extend(switch("left_handed", change.left_handed));
    input.extend(switch("natural_scroll", change.natural_scroll));
    let touchpad: Vec<String> = [
        ("natural_scroll", change.touchpad_natural_scroll),
        ("tap_to_click", change.touchpad_tap),
        ("disable_while_typing", change.touchpad_off_while_typing),
    ]
    .into_iter()
    .filter_map(|(name, value)| switch(name, value))
    .collect();
    if !touchpad.is_empty() {
        input.push(format!("touchpad = {{ {} }}", touchpad.join(", ")));
    }
    (!input.is_empty()).then(|| format!("hl.config({{ input = {{ {} }} }})", input.join(", ")))
}

/// Puts a change with what is kept.
fn keep(saved: &mut Saved, change: InputChange) {
    if let Some(keyboard) = change.keyboard {
        saved.keyboard_layout = Some(keyboard.layout);
        saved.keyboard_variant = Some(keyboard.variant);
        saved.keyboard_options = Some(keyboard.options);
    }
    let kept = &mut saved.input;
    fn put<T>(kept: &mut Option<T>, new: Option<T>) {
        if new.is_some() {
            *kept = new;
        }
    }
    put(&mut kept.repeat_rate, change.repeat_rate);
    put(&mut kept.repeat_delay, change.repeat_delay);
    put(&mut kept.speed, change.speed);
    put(&mut kept.acceleration, change.acceleration);
    put(&mut kept.left_handed, change.left_handed);
    put(&mut kept.natural_scroll, change.natural_scroll);
    put(
        &mut kept.touchpad_natural_scroll,
        change.touchpad_natural_scroll,
    );
    put(&mut kept.touchpad_tap, change.touchpad_tap);
    put(
        &mut kept.touchpad_off_while_typing,
        change.touchpad_off_while_typing,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_only_what_changes() {
        assert_eq!(config(&InputChange::default()), None);
        let mut change = InputChange {
            speed: Some(-0.25),
            acceleration: Some(false),
            touchpad_tap: Some(true),
            ..InputChange::default()
        };
        assert_eq!(
            config(&change).unwrap(),
            r#"hl.config({ input = { sensitivity = -0.25, accel_profile = "flat", touchpad = { tap_to_click = true } } })"#
        );
        change.keyboard = Some(Keyboard {
            layout: "us,ru".into(),
            variant: ",phonetic".into(),
            options: "grp:alt_shift_toggle".into(),
        });
        assert!(check(&change).is_ok());
        let mut saved = Saved::default();
        saved.input.left_handed = Some(true);
        keep(&mut saved, change);
        assert_eq!(saved.keyboard_layout.as_deref(), Some("us,ru"));
        assert_eq!(saved.keyboard_variant.as_deref(), Some(",phonetic"));
        assert_eq!(saved.input.left_handed, Some(true));
        assert_eq!(saved.input.speed, Some(-0.25));
        assert_eq!(saved.input.keyboard, None);
    }

    #[test]
    fn a_touchpad_is_known_by_its_name() {
        for name in [
            "synps/2-synaptics-touchpad",
            "apple-spi-trackpad",
            "apple-mtp-multi-touch",
        ] {
            assert!(is_touchpad(name), "{name}");
        }
        for name in ["logitech-mx-master-3", "acme-multi-touch-screen"] {
            assert!(!is_touchpad(name), "{name}");
        }
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        let layout = |layout: &str| InputChange {
            keyboard: Some(Keyboard {
                layout: layout.into(),
                ..Keyboard::default()
            }),
            ..InputChange::default()
        };
        assert!(check(&layout("de")).is_ok());
        assert!(check(&layout("")).is_err());
        assert!(check(&layout("de\" })")).is_err());
        let speed = InputChange {
            speed: Some(f64::NAN),
            ..InputChange::default()
        };
        assert!(check(&speed).is_err());
    }
}
