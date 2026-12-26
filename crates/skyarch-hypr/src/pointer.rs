//! The agent's own pointer: skyarch's shell draws it where the agent acts, and the daemon, which says where
//! that is, leaves it out of what the agent sees. Both go by what is here: where it is drawn, how large, and
//! for how long.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::types::{contains, passes_through, shown_on};
use crate::{Address, Layer, Monitor, Under, Window, under};

/// The namespace of its layer, which clicks pass through ([`passes_through`]).
pub const AGENT_POINTER: &str = "skyarch-pointer";
/// The width and height of its layer, in layout pixels. Where it points is in the middle.
pub const POINTER_SIZE: i32 = 64;
/// How long it takes from one place to the next.
pub const POINTER_GLIDES: Duration = Duration::from_millis(160);
/// How long it stays at a place where nothing more is done, and how long it then takes to fade.
pub const POINTER_STAYS: Duration = Duration::from_millis(1400);
pub const POINTER_FADES: Duration = Duration::from_millis(200);

/// What the agent does at a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Deed {
    /// Moves there, and no more.
    Move,
    /// Clicks, or uses the control there as a click would.
    Left,
    Middle,
    Right,
    /// Drags from [`Pointed::from`].
    Drag,
}

/// Where the agent acts, as the daemon tells it: places in layout coordinates, and nothing of what is there.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Pointed {
    pub deed: Deed,
    /// Where its pointer was, or where a drag begins; none where it only appears.
    pub from: Option<[i32; 2]>,
    pub to: [i32; 2],
    /// The window acted in, and where that was.
    pub window: Address,
    pub at: [i32; 2],
    pub size: [i32; 2],
    /// The application tells only roughly where the control is.
    #[serde(default)]
    pub rough: bool,
}

/// Where the pointer is to be seen now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    /// The monitor's connector.
    pub monitor: String,
    /// Its place, in layout coordinates.
    pub place: [i32; 2],
    /// What is drawn of it: x, y, width and height. Its layer is that large at most, and what would be past
    /// the edge of the window isn't drawn.
    pub drawn: [i32; 4],
}

impl Pointed {
    /// How far the window was moved since.
    fn moved(&self, window: &Window) -> [i32; 2] {
        [window.at[0] - self.at[0], window.at[1] - self.at[1]]
    }

    /// Where the pointer is seen at rest, if its window is on the screen there with nothing over it. It goes with a
    /// window that is moved, and not with one that gets another size.
    pub fn spot(&self, monitors: &[Monitor], windows: &[Window], layers: &[Layer]) -> Option<Spot> {
        let window = windows.iter().find(|w| w.address == self.window)?;
        let monitor = monitors
            .iter()
            .find(|m| m.id == window.monitor && !m.disabled)?;
        if window.size != self.size || !shown_on(window, monitor) {
            return None;
        }
        let moved = self.moved(window);
        let place = [self.to[0] + moved[0], self.to[1] + moved[1]];
        let layer = pointer_box(place);
        let screen = monitor.area();
        if !contains(
            [screen[0], screen[1]],
            [screen[2], screen[3]],
            place[0],
            place[1],
        ) {
            return None;
        }
        // An approval has to be seen whole. The bar and the dock may have some of it over their edge.
        let beside = |l: &&Layer| {
            !passes_through(&l.namespace)
                && l.namespace != "skyarch-bar"
                && l.namespace != "skyarch-dock"
        };
        let mut over = layers
            .iter()
            .filter(|l| l.monitor == monitor.name && l.over_windows());
        if over
            .any(|l| beside(&l) && cut(layer, [l.at[0], l.at[1], l.size[0], l.size[1]]).is_some())
        {
            return None;
        }
        let inside = window.contains(place[0], place[1]);
        let drawn = match under(monitors, windows, layers, place[0], place[1]) {
            Under::Window(w) if w.address == window.address => cut(
                layer,
                [window.at[0], window.at[1], window.size[0], window.size[1]],
            )?,
            // A menu may hang over the window's edge.
            Under::Window(_) | Under::Nothing if !inside => cut(layer, screen)?,
            _ => return None,
        };
        Some(Spot {
            monitor: monitor.name.clone(),
            place,
            drawn,
        })
    }

