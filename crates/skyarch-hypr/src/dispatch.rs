//! Dispatching Hyprland actions.
//!
//! In Hyprland 0.57 a dispatcher is a Lua expression sent on the request socket
//! (`dispatch hl.dsp.exec_cmd("kitty")`). Anything that puts text into such an expression must
//! quote it as a Lua string literal; pasting text in would let it run arbitrary Lua.

use crate::{Error, Instance, Result};

/// `s` as a Lua string literal that evaluates to exactly `s`.
///
/// Quotes, backslashes and every control character are escaped (control characters as decimal
/// `\ddd`), so nothing in `s` can end the literal or reach the Lua parser as code. UTF-8 passes
/// through unchanged: Lua strings are bytes.
pub fn lua_string(s: &str) -> String {
    let mut literal = String::with_capacity(s.len() + 2);
    literal.push('"');
    for c in s.chars() {
        match c {
            '"' => literal.push_str("\\\""),
            '\\' => literal.push_str("\\\\"),
            '\n' => literal.push_str("\\n"),
            '\t' => literal.push_str("\\t"),
            '\r' => literal.push_str("\\r"),
            c if c.is_control() => {
                // Three digits, so a following digit can't extend the escape.
                for byte in c.to_string().bytes() {
                    literal.push_str(&format!("\\{byte:03}"));
                }
            }
            c => literal.push(c),
        }
    }
    literal.push('"');
    literal
}

impl Instance {
    /// Runs a dispatcher expression, such as `hl.dsp.focus({ workspace = 2 })`. Callers build
    /// the expression; any text in it must go through [`lua_string`].
    pub fn dispatch(&self, expression: &str) -> Result<()> {
        let request = format!("dispatch {expression}");
        let reply = self.request(&request)?;
        if reply.trim() == "ok" {
            Ok(())
        } else {
            Err(Error::Hyprland { request, reply })
        }
    }

    /// Runs Lua in the compositor, such as `hl.monitor({ output = "DP-1", scale = 1.5 })`.
    /// Callers build the code; any text in it must go through [`lua_string`].
    pub fn eval(&self, code: &str) -> Result<()> {
        let request = format!("eval {code}");
        let reply = self.request(&request)?;
        if reply.trim() == "ok" {
            Ok(())
        } else {
            Err(Error::Hyprland { request, reply })
        }
    }

    /// Reads the config again: what was set at run time is gone.
    pub fn reload(&self) -> Result<()> {
        let request = "reload".to_owned();
        let reply = self.request(&request)?;
        if reply.trim() == "ok" {
            Ok(())
        } else {
            Err(Error::Hyprland { request, reply })
        }
    }

    /// Shows `text` in Hyprland's own bar, over everything on the screen that is in use. It stays until
    /// [`Instance::hide_bar`], or until the config is read again, and needs no other program.
    pub fn show_bar(&self, text: &str) -> Result<()> {
        self.bar(&format!("rgb(ff5050) {text}"))
    }

    /// Takes the bar away, whoever put it there: Hyprland has one, also for errors in its config.
    pub fn hide_bar(&self) -> Result<()> {
        self.bar("disable")
    }

    fn bar(&self, what: &str) -> Result<()> {
        let request = format!("seterror {what}");
        let reply = self.request(&request)?;
        if reply.trim() == "ok" {
            Ok(())
        } else {
            Err(Error::Hyprland { request, reply })
        }
    }

    /// Whether Hyprland is to ask what is under the pointer ([`crate::Event::UnderPointer`]). It stops by itself
    /// when nobody answers.
    pub fn ask_under_pointer(&self, on: bool) -> Result<()> {
        self.dispatch(&format!("hl.dsp.cursor.hand({{ on = {on} }})"))
    }

    /// The answer to question `serial`: the control there has this place in the window, for the hand to show
    /// until the pointer leaves it, or there is none. With `rest` it isn't asked again for a while as
    /// long as the pointer stays in that window. An error if the question is out of date.
    pub fn hand_over(&self, serial: u32, control: Option<[i32; 4]>, rest: bool) -> Result<()> {
        let place = control.map_or(String::new(), |[x, y, w, h]| {
            format!(", x = {x}, y = {y}, w = {w}, h = {h}")
        });
        self.dispatch(&format!(
            "hl.dsp.cursor.hand({{ serial = {serial}, rest = {rest}{place} }})"
        ))
    }

    /// How the box looks that shows where a dragged tile would go: in this colour (`3b82f6`), sliding from one place to
    /// the next or not. An error where Hyprland runs without skyarch's module.
    pub fn show_drops(&self, accent: &str, slides: bool) -> Result<()> {
        self.eval(&format!(
            "skyarch_drop_preview({}, {slides})",
            lua_string(accent)
        ))
    }

    /// Starts `command` the way Hyprland starts programs from its bindings (through the shell,
    /// with Hyprland's environment), so the app is the compositor's child, not ours.
    pub fn exec(&self, command: &str) -> Result<()> {
        self.dispatch(&format!("hl.dsp.exec_cmd({})", lua_string(command)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_quoted() {
        assert_eq!(lua_string("kitty"), "\"kitty\"");
        assert_eq!(lua_string("Größe ✓"), "\"Größe ✓\"");
    }

    #[test]
    fn quotes_and_backslashes_cannot_end_the_literal() {
        let attack = "\"); hl.dsp.exit(); (\"";
        assert_eq!(lua_string(attack), "\"\\\"); hl.dsp.exit(); (\\\"\"");
        assert_eq!(lua_string("a\\\"b"), "\"a\\\\\\\"b\"");
    }

    #[test]
    fn control_characters_are_escaped() {
        assert_eq!(lua_string("a\nb\tc"), "\"a\\nb\\tc\"");
        assert_eq!(lua_string("\u{0}1"), "\"\\0001\"");
        assert_eq!(lua_string("\u{1b}[0m"), "\"\\027[0m\"");
    }
}
