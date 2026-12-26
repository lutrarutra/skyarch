use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::OnceLock;
use std::time::Duration;

use serde::de::DeserializeOwned;

use crate::{
    Address, Animations, Bind, Edges, Error, Instance, KeyboardLayout, Layer, Monitor, Result,
    Version, Window, Workspace,
};

/// Says whether a layer surface keeps the keyboard to itself (`exclusive` in the layer shell protocol),
/// which `j/layers` doesn't tell. If Hyprland no longer has it under this name, none is taken to be free.
const HELD: &str = "return (function() \
                    for _, layer in ipairs(hl.get_layers()) do \
                    if layer.mapped ~= false then \
                    local mode = layer.keyboard_interactivity \
                    if mode == 1 then return \"held\" end \
                    if type(mode) ~= \"number\" then return \"unknown\" end \
                    end end return \"free\" end)()";

/// How long a request may take. Hyprland answers in microseconds; this only bounds a stuck
/// compositor.
const TIMEOUT: Duration = Duration::from_secs(5);
static WAITS: OnceLock<Duration> = OnceLock::new();

/// Has every request of this process take no longer than `long`, for one that has something to draw while
/// it waits. Only the first call counts.
pub fn wait_at_most(long: Duration) {
    let _ = WAITS.set(long);
}

