use skyarch_apps::Apps;

use super::*;

fn app(id: &str, exec: &str, more: &str) -> App {
    let dir = std::env::temp_dir().join(format!("skyarch-links-{}-{id}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = format!("[Desktop Entry]\nType=Application\nName=X\nExec={exec}\n{more}");
    std::fs::write(dir.join(id), text).unwrap();
    let apps = Apps::load_from([dir.clone()]);
    std::fs::remove_dir_all(dir).unwrap();
    apps.all()[0].clone()
}

/// A window by its number, on a workspace, with its place in the focus history.
fn window(number: u64, on: &str, history: i64) -> Window {
    let text = include_str!("../../skyarch-hypr/tests/fixtures/hyprland-0.57.2/clients.json");
    let line = text.split_once('[').unwrap().1;
    let mut depth = 0;
    let end = line.char_indices().find(|(_, c)| {
        depth += i32::from(*c == '{') - i32::from(*c == '}');
        *c == '}' && depth == 0
    });
    let mut window: Window = serde_json::from_str(&line[..=end.unwrap().0]).unwrap();
    window.address = Address(number);
    window.stable_id = format!("{number:x}");
    window.workspace.id = on.parse().unwrap_or(0);
    window.workspace.name = on.into();
    window.focus_history_id = history;
    window.pid = 7;
    window.mapped = true;
    window.xwayland = false;
    window
}

fn person(windows: &[Window], place: &str) -> Way {
    let active = windows
        .iter()
        .find(|w| w.focus_history_id == 0)
        .map(|w| w.address);
    way(
        Family::Firefox,
        windows,
        place,
        active,
        For::Person,
        |_| true,
        |_| true,
    )
}

fn agent(windows: &[Window], place: &str, active: u64) -> Way {
    way(
        Family::Firefox,
        windows,
        place,
        Some(Address(active)),
        For::Behind,
        |_| true,
        |_| true,
    )
}

fn tab(window: u64, touch: Option<u64>) -> Way {
    Way::Tab {
        window: Address(window),
        touch: touch.map(Address),
    }
}

#[test]
fn a_link_goes_to_the_window_here_used_last_or_to_a_new_one() {
    let windows = [window(1, "1", 3), window(2, "2", 1), window(3, "2", 2)];
    assert_eq!(person(&windows, "2"), tab(2, None));
    assert_eq!(person(&windows, "1"), tab(1, None));
    assert_eq!(person(&windows, "3"), Way::Window);
    assert_eq!(person(&[], "3"), Way::Start);
    assert_eq!(person(&windows[..1], "3"), Way::Window);
    // A hidden window isn't here.
    let hidden = [window(1, "special:hidden-2-1", 1), window(2, "1", 2)];
    assert_eq!(person(&hidden, "2"), Way::Window);
    assert_eq!(person(&hidden[..1], "2"), Way::Window);
}

#[test]
fn only_a_window_that_surely_takes_links_gets_one() {
    let windows = [window(1, "1", 1), window(2, "1", 2), window(3, "2", 3)];
    let not = |no: u64| {
        way(
            Family::Firefox,
            &windows,
            "1",
            None,
            For::Person,
            |_| true,
            |w| w.address != Address(no),
        )
    };
    assert_eq!(not(1), tab(2, None));
    assert_eq!(not(2), tab(1, None));
    let none = way(
        Family::Firefox,
        &windows,
        "1",
        None,
        For::Person,
        |_| true,
        |_| false,
    );
    assert_eq!(none, Way::Window);
    // The only one needs no look, but may be another chat's.
    let one = &windows[..1];
    assert_eq!(
        way(
            Family::Firefox,
            one,
            "1",
            None,
            For::Person,
            |_| true,
            |_| false
        ),
        tab(1, None)
    );
    assert_eq!(
        way(
            Family::Firefox,
            one,
            "1",
            None,
            For::Behind,
            |_| false,
            |_| true
        ),
        Way::Window
    );
    // A private one would have its window open where the person is.
    assert_eq!(
        way(
            Family::Firefox,
            one,
            "1",
            None,
            For::Behind,
            |_| true,
            |_| false
        ),
        Way::Window
    );
}

#[test]
fn a_window_that_opened_behind_since_isnt_taken_for_the_active_one() {
    // The person has been in 1 since before 2 opened, on another workspace without the focus.
    let windows = [window(1, "1", 0), window(2, "5", 4)];
    assert_eq!(person(&windows, "1"), tab(1, Some(2)));
    // The other way round there is nothing newer.
    let windows = [window(2, "1", 0), window(1, "5", 4)];
    assert_eq!(person(&windows, "1"), tab(2, None));
    // A Chromium stays with 2 if the person was never there.
    let mut windows = [window(1, "1", 0), window(2, "5", 4)];
    let chromium = |windows: &[Window]| {
        let active = Some(Address(1));
        way(
            Family::Chromium,
            windows,
            "1",
            active,
            For::Person,
            |_| true,
            |_| true,
        )
    };
    assert_eq!(chromium(&windows), tab(1, None));
    windows[1].tags.push("skyarch-unseen".into());
    assert_eq!(chromium(&windows), Way::Window);
    // The first focus of 1, which opened out of sight, goes unnoticed.
    windows[1].tags.clear();
    windows[0].tags.push("skyarch-unseen".into());
    assert_eq!(chromium(&windows), Way::Window);
    // None was active since it opened.
    windows[0].tags.push("skyarch-latest".into());
    assert_eq!(chromium(&windows), tab(1, None));
}

#[test]
fn the_agents_link_leaves_the_person_where_they_are() {
    let windows = [window(1, "1", 1), window(2, "5", 4)];
    // In another application: the agent's window is made the active one of the browser.
    assert_eq!(agent(&windows, "5", 9), tab(2, Some(2)));
    // In the browser itself: that window stays its active one.
    assert_eq!(agent(&windows, "5", 1), Way::Window);
    let mut old = windows.clone();
    old[1].xwayland = true;
    assert_eq!(agent(&old, "5", 9), Way::Window);
}

#[test]
fn two_instances_get_no_tab() {
    let mut windows = [window(1, "1", 0), window(2, "1", 1)];
    windows[1].pid = 8;
    assert_eq!(person(&windows, "1"), Way::Window);
}

#[test]
fn an_address_is_one_of_the_web_and_no_option() {
    assert_eq!(
        address(" HTTPS://Example.com/A?b='c'&d ").unwrap(),
        "https://Example.com/A?b='c'&d"
    );
    assert_eq!(address("http://a/b c\nd").unwrap(), "http://a/b%20c%0Ad");
    for not in [
        "",
        "--new-window",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "https://",
        "example.com",
        "-https://a",
    ] {
        assert_eq!(address(not), None, "{not}");
    }
}

#[test]
fn a_new_window_by_the_browsers_own_way() {
    let link = "https://example.com";
    let brave = app(
        "com.brave.Browser.desktop",
        "/usr/bin/flatpak run --command=brave --file-forwarding com.brave.Browser @@u %U @@",
        "StartupWMClass=brave-browser\n",
    );
    assert_eq!(Family::of(&brave), Family::Chromium);
    assert_eq!(
        in_new_window(&brave, link).unwrap()[5..],
        ["--new-window", "@@u", link, "@@"]
    );
    assert_eq!(
        brave.own_classes(),
        ["brave-browser", "browser", "com.brave.browser"]
    );
    let firefox = app("firefox.desktop", "/usr/lib/firefox/firefox %u", "");
    assert_eq!(Family::of(&firefox), Family::Firefox);
    assert_eq!(
        in_new_window(&firefox, link).unwrap()[1..],
        ["--new-window", link]
    );
    let action = |takes: &str| {
        format!(
            "Actions=new-window;\n[Desktop Action new-window]\nName=N\nExec=falkon -n {takes}\n"
        )
    };
    let falkon = app("org.kde.falkon.desktop", "falkon %u", &action("%u"));
    assert_eq!(Family::of(&falkon), Family::Other);
    assert_eq!(
        in_new_window(&falkon, link).unwrap(),
        ["falkon", "-n", link]
    );
    let without = app("org.kde.falkon.desktop", "falkon %u", &action(""));
    assert_eq!(in_new_window(&without, link), None);
}

#[test]
fn an_instance_with_settings_of_its_own_isnt_the_one_links_go_to() {
    for line in [
        "/app/brave/brave\0--user-data-dir=/x",
        "firefox\0--profile\0/x",
        "firefox\0-P\0work",
        "firefox\0-profile\0/x",
    ] {
        assert!(has_own_settings(line.as_bytes()), "{line:?}");
    }
    for line in [
        "firefox",
        "firefox\0https://a/?profile=1",
        "brave\0--profile-directory=Default\0-",
    ] {
        assert!(!has_own_settings(line.as_bytes()), "{line:?}");
    }
}

#[test]
fn the_agents_next_page_goes_into_the_window_it_opened() {
    let latest = |mut w: Window| {
        w.tags.push("skyarch-latest".into());
        w
    };
    let to = |windows: &[Window], active, keyed| again(&windows[0], windows, "1", active, keyed);
    // The browser opened it last, so links go there, even with the person in another of its windows.
    let windows = [latest(window(1, "1", 3)), window(2, "2", 0)];
    assert_eq!(to(&windows, Some(Address(2)), false), Some(tab(1, None)));
    // The keyboard was on one since, or the person: only from elsewhere can it be made so again.
    assert_eq!(to(&windows, Some(Address(2)), true), None);
    assert_eq!(to(&windows, Some(Address(9)), true), Some(tab(1, Some(1))));
    let windows = [window(1, "1", 3), latest(window(2, "2", 0))];
    assert_eq!(to(&windows, Some(Address(2)), false), None);
    assert_eq!(to(&windows, None, false), Some(tab(1, Some(1))));
    // The only one, and one that is on another workspace by now.
    assert_eq!(to(&windows[..1], None, true), Some(tab(1, None)));
    assert_eq!(to(&[window(1, "2", 0)], None, false), None);
}
