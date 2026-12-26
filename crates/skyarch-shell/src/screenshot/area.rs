//! Where things are on the frozen screen: the area that is drawn, moved and resized, in the pixels of the monitor's picture, and
//! the windows on it, in layout coordinates.

use serde::Deserialize;

/// The narrowest and lowest area, in pixels.
const LEAST: i32 = 8;

/// An area of a monitor's picture, in its pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// What of an area is at a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grip {
    /// Its edges, -1 for the left or the upper one, 1 for the right or the lower one, 0 for neither: a corner has two.
    Edge(i32, i32),
    Inside,
}

/// Where an arrow key goes: right and down are 1, left and up -1.
pub type Way = (i32, i32);

impl Area {
    /// All of a picture.
    pub fn whole([width, height]: [i32; 2]) -> Area {
        Area {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    /// The one between two places, however they lie, as far as the picture goes.
    pub fn between(a: [f64; 2], b: [f64; 2], size: [i32; 2]) -> Area {
        let along = |i: usize| {
            let at = |v: f64| (v.round() as i32).clamp(0, size[i]);
            let (a, b) = (at(a[i]), at(b[i]));
            (a.min(b), (a - b).abs())
        };
        let ((x, width), (y, height)) = (along(0), along(1));
        Area {
            x,
            y,
            width,
            height,
        }
    }

    /// The one that the keyboard begins with: the middle of the picture.
    pub fn middle([width, height]: [i32; 2]) -> Area {
        Area {
            x: width / 4,
            y: height / 4,
            width: width / 2,
            height: height / 2,
        }
    }

    pub fn is_empty(self) -> bool {
        self.width < 1 || self.height < 1
    }

    fn right(self) -> i32 {
        self.x + self.width
    }

    fn bottom(self) -> i32 {
        self.y + self.height
    }

    /// The same area elsewhere, still on the picture.
    pub fn moved(self, (dx, dy): Way, size: [i32; 2]) -> Area {
        let to =
            |at: i32, by: i32, length: i32, most: i32| (at + by).clamp(0, (most - length).max(0));
        Area {
            x: to(self.x, dx, self.width, size[0]),
            y: to(self.y, dy, self.height, size[1]),
            ..self
        }
    }

    /// Its right and lower edges elsewhere.
    pub fn resized(self, (dx, dy): Way, size: [i32; 2]) -> Area {
        let to = |at: i32, by: i32, length: i32, most: i32| {
            let room = most - at;
            (length + by).clamp(LEAST.min(room), room)
        };
        Area {
            width: to(self.x, dx, self.width, size[0]),
            height: to(self.y, dy, self.height, size[1]),
            ..self
        }
    }

    /// What of it is at a place, its edges reaching so far to both sides.
    pub fn grip(self, [x, y]: [f64; 2], reach: f64) -> Option<Grip> {
        let along = |at: f64, from: i32, to: i32| {
            let (from, to) = (f64::from(from), f64::from(to));
            if at < from - reach || at > to + reach {
                return None;
            }
            // Of a small one the nearer edge.
            let (before, after) = ((at - from).abs(), (to - at).abs());
            Some(match (before <= reach, after <= reach) {
                (true, true) if before > after => 1,
                (true, _) => -1,
                (false, true) => 1,
                (false, false) => 0,
            })
        };
        match (
            along(x, self.x, self.right())?,
            along(y, self.y, self.bottom())?,
        ) {
            (0, 0) => Some(Grip::Inside),
            (across, down) => Some(Grip::Edge(across, down)),
        }
    }

    /// It after `grip` was dragged by so much. An edge that goes over the one opposite turns it over.
    pub fn dragged(self, grip: Grip, by: [f64; 2], size: [i32; 2]) -> Area {
        let (across, down) = match grip {
            Grip::Inside => {
                let by = (by[0].round() as i32, by[1].round() as i32);
                return self.moved(by, size);
            }
            Grip::Edge(across, down) => (across, down),
        };
        let edge = |edge: i32, from: i32, to: i32, by: f64| {
            let (from, to) = (f64::from(from), f64::from(to));
            match edge {
                -1 => (from + by, to),
                1 => (from, to + by),
                _ => (from, to),
            }
        };
        let (left, right) = edge(across, self.x, self.right(), by[0]);
        let (top, bottom) = edge(down, self.y, self.bottom(), by[1]);
        Area::between([left, top], [right, bottom], size)
    }

    /// Its size in words.
    pub fn words(self) -> String {
        format!("{} × {}", self.width, self.height)
    }
}

impl Grip {
    /// The pointer's shape over it.
    pub fn cursor(self) -> &'static str {
        match self {
            Grip::Inside => "move",
            Grip::Edge(0, _) => "ns-resize",
            Grip::Edge(_, 0) => "ew-resize",
            Grip::Edge(across, down) if across == down => "nwse-resize",
            Grip::Edge(..) => "nesw-resize",
        }
    }
}

/// A window that can be taken, as the daemon lists them: the topmost first.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Offered {
    pub address: String,
    /// In layout coordinates.
    pub at: [i32; 2],
    pub size: [i32; 2],
    pub class: String,
    pub title: String,
    /// The radius of its corners, in layout pixels.
    pub rounding: f64,
}

