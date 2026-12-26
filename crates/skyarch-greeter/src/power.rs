//! Sleep, restart, shut down: asked of logind, which lets whoever sits at the login screen.

use gtk::prelude::*;
use gtk::{gio, glib};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Power {
    Sleep,
    Restart,
    Off,
}

impl Power {
    pub const ALL: [Power; 3] = [Power::Sleep, Power::Restart, Power::Off];

    pub fn words(self) -> &'static str {
        match self {
            Power::Sleep => "Sleep",
            Power::Restart => "Restart",
            Power::Off => "Shut down",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Power::Sleep => "lucide-moon-symbolic",
            Power::Restart => "lucide-rotate-cw-symbolic",
            Power::Off => "lucide-power-symbolic",
        }
    }

    fn method(self) -> &'static str {
        match self {
            Power::Sleep => "Suspend",
            Power::Restart => "Reboot",
            Power::Off => "PowerOff",
        }
    }

    /// Whether this computer can, and may from here.
    pub async fn can(self) -> bool {
        let answer = call(&format!("Can{}", self.method()), None).await;
        answer.is_ok_and(|said| said.child_value(0).str() == Some("yes"))
    }

    pub async fn go(self) -> Result<(), glib::Error> {
        // Nobody here could answer a question for a password.
        call(self.method(), Some(&(false,).to_variant()))
            .await
            .map(drop)
    }
}

async fn call(
    method: &str,
    parameters: Option<&glib::Variant>,
) -> Result<glib::Variant, glib::Error> {
    let bus = gio::bus_get_future(gio::BusType::System).await?;
    bus.call_future(
        Some("org.freedesktop.login1"),
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        method,
        parameters,
        None,
        gio::DBusCallFlags::NONE,
        5000,
    )
    .await
}