    /// The places its layer has on its way, each as x, y, width and height: straight from one place to the other.
    pub fn way(&self) -> Vec<[i32; 4]> {
        const STEP: i32 = POINTER_SIZE / 4;
        let from = self.from.unwrap_or(self.to);
        let [x, y] = [self.to[0] - from[0], self.to[1] - from[1]];
        let steps = (x.abs().max(y.abs()) / STEP).max(1);
        let at = |i: i32| pointer_box([from[0] + x * i / steps, from[1] + y * i / steps]);
        // Each with what is between it and the next.
        (0..steps)
            .map(|i| {
                let ([ax, ay, w, h], [bx, by, ..]) = (at(i), at(i + 1));
                let size = [w + (ax - bx).abs(), h + (ay - by).abs()];
                [ax.min(bx), ay.min(by), size[0], size[1]]
            })
            .collect()
    }
}

/// Where the pointer's layer is when it points to `place`: x, y, width and height.
pub fn pointer_box([x, y]: [i32; 2]) -> [i32; 4] {
    let half = POINTER_SIZE / 2;
    [x - half, y - half, POINTER_SIZE, POINTER_SIZE]
}

/// What `a` and `b` have in common.
fn cut(a: [i32; 4], b: [i32; 4]) -> Option<[i32; 4]> {
    let (x, y) = (a[0].max(b[0]), a[1].max(b[1]));
    let (right, bottom) = (
        (a[0] + a[2]).min(b[0] + b[2]),
        (a[1] + a[3]).min(b[1] + b[3]),
    );
    (x < right && y < bottom).then(|| [x, y, right - x, bottom - y])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(id: i64, x: i32, scale: f64, workspace: &str) -> Monitor {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": format!("DP-{id}"), "description": "", "width": 1920, "height": 1200,
            "refreshRate": 60.0, "x": x, "y": 0, "scale": scale, "transform": 0, "focused": id == 0,
            "disabled": false, "activeWorkspace": { "id": 1, "name": workspace },
        }))
        .unwrap()
    }

    fn window(
        address: &str,
        monitor: i64,
        workspace: &str,
        at: [i32; 2],
        size: [i32; 2],
    ) -> Window {
        serde_json::from_value(serde_json::json!({
            "address": address, "mapped": true, "hidden": false, "at": at, "size": size,
            "workspace": { "id": 1, "name": workspace }, "floating": false, "monitor": monitor,
            "class": "app", "title": "", "initialClass": "app", "initialTitle": "", "pid": 7,
            "xwayland": false, "fullscreen": 0, "focusHistoryID": 1,
        }))
        .unwrap()
    }

    fn click(window: &Window, to: [i32; 2]) -> Pointed {
        Pointed {
            deed: Deed::Left,
            from: None,
            to,
            window: window.address,
            at: window.at,
            size: window.size,
            rough: false,
        }
    }

    #[test]
    fn it_is_seen_only_where_its_window_is_seen() {
        let monitors = [monitor(0, 0, 2.0, "1"), monitor(1, 960, 1.5, "2")];
        let one = window("0x1", 0, "1", [10, 40], [900, 500]);
        let two = window("0x2", 1, "2", [970, 40], [1200, 700]);
        let click_one = click(&one, [200, 200]);
        let spot = |windows: &[Window], layers: &[Layer], pointed: &Pointed| {
            pointed.spot(&monitors, windows, layers)
        };
        let all = [one.clone(), two.clone()];
        let seen = spot(&all, &[], &click_one).unwrap();
        assert_eq!((seen.monitor.as_str(), seen.place), ("DP-0", [200, 200]));
        assert_eq!(seen.drawn, [168, 168, 64, 64]);
        let far = spot(&all, &[], &click(&two, [2100, 700])).unwrap();
        assert_eq!((far.monitor.as_str(), far.place), ("DP-1", [2100, 700]));

        // It goes with its window, and goes away with it, with its workspace, and as it gets another size.
        let mut moved = one.clone();
        moved.at = [30, 90];
        let seen = spot(&[moved], &[], &click_one).unwrap();
        assert_eq!(seen.place, [220, 250]);
        assert_eq!(spot(&all[1..], &[], &click_one), None);
        let mut other = one.clone();
        other.workspace.name = "5".into();
        assert_eq!(spot(&[other.clone()], &[], &click_one), None);
        // A hidden one is clicked in all the same.
        other.workspace.name = "special:hidden-1-10".into();
        assert_eq!(spot(&[other], &[], &click_one), None);
        let mut wider = one.clone();
        wider.size[0] += 1;
        assert_eq!(spot(&[wider], &[], &click_one), None);

        // Nor over a window or a card in front of it.
        let mut front = window("0x3", 0, "1", [150, 150], [300, 300]);
        front.floating = true;
        assert_eq!(spot(&[one.clone(), front], &[], &click_one), None);
        let layer = |namespace: &str, at, size| Layer {
            monitor: "DP-0".into(),
            level: 3,
            at,
            size,
            namespace: namespace.into(),
            pid: 1,
        };
        let card = [layer("skyarch-approval", [220, 210], [300, 200])];
        assert_eq!(spot(&all, &card, &click_one), None, "a corner of it");
        let sheet = [layer(crate::PASS_THROUGH, [100, 100], [300, 300])];
        assert!(spot(&all, &sheet, &click_one).is_some());
        // Beside the bar it is there, and nothing of it is on that.
        let bar = [layer("skyarch-bar", [0, 0], [960, 38])];
        let top = spot(&all, &bar, &click(&one, [20, 50])).unwrap();
        assert_eq!(top.drawn, [10, 40, 42, 42]);
    }

    #[test]
    fn a_menu_may_hang_over_the_windows_edge() {
        let monitors = [monitor(0, 0, 1.0, "1")];
        let one = window("0x1", 0, "1", [10, 40], [400, 300]);
        let beside = window("0x2", 0, "1", [420, 40], [400, 300]);
        let windows = [one.clone(), beside];
        let item = click(&one, [450, 200]);
        let seen = item.spot(&monitors, &windows, &[]).unwrap();
        assert_eq!(seen.drawn, pointer_box([450, 200]));
        assert_eq!(
            click(&one, [450, 5000]).spot(&monitors, &windows, &[]),
            None
        );
    }

    #[test]
    fn its_way_has_no_gap() {
        let one = window("0x1", 0, "1", [0, 0], [1900, 1100]);
        let mut pointed = click(&one, [900, 340]);
        assert_eq!(pointed.way(), [pointer_box([900, 340])]);
        pointed.from = Some([100, 700]);
        let way = pointed.way();
        for i in 0..=800 {
            // Wherever it is between the two.
            let place = [100 + i, 700 - 360 * i / 800];
            let layer = pointer_box(place);
            assert!(
                way.iter().any(|part| cut(layer, *part) == Some(layer)),
                "{place:?}"
            );
        }
        // A narrow band, and not all between the two.
        let area: i32 = way.iter().map(|part| part[2] * part[3]).sum();
        assert!(area < 800 * 360 * 2 && way.iter().all(|p| p[2] <= 90 && p[3] <= 90));
    }

    #[test]
    fn what_is_told_has_places_and_nothing_else() {
        let one = window("0x1", 0, "1", [10, 40], [400, 300]);
        let told = serde_json::to_string(&click(&one, [20, 50])).unwrap();
        assert_eq!(
            told,
            r#"{"deed":"left","from":null,"to":[20,50],"window":"0x1","at":[10,40],"size":[400,300],"rough":false}"#
        );
        assert_eq!(
            serde_json::from_str::<Pointed>(&told).unwrap(),
            click(&one, [20, 50])
        );
    }
}
