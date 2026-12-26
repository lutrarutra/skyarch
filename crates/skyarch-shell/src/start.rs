//! The button that starts the agent again, after the emergency stop: in the conversation's card, and
//! in the lesson on the stop (`onboarding::safety`).
//!
//! It is for the person alone. It is there only while the daemon isn't, and with the daemon the agent
//! and the harnesses end; while it runs, it refuses whatever they do to skyarch's own windows
//! (`skyarchd::policy`). And it is no action of the application: those any program on the session bus
//! can call.

use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;
use skyarch_setup::system;
use skyarch_ui::{self as ui, Variant};

use crate::later::later;

/// By when the daemon mostly has said that it is there.
const COMES: Duration = Duration::from_secs(10);

/// The button. It waits for the agent once it is pressed, and whoever shows it takes it away when the
/// agent is there; `say` is told why it isn't, and whether that is an error.
pub fn button(variant: Variant, say: impl Fn(&str, bool) + 'static) -> gtk::Button {
    let start = ui::button("Start the agent", variant);
    let say = Rc::new(say);
    start.connect_clicked(move |start| {
        ui::set_busy(start, true);
        let (start, say) = (start.clone(), say.clone());
        later(system::start_daemon, move |started| {
            if let Err(e) = started {
                ui::set_busy(&start, false);
                say(&format!("The agent didn't start: {e}"), true);
                return;
            }
            glib::timeout_add_local_once(COMES, move || {
                if start.root().is_some() {
                    ui::set_busy(&start, false);
                    say(
                        "The agent is taking longer than usual to start. If it doesn't, its log may \
                         say why (journalctl --user -u skyarchd).",
                        false,
                    );
                }
            });
        });
    });
    start
}
