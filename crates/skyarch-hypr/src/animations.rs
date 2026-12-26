use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;

/// How long Hyprland's animations take, as configured (`j/animations`).
///
/// They form a tree (`layersOut` under `layers` under `global`): one that isn't set takes what the
/// nearest one above it has.
#[derive(Debug, Clone, Default)]
pub struct Animations(HashMap<String, Animation>);

#[derive(Debug, Clone, Deserialize)]
struct Animation {
    name: String,
    /// Whether it is set itself. The other fields mean nothing if not.
    overridden: bool,
    bezier: String,
    enabled: bool,
    /// In tenths of a second.
    speed: f64,
}

impl Animations {
    pub(crate) fn parse(reply: &str) -> serde_json::Result<Animations> {
        // The second list has the curves.
        let (list, _): (Vec<Animation>, serde::de::IgnoredAny) = serde_json::from_str(reply)?;
        Ok(Animations(
            list.into_iter().map(|a| (a.name.clone(), a)).collect(),
        ))
    }

    /// How long the animation `leaf` takes, nothing when it is off. `None` when that isn't known:
    /// a spring takes as long as it takes, and a newer Hyprland may have others.
    pub fn time(&self, leaf: &str) -> Option<Duration> {
        let mut name = leaf;
        loop {
            let animation = self.0.get(name)?;
            if animation.overridden {
                return match animation {
                    a if !a.enabled => Some(Duration::ZERO),
                    a if a.bezier.starts_with("spring:") => None,
                    a => Duration::try_from_secs_f64(a.speed / 10.0).ok(),
                };
            }
            name = above(name)?;
        }
    }
}

/// The animation `leaf` takes its settings from while it has none, of those about surfaces and
/// workspaces (Hyprland's `AnimationTree.cpp`).
fn above(leaf: &str) -> Option<&'static str> {
    Some(match leaf {
        "windows" | "layers" | "fade" | "workspaces" => "global",
        "layersIn" | "layersOut" => "layers",
        "windowsIn" | "windowsOut" | "windowsMove" => "windows",
        "fadeIn" | "fadeOut" | "fadeLayers" => "fade",
        "fadeLayersIn" | "fadeLayersOut" => "fadeLayers",
        "workspacesIn" | "workspacesOut" | "specialWorkspace" => "workspaces",
        "specialWorkspaceIn" | "specialWorkspaceOut" => "specialWorkspace",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Hyprland 0.57.2 writes it: what isn't set says `enabled` with no speed.
    fn reply(set: &[(&str, bool, f64, &str)]) -> String {
        let all = [
            "global",
            "layers",
            "layersOut",
            "fade",
            "fadeLayers",
            "fadeLayersOut",
            "windows",
            "windowsMove",
            "workspaces",
            "specialWorkspace",
            "specialWorkspaceIn",
        ];
        let list: Vec<String> = all
            .iter()
            .map(|name| {
                let found = set.iter().find(|s| s.0 == *name);
                let (_, enabled, speed, bezier) = found.unwrap_or(&("", true, 0.0, ""));
                format!(
                    r#"{{ "name": "{name}", "overridden": {}, "bezier": "{bezier}",
                        "enabled": {enabled}, "speed": {speed:.2}, "style": "" }}"#,
                    found.is_some()
                )
            })
            .collect();
        let curve = r#"{ "name": "linear", "X0": 0.00, "Y0": 0.00, "X1": 1.00, "Y1": 1.00 }"#;
        format!("[[{}],\n[{curve}]]", list.join(","))
    }

    #[test]
    fn an_animation_that_is_not_set_takes_the_one_above() {
        let animations = Animations::parse(&reply(&[
            ("global", true, 8.0, "default"),
            ("layersOut", true, 1.5, "linear"),
            ("windows", true, 4.79, "spring:easy"),
            ("specialWorkspace", false, 1.0, "default"),
        ]))
        .unwrap();
        let ms = |leaf| animations.time(leaf).map(|t| t.as_millis());
        assert_eq!(ms("layersOut"), Some(150));
        assert_eq!(ms("fadeLayersOut"), Some(800));
        assert_eq!(ms("workspaces"), Some(800));
        assert_eq!(ms("specialWorkspaceIn"), Some(0));
        assert_eq!(ms("windowsMove"), None);
        assert_eq!(ms("unheard-of"), None);
    }
}
