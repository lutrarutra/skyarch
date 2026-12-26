//! The date and time: always worth a line ("remind me tomorrow", "what day is it?").

use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::{Line, Provider, World};

#[derive(Debug)]
pub struct Status;

impl Provider for Status {
    fn name(&self) -> &'static str {
        "time"
    }

    fn about(&self) -> &'static str {
        "the date, time and time zone"
    }

    fn status(&self, world: &World<'_>) -> Option<Line> {
        Some(Line::new(self.name(), now(world, &TimeZone::system())?))
    }

    fn lookup(&self, world: &World<'_>, _query: &str) -> Vec<Line> {
        self.status(world).into_iter().collect()
    }
}

/// "Now: Sunday 21 June 2026, 21:05 (Europe/London)".
fn now(world: &World<'_>, zone: &TimeZone) -> Option<String> {
    let zoned = Timestamp::try_from(world.now)
        .ok()?
        .to_zoned_datetime(zone.clone());
    let mut text = format!("Now: {}", zoned.strftime("%A %-d %B %Y, %H:%M"));
    if let Some(name) = zone.iana_name() {
        text += &format!(" ({name})");
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use skyarch_apps::Apps;

    use super::*;

    #[test]
    fn says_the_local_date_and_time() {
        let apps = Apps::default();
        let world = World {
            apps: &apps,
            windows: &[],
            workspace: 1,
            hyprland: None,
            settings: None,
            chats: &[],
            request: None,
            // 2026-06-21 20:05:00 UTC.
            now: SystemTime::UNIX_EPOCH + Duration::from_secs(1_782_072_300),
        };
        let london = TimeZone::get("Europe/London").unwrap();
        assert_eq!(
            now(&world, &london).unwrap(),
            "Now: Sunday 21 June 2026, 21:05 (Europe/London)"
        );
        assert_eq!(
            now(&world, &TimeZone::UTC).unwrap(),
            "Now: Sunday 21 June 2026, 20:05 (UTC)"
        );
    }
}