impl Instance {
    /// Sends one request (for example `j/clients`) and returns Hyprland's raw reply.
    ///
    /// Hyprland serves this socket synchronously, so the connection is opened for this request
    /// only and closed as soon as the reply has been read.
    pub fn request(&self, request: &str) -> Result<String> {
        let socket = self.request_socket();
        let io = |source| Error::Io {
            socket: socket.clone(),
            source,
        };
        let mut stream = UnixStream::connect(&socket).map_err(io)?;
        let long = self.within.or(WAITS.get().copied());
        let long = Some(long.unwrap_or(TIMEOUT));
        stream.set_read_timeout(long).map_err(io)?;
        stream.set_write_timeout(long).map_err(io)?;
        stream.write_all(request.as_bytes()).map_err(io)?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply).map_err(io)?;
        Ok(reply)
    }

    /// Sends a JSON request (`j/…`) and parses the reply.
    fn json<T: DeserializeOwned>(&self, request: &str) -> Result<T> {
        let reply = self.request(request)?;
        parse(request, &reply)
    }

    /// The key and mouse bindings.
    pub fn binds(&self) -> Result<Vec<Bind>> {
        self.json("j/binds")
    }

    /// skyarch's shortcuts, as its configuration tells them (`skyarch_shortcuts` in config/hypr/skyarch.lua); empty where
    /// Hyprland runs without that.
    pub fn shortcuts(&self) -> Result<String> {
        self.request("repl return skyarch_shortcuts and skyarch_shortcuts() or ''")
    }

    /// All windows, in Hyprland's order.
    pub fn windows(&self) -> Result<Vec<Window>> {
        self.json("j/clients")
    }

    /// The focused window, if any.
    pub fn active_window(&self) -> Result<Option<Window>> {
        let reply = self.request("j/activewindow")?;
        // With nothing focused Hyprland replies with an empty object.
        if reply.trim() == "{}" {
            return Ok(None);
        }
        parse("j/activewindow", &reply).map(Some)
    }

    /// All monitors that show their own picture: one that mirrors another isn't listed.
    pub fn monitors(&self) -> Result<Vec<Monitor>> {
        self.json("j/monitors")
    }

    /// Every monitor, the ones that mirror another and the disabled ones too.
    pub fn all_monitors(&self) -> Result<Vec<Monitor>> {
        self.json("j/monitors all")
    }

    /// All workspaces that exist (Hyprland creates them on use and removes empty ones).
    pub fn workspaces(&self) -> Result<Vec<Workspace>> {
        self.json("j/workspaces")
    }

    /// All layer surfaces (bars, docks, notifications, overlays).
    pub fn layers(&self) -> Result<Vec<Layer>> {
        let reply = self.request("j/layers")?;
        if !reply.trim_start().starts_with('{') {
            return Err(Error::Hyprland {
                request: "j/layers".into(),
                reply,
            });
        }
        crate::types::parse_layers(&reply).map_err(|source| Error::Json {
            request: "j/layers".into(),
            source,
        })
    }

    /// Whether a layer surface that shows keeps the keyboard to itself: no window has it then, though
    /// one of them is still the active one.
    pub fn keyboard_held(&self) -> Result<bool> {
        let request = format!("repl {HELD}");
        let reply = self.request(&request)?;
        match reply.trim() {
            "held" => Ok(true),
            "free" => Ok(false),
            _ => Err(Error::Hyprland { request, reply }),
        }
    }

    /// How long the animations take, as configured.
    pub fn animations(&self) -> Result<Animations> {
        let reply = self.request("j/animations")?;
        if !reply.trim_start().starts_with('[') {
            return Err(Error::Hyprland {
                request: "j/animations".into(),
                reply,
            });
        }
        Animations::parse(&reply).map_err(|source| Error::Json {
            request: "j/animations".into(),
            source,
        })
    }

    /// The workspace on the focused monitor.
    pub fn active_workspace(&self) -> Result<Workspace> {
        self.json("j/activeworkspace")
    }

    /// Where the pointer is, in the global layout's logical pixels.
    pub fn cursor_position(&self) -> Result<(f64, f64)> {
        #[derive(serde::Deserialize)]
        struct Position {
            x: f64,
            y: f64,
        }
        let position: Position = self.json("j/cursorpos")?;
        Ok((position.x, position.y))
    }

    /// Whether the session is locked: from the moment a program asks for the lock, and also while
    /// that program is gone.
    pub fn locked(&self) -> Result<bool> {
        #[derive(serde::Deserialize)]
        struct Reply {
            locked: bool,
        }
        self.json("j/locked").map(|reply: Reply| reply.locked)
    }

    /// Hyprland's version.
    pub fn version(&self) -> Result<Version> {
        self.json("j/version")
    }

    /// The value of a string config option, such as `input:kb_layout`. Unset options read as
    /// empty.
    pub fn option_string(&self, name: &str) -> Result<String> {
        #[derive(serde::Deserialize)]
        struct Reply {
            #[serde(rename = "str", default)]
            value: String,
        }
        let reply: Reply = self.json(&format!("j/getoption {name}"))?;
        // Hyprland writes unset string options as this marker.
        if reply.value == "[[EMPTY]]" {
            return Ok(String::new());
        }
        Ok(reply.value)
    }

    /// The value of a config option that is a number, or a switch (0 or 1), such as
    /// `input:repeat_rate`.
    pub fn option_number(&self, name: &str) -> Result<f64> {
        let number: Number = self.json(&format!("j/getoption {name}"))?;
        Ok(number.value())
    }

    /// Where a press of a button resizes a window, or none if it does so nowhere.
    pub fn edges(&self) -> Result<Option<Edges>> {
        if self.option_number("general:resize_on_border")? == 0.0 {
            return Ok(None);
        }
        let border = self.option_number("general:border_size")?;
        Ok(Some(Edges {
            reach: border + self.option_number("general:extend_border_grab_area")?,
            rounding: self.option_number("decoration:rounding")?,
        }))
    }

    /// The names of the pointing devices: mice, touchpads.
    pub fn pointers(&self) -> Result<Vec<String>> {
        #[derive(serde::Deserialize)]
        struct Mouse {
            name: String,
        }
        #[derive(serde::Deserialize)]
        struct Reply {
            mice: Vec<Mouse>,
        }
        let reply: Reply = self.json("j/devices")?;
        Ok(reply.mice.into_iter().map(|mouse| mouse.name).collect())
    }

    /// What a rule or `set_prop` made of `property` for a window, such as `no_screen_share`, as Hyprland writes it:
    /// `true`, `12`.
    pub fn window_property(&self, window: Address, property: &str) -> Result<String> {
        let reply = self.request(&format!("getprop address:{window} {property}"))?;
        Ok(reply.trim().to_owned())
    }

    /// The keyboard layout Hyprland matches its key bindings against (`input:kb_*`).
    pub fn keyboard_layout(&self) -> Result<KeyboardLayout> {
        let file = self.option_string("input:kb_file")?;
        Ok(KeyboardLayout {
            rules: self.option_string("input:kb_rules")?,
            model: self.option_string("input:kb_model")?,
            layout: self.option_string("input:kb_layout")?,
            variant: self.option_string("input:kb_variant")?,
            options: self.option_string("input:kb_options")?,
            file: (!file.is_empty()).then_some(file),
        })
    }
}