impl Offered {
    pub fn name(&self) -> &str {
        match self.title.trim() {
            "" => &self.class,
            title => title,
        }
    }

    fn has(&self, [x, y]: [f64; 2]) -> bool {
        let along = |i: usize, v: f64| {
            let from = f64::from(self.at[i]);
            v >= from && v < from + f64::from(self.size[i])
        };
        along(0, x) && along(1, y)
    }

    pub fn middle(&self) -> [f64; 2] {
        [0, 1].map(|i| f64::from(self.at[i]) + f64::from(self.size[i]) / 2.0)
    }
}

/// The window at a place in the layout.
pub fn window_at(windows: &[Offered], at: [f64; 2]) -> Option<usize> {
    windows.iter().position(|window| window.has(at))
}

/// The window that an arrow key goes to from the one at `from`: the nearest that way, and of those one straight ahead
/// before one aside. None where there is no other.
pub fn next_window(windows: &[Offered], from: usize, way: Way) -> Option<usize> {
    let [x, y] = windows.get(from)?.middle();
    let far = |window: &Offered| {
        let to = window.middle();
        let (dx, dy) = (to[0] - x, to[1] - y);
        let ahead = dx * f64::from(way.0) + dy * f64::from(way.1);
        let aside = (dx * f64::from(way.1)).abs() + (dy * f64::from(way.0)).abs();
        (ahead > 0.5).then_some(ahead + 2.0 * aside)
    };
    let others = windows.iter().enumerate().filter(|(i, _)| *i != from);
    others
        .filter_map(|(i, window)| Some((i, far(window)?)))
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: [i32; 2] = [3456, 2160];

    fn area(x: i32, y: i32, width: i32, height: i32) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn an_area_is_drawn_in_any_direction_and_stays_on_its_screen() {
        let drawn = Area::between([100.4, 200.0], [150.6, 260.0], SIZE);
        assert_eq!(drawn, area(100, 200, 51, 60));
        let back = Area::between([100.0, 200.0], [-50.0, 5000.0], SIZE);
        assert_eq!(back, area(0, 200, 100, 1960));
        assert!(Area::between([5.0, 5.0], [5.2, 90.0], SIZE).is_empty());
    }

    #[test]
    fn arrows_move_and_resize_it_as_far_as_the_screen_goes() {
        let start = area(10, 20, 100, 50);
        assert_eq!(start.moved((-20, 20), SIZE), area(0, 40, 100, 50));
        assert_eq!(start.moved((9999, 9999), SIZE), area(3356, 2110, 100, 50));
        assert_eq!(start.resized((20, -20), SIZE), area(10, 20, 120, 30));
        assert_eq!(start.resized((-500, 9999), SIZE), area(10, 20, 8, 2140));
        // At the very edge there is no room for more.
        let edge = area(3455, 0, 1, 10);
        assert_eq!(edge.resized((-20, 0), SIZE), area(3455, 0, 1, 10));
    }

    #[test]
    fn edges_corners_and_the_inside_are_dragged() {
        let start = area(100, 100, 200, 100);
        let grip = |x, y| start.grip([x, y], 6.0);
        assert_eq!(grip(97.0, 104.0), Some(Grip::Edge(-1, -1)));
        assert_eq!(grip(304.0, 150.0), Some(Grip::Edge(1, 0)));
        assert_eq!(grip(200.0, 150.0), Some(Grip::Inside));
        assert_eq!(grip(200.0, 300.0), None);
        // A small one can be made larger from both sides.
        let small = area(100, 100, 8, 8);
        assert_eq!(small.grip([107.0, 101.0], 6.0), Some(Grip::Edge(1, -1)));

        let dragged = |grip, by| start.dragged(grip, by, SIZE);
        let wider = dragged(Grip::Edge(1, 0), [50.0, 9.0]);
        assert_eq!(wider, area(100, 100, 250, 100));
        let over = dragged(Grip::Edge(-1, 1), [250.0, 10.0]);
        assert_eq!(over, area(300, 100, 50, 110));
        let elsewhere = dragged(Grip::Inside, [-500.0, 5.0]);
        assert_eq!(elsewhere, area(0, 105, 200, 100));
    }

    fn window(at: [i32; 2], size: [i32; 2]) -> Offered {
        Offered {
            address: "0x1".into(),
            at,
            size,
            class: "kitty".into(),
            title: String::new(),
            rounding: 12.0,
        }
    }

    #[test]
    fn the_window_on_top_is_taken_and_arrows_go_to_the_others() {
        let windows = [
            window([400, 300], [200, 100]),
            window([0, 40], [860, 1000]),
            window([870, 40], [850, 490]),
            window([870, 540], [850, 500]),
        ];
        assert_eq!(window_at(&windows, [450.0, 350.0]), Some(0));
        assert_eq!(window_at(&windows, [10.0, 350.0]), Some(1));
        assert_eq!(window_at(&windows, [865.0, 350.0]), None);
        assert_eq!(windows[0].name(), "kitty");
        assert_eq!(next_window(&windows, 2, (0, 1)), Some(3));
        assert_eq!(next_window(&windows, 3, (0, -1)), Some(2));
        assert_eq!(next_window(&windows, 2, (1, 0)), None);
        assert!(matches!(next_window(&windows, 2, (-1, 0)), Some(0 | 1)));
    }
}
