//! Running a command in the person's own terminal, for what only it can do: an agent's own sign-in.

use gtk::prelude::*;
use gtk::{gdk, gio};
use skyarch_apps::Apps;

use crate::pieces::away;

/// Opens a window of the terminal with `argv`; false when it couldn't be started.
pub(crate) async fn run(argv: Vec<String>) -> bool {
    let terminal = away(|| Apps::load().terminal().map(|app| app.exec.clone())).await;
    let Some(terminal) = terminal.flatten() else {
        return false;
    };
    // An entry's percent signs are codes; none of these is one.
    let command = format!("{terminal} -e {}", quoted(&argv)).replace('%', "%%");
    let started =
        gio::AppInfo::create_from_commandline(command, None, gio::AppInfoCreateFlags::NONE);
    let context = gdk::Display::default().map(|display| display.app_launch_context());
    started.is_ok_and(|app| app.launch(&[], context.as_ref()).is_ok())
}

fn quoted(argv: &[String]) -> String {
    let quoted = argv
        .iter()
        .map(|word| format!("'{}'", word.replace('\'', r"'\''")));
    quoted.collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_stay_whole() {
        let argv = ["skyarch", "it's one"].map(str::to_owned);
        assert_eq!(quoted(&argv), r"'skyarch' 'it'\''s one'");
    }
}