/// A number or a switch, from `j/getoption`: under the name of its type.
#[derive(serde::Deserialize)]
struct Number {
    int: Option<f64>,
    float: Option<f64>,
    bool: Option<bool>,
}

impl Number {
    fn value(&self) -> f64 {
        let switch = || self.bool.map(|on| f64::from(u8::from(on)));
        self.int.or(self.float).or_else(switch).unwrap_or(0.0)
    }
}

/// Parses a JSON reply. A reply that isn't JSON at all is Hyprland reporting an error (such as
/// `unknown request`), and is returned as one.
fn parse<T: DeserializeOwned>(request: &str, reply: &str) -> Result<T> {
    let trimmed = reply.trim_start();
    if !trimmed.starts_with('{') && !trimmed.starts_with('[') {
        return Err(Error::Hyprland {
            request: request.to_owned(),
            reply: reply.to_owned(),
        });
    }
    serde_json::from_str(reply).map_err(|source| Error::Json {
        request: request.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_text_reply_is_a_hyprland_error() {
        let result: Result<Vec<Window>> = parse("j/hello", "unknown request");
        assert!(
            matches!(result, Err(Error::Hyprland { ref reply, .. }) if reply == "unknown request")
        );
    }

    /// What [`HELD`] answers in Hyprland while `layers` are there.
    #[test]
    fn only_a_layer_that_wants_it_for_itself_holds_the_keyboard() {
        let held = |layers: &str| -> String {
            let lua = mlua::Lua::new();
            lua.load(format!(
                "hl = {{ get_layers = function() return {{ {layers} }} end }}"
            ))
            .exec()
            .unwrap();
            lua.load(HELD).eval().unwrap()
        };
        let layer =
            |mapped, mode| format!("{{ mapped = {mapped}, keyboard_interactivity = {mode} }}, ");
        assert_eq!(held(""), "free");
        // The bar, a card that shows an answer, one that is gone, and one that takes it when clicked.
        let quiet = layer(true, 0) + &layer(false, 1) + &layer(true, 2);
        assert_eq!(held(&quiet), "free");
        assert_eq!(held(&(quiet + &layer(true, 1))), "held");
        // Neither answer: an error.
        assert_eq!(held("{ mapped = true }, "), "unknown");
        assert_eq!(held("{}, "), "unknown");
        assert_eq!(held("{ mapped = false }, "), "free");
    }

    #[test]
    fn numbers_and_switches_are_under_their_type() {
        for (reply, value) in [
            (
                r#"{"option": "input:repeat_rate", "int": 25, "set": true}"#,
                25.0,
            ),
            (
                r#"{"option": "input:sensitivity", "float": -0.4, "set": true}"#,
                -0.4,
            ),
            (
                r#"{"option": "input:left_handed", "bool": true, "set": false}"#,
                1.0,
            ),
        ] {
            let number: Number = parse("j/getoption", reply).unwrap();
            assert_eq!(number.value(), value);
        }
    }

    #[test]
    fn malformed_json_is_a_json_error() {
        let result: Result<Vec<Window>> = parse("j/clients", "[{\"address\": 1}]");
        assert!(matches!(result, Err(Error::Json { .. })));
    }
}
