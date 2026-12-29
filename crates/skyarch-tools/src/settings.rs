//! The settings the agent can change, as data: what each is called, by its key and the words
//! people use for it, and which values it takes. The grammar reads it for phrases ("dark mode",
//! "turn off wifi"), the daemon for checking a `set` action's value and carrying it out
//! (`skyarchd`'s `settings` module), the policy for its rules, and the model for what it may set.

/// One setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setting {
    /// Its key, as `set` names it: `theme`, `wifi`.
    pub key: &'static str,
    /// What it is, in a few words, for the model and the person: "the theme", "Wi-Fi".
    pub title: &'static str,
    /// Words people use for it, lowercase: matched whole in a request.
    pub names: &'static [&'static str],
    /// The values it takes.
    pub values: Values,
    /// Other words for its values, lowercase: `("battery saver", "power-saver")`.
    pub aliases: &'static [(&'static str, &'static str)],
    /// Phrases that set it on their own, lowercase: `("dark mode", "dark")`.
    pub phrases: &'static [(&'static str, &'static str)],
    /// Whether a change can leave the person unable to see or use the screen (a display
    /// setting): then it is put back unless they keep it.
    pub risky: bool,
    /// Words a request about it has, lowercase, for a setting many computers lack: the model is
    /// told that this one lacks it only when the request has one. Empty: it is always told.
    pub hints: &'static [&'static str],
    /// The model is told with every request (or one with a hint) that this computer lacks it. The others are told
    /// only to a request that names them: most requests are about none.
    pub always: bool,
    /// A value of it alone says what is meant ("switch to power saver").
    pub by_value: bool,
    /// How it behaves, in a line: told where it is looked up, not with the prompt.
    pub about: &'static str,
    /// It is something to do, not a value: nothing is put back after it.
    pub does: bool,
    /// Another value of it can cost money by itself: the person has to have named that, too.
    pub costs: bool,
    /// What of the settings app it is, as `page: row`. A test there finds what is in none of the lists.
    pub rows: &'static [&'static str],
}

/// What most settings are.
const PLAIN: Setting = Setting {
    key: "",
    title: "",
    names: &[],
    values: Values::Switch,
    aliases: &[],
    phrases: &[],
    risky: false,
    hints: &[],
    always: false,
    by_value: false,
    about: "",
    does: false,
    costs: false,
    rows: &[],
};

/// The values a setting takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Values {
    /// One of these.
    Choice(&'static [&'static str]),
    /// `on` or `off`.
    Switch,
    /// A whole number from 0 to 100.
    Percent,
    /// A whole number between these.
    Number(u32, u32),
    /// What this computer has, which only the daemon knows: these words say what it takes, and the daemon finds
    /// what is meant.
    Words(&'static str),
}

/// Every setting.
pub const SETTINGS: &[Setting] = &[
    Setting {
        key: "theme",
        title: "the theme",
        names: &[
            "theme",
            "appearance",
            "dark mode",
            "light mode",
            "colour scheme",
            "color scheme",
        ],
        values: Values::Choice(&["dark", "light"]),
        aliases: &[("night", "dark"), ("day", "light")],
        phrases: &[
            ("dark mode", "dark"),
            ("dark theme", "dark"),
            ("light mode", "light"),
            ("light theme", "light"),
        ],
        risky: false,
        hints: &[],
        always: true,
        by_value: true,
        rows: &["appearance: Dark or light"],
        ..PLAIN
    },
    Setting {
        key: "wifi",
        title: "Wi-Fi",
        names: &["wifi", "wi fi", "wireless"],
        values: Values::Switch,
        aliases: &[],
        phrases: &[],
        risky: false,
        hints: &[],
        always: true,
        rows: &["network: Wi-Fi"],
        ..PLAIN
    },
    Setting {
        key: "bluetooth",
        title: "Bluetooth",
        names: &["bluetooth"],
        values: Values::Switch,
        aliases: &[],
        phrases: &[],
        risky: false,
        hints: &[],
        always: true,
        rows: &["bluetooth: Bluetooth"],
        ..PLAIN
    },
    Setting {
        key: "power-profile",
        title: "the power profile",
        names: &[
            "power profile",
            "power mode",
            "power saver",
            "performance mode",
        ],
        values: Values::Choice(&["power-saver", "balanced", "performance"]),
        aliases: &[
            ("power saver", "power-saver"),
            ("power saving", "power-saver"),
            ("battery saver", "power-saver"),
            ("saver", "power-saver"),
            ("normal", "balanced"),
        ],
        phrases: &[
            ("power saver mode", "power-saver"),
            ("battery saver", "power-saver"),
            ("performance mode", "performance"),
        ],
        risky: false,
        hints: &[],
        always: true,
        by_value: true,
        rows: &["power: Power profile"],
        ..PLAIN
    },
    Setting {
        key: "brightness",
        title: "the screen brightness",
        names: &["brightness", "screen brightness", "backlight"],
        values: Values::Percent,
        aliases: &[],
        phrases: &[],
        risky: false,
        hints: &[],
        always: true,
        ..PLAIN
    },
    Setting {
        key: "keyboard-light",
        title: "the keyboard's light",
        names: &[
            "keyboard light",
            "keyboard backlight",
            "keyboard lights",
            "keyboard brightness",
        ],
        values: Values::Percent,
        aliases: &[("on", "100"), ("off", "0")],
        phrases: &[],
        risky: false,
        hints: &["keyboard", "keys", "backlit"],
        always: true,
        rows: &["pieces: <name>"],
        ..PLAIN
    },
    Setting {
        key: "charge-limit",
        title: "the battery's charge limit, which spares the battery",
        names: &[
            "charge limit",
            "charging limit",
            "battery limit",
            "battery charge limit",
        ],
        values: Values::Switch,
        aliases: &[],
        phrases: &[],
        risky: false,
        hints: &["battery", "charge", "charging"],
        always: true,
        rows: &["power: Spare the battery"],
        ..PLAIN
    },
    Setting {
        key: "app-usage",
        title: "recording app usage (on this computer only)",
        names: &["app usage", "usage tracking", "app tracking"],
        values: Values::Switch,
        aliases: &[],
        phrases: &[],
        risky: false,
        hints: &[],
        always: true,
        ..PLAIN
    },
    Setting {
        key: "volume",
        title: "the sound volume, in percent",
        names: &["volume", "sound volume", "audio volume"],
        values: Values::Percent,
        aliases: &[
            ("full", "100"),
            ("max", "100"),
            ("maximum", "100"),
            ("half", "50"),
        ],
        phrases: &[],
        risky: false,
        hints: &[],
        always: true,
        rows: &["sound: <volume_name>"],
        ..PLAIN
    },
    Setting {
        key: "mute",
        title: "muting the sound",
        names: &["mute", "muting"],
        values: Values::Switch,
        aliases: &[],
        phrases: &[
            ("mute", "on"),
            ("mute sound", "on"),
            ("mute audio", "on"),
            ("unmute", "off"),
            ("unmute sound", "off"),
            ("unmute audio", "off"),
        ],
        risky: false,
        hints: &[],
        always: true,
        rows: &["sound: Mute"],
        ..PLAIN
    },
    Setting {
        key: "keyboard-layout",
        title: "the keyboard layout",
        names: &["keyboard layout", "keyboard language", "layout"],
        values: Values::Choice(&[
            "us", "gb", "de", "at", "ch", "fr", "be", "es", "it", "pt", "nl", "se", "no", "dk",
            "fi", "pl", "cz", "hu", "ru", "ua", "tr", "jp",
        ]),
        aliases: &[
            ("english", "us"),
            ("american", "us"),
            ("us english", "us"),
            ("british", "gb"),
            ("uk", "gb"),
            ("german", "de"),
            ("austrian", "at"),
            ("swiss", "ch"),
            ("french", "fr"),
            ("belgian", "be"),
            ("spanish", "es"),
            ("italian", "it"),
            ("portuguese", "pt"),
            ("dutch", "nl"),
            ("swedish", "se"),
            ("norwegian", "no"),
            ("danish", "dk"),
            ("finnish", "fi"),
            ("polish", "pl"),
            ("czech", "cz"),
            ("hungarian", "hu"),
            ("russian", "ru"),
            ("ukrainian", "ua"),
            ("turkish", "tr"),
            ("japanese", "jp"),
        ],
        phrases: &[],
        // A layout the person can't type in can lock them out of a password field.
        risky: true,
        hints: &[],
        always: true,
        rows: &["keyboard: Layout"],
        ..PLAIN
    },
    Setting {
        key: "display-scale",
        title: "the focused display's scale",
        names: &["display scale", "screen scale", "scale", "scaling"],
        values: Values::Choice(&["1", "1.25", "1.5", "1.75", "2"]),
        aliases: &[
            ("100%", "1"),
            ("125%", "1.25"),
            ("150%", "1.5"),
            ("175%", "1.75"),
            ("200%", "2"),
            ("1.0", "1"),
            ("2.0", "2"),
        ],
        phrases: &[],
        risky: true,
        hints: &[],
        always: true,
        rows: &["display: Scale"],
        ..PLAIN
    },
    Setting {
        key: "display-mirror",
        title: "mirroring the focused display on the others",
        names: &[
            "mirroring",
            "mirror displays",
            "mirror all displays",
            "display mirroring",
        ],
        values: Values::Switch,
        aliases: &[],
        phrases: &[
            ("mirror displays", "on"),
            ("mirror all displays", "on"),
            ("mirror screens", "on"),
            ("mirror all screens", "on"),
            ("mirror screen", "on"),
            ("stop mirroring", "off"),
            ("extend displays", "off"),
        ],
        risky: true,
        hints: &[],
        always: true,
        ..PLAIN
    },
    Setting {
        key: "accent",
        title: "the accent colour",
        names: &[
            "accent",
            "accent colour",
            "accent color",
            "highlight colour",
            "highlight color",
        ],
        values: Values::Choice(&[
            "blue", "teal", "green", "yellow", "orange", "red", "pink", "purple", "slate",
        ]),
        aliases: &[("grey", "slate"), ("gray", "slate"), ("violet", "purple")],
        rows: &["appearance: Accent", "appearance: Accent colour"],
        ..PLAIN
    },
    Setting {
        key: "text-size",
        title: "the size of text, in percent",
        names: &[
            "text size",
            "font size",
            "bigger text",
            "larger text",
            "smaller text",
        ],
        values: Values::Number(50, 300),
        aliases: &[("normal", "100")],
        rows: &["appearance: Text size"],
        ..PLAIN
    },
    Setting {
        key: "less-motion",
        title: "less motion: windows change without sliding",
        names: &["less motion", "reduce motion", "reduced motion"],
        values: Values::Switch,
        rows: &["appearance: Less motion"],
        ..PLAIN
    },
    Setting {
        key: "app-look",
        title: "GNOME apps in skyarch's look",
        names: &["app look", "skyarch look"],
        values: Values::Switch,
        about: "Apps have it from the next time they open.",
        rows: &["appearance: Apps in skyarch's look"],
        ..PLAIN
    },
    Setting {
        key: "bar",
        title: "where the bar is",
        names: &["bar position", "top bar", "bottom bar", "the bar"],
        values: Values::Choice(&["top", "bottom"]),
        rows: &["appearance: Bar"],
        ..PLAIN
    },
    Setting {
        key: "dock",
        title: "the dock with the pinned apps",
        names: &["dock"],
        values: Values::Switch,
        rows: &["appearance: Dock"],
        ..PLAIN
    },
    Setting {
        key: "wallpaper",
        title: "skyarch's wallpaper, the sky over the sea",
        names: &["wallpaper", "desktop background"],
        values: Values::Switch,
        about: "Off leaves the background to another program. skyarch can't show a picture of the person's own.",
        rows: &["appearance: The sky over the sea"],
        ..PLAIN
    },
    Setting {
        key: "sky-city",
        title: "the city whose sky the wallpaper shows",
        names: &["sky city", "whose sky", "wallpaper city"],
        values: Values::Words("a city, or auto for the time zone's"),
        rows: &["appearance: Whose sky"],
        ..PLAIN
    },
    Setting {
        key: "hand-pointer",
        title: "the hand over what can be clicked, in all apps",
        names: &["hand pointer", "hand cursor"],
        values: Values::Switch,
        rows: &["appearance: Hand over what can be clicked"],
        ..PLAIN
    },
    Setting {
        key: "agent-pointer",
        title: "the agent's own pointer, which shows where it clicks",
        names: &[
            "agent pointer",
            "agents pointer",
            "agent's pointer",
            "agent cursor",
            "your pointer",
            "your cursor",
        ],
        values: Values::Switch,
        rows: &["appearance: Agent's pointer"],
        ..PLAIN
    },
    Setting {
        key: "do-not-disturb",
        title: "do not disturb: the notifications of apps don't come up, and wait behind the bell in the bar",
        names: &[
            "do not disturb",
            "dnd",
            "quiet notifications",
            "mute notifications",
        ],
        values: Values::Switch,
        ..PLAIN
    },
    Setting {
        key: "icons",
        title: "the set of app icons, for the light and the dark theme",
        names: &["icons", "icon set", "app icons", "icon theme"],
        values: Values::Words(
            "a set's name for both themes, or light or dark and the name for one",
        ),
        about: "A draft that a developer agent drew can be named too: it becomes a set, and is used.",
        rows: &[
            "icons: Use it",
            "icons: <&set.name>",
            "icon_drafts: Use",
            "icon_drafts: <&draft.name>",
            "icon_drafts: <&format!>",
        ],
        ..PLAIN
    },
    Setting {
        key: "screenshot-kind",
        title: "what the screenshot tool begins with",
        names: &["screenshot kind", "screenshot tool"],
        values: Values::Choice(&["screen", "window", "area"]),
        ..PLAIN
    },
    Setting {
        key: "key-repeat-delay",
        title: "after how many milliseconds a held key repeats",
        names: &["key repeat", "repeat delay", "held key"],
        values: Values::Number(150, 2000),
        rows: &["keyboard: Repeat a held key after"],
        ..PLAIN
    },
    Setting {
        key: "key-repeat-speed",
        title: "how many times a second a held key repeats",
        names: &["key repeat", "repeat speed", "repeat rate", "held key"],
        values: Values::Number(1, 100),
        rows: &["keyboard: Then as fast as"],
        ..PLAIN
    },
    Setting {
        key: "pointer-speed",
        title: "the speed of the mouse and the touchpad",
        names: &[
            "pointer speed",
            "mouse speed",
            "touchpad speed",
            "trackpad speed",
            "cursor speed",
            "mouse sensitivity",
            "mouse faster",
            "mouse slower",
            "pointer faster",
            "pointer slower",
        ],
        values: Values::Number(0, 100),
        aliases: &[("normal", "50")],
        about: "50 is the usual speed.",
        rows: &["keyboard: Speed"],
        ..PLAIN
    },
    Setting {
        key: "pointer-acceleration",
        title: "pointer acceleration: faster moves go further",
        names: &["pointer acceleration", "mouse acceleration", "acceleration"],
        values: Values::Switch,
        rows: &["keyboard: Acceleration"],
        ..PLAIN
    },
    Setting {
        key: "mouse-scrolling",
        title: "natural scrolling with the mouse: the page follows the fingers",
        names: &[
            "natural scrolling",
            "scroll direction",
            "scrolling",
            "mouse scrolling",
        ],
        values: Values::Switch,
        aliases: &[("natural", "on")],
        rows: &["keyboard: Natural scrolling"],
        ..PLAIN
    },
    Setting {
        key: "touchpad-scrolling",
        title: "natural scrolling with the touchpad: the page follows the fingers",
        names: &[
            "natural scrolling",
            "scroll direction",
            "scrolling",
            "touchpad scrolling",
            "trackpad scrolling",
        ],
        values: Values::Switch,
        aliases: &[("natural", "on")],
        rows: &["keyboard: Natural scrolling"],
        ..PLAIN
    },
    Setting {
        key: "left-handed",
        title: "the mouse's buttons swapped, for the left hand",
        names: &[
            "left handed",
            "left hand",
            "swap mouse buttons",
            "mouse buttons",
        ],
        values: Values::Switch,
        rows: &["keyboard: Left-handed"],
        ..PLAIN
    },
    Setting {
        key: "tap-to-click",
        title: "a tap on the touchpad clicks",
        names: &["tap to click", "tapping"],
        values: Values::Switch,
        rows: &["keyboard: Tap to click"],
        ..PLAIN
    },
    Setting {
        key: "touchpad-while-typing",
        title: "the touchpad is off while a key is typed",
        names: &[
            "touchpad while typing",
            "trackpad while typing",
            "palm rejection",
        ],
        values: Values::Switch,
        about: "On: it is off while typing.",
        rows: &["keyboard: Off while typing"],
        ..PLAIN
    },
    Setting {
        key: "keyboard-reset",
        title: "forgetting what was chosen for the keyboard, mouse and touchpad",
        names: &[
            "reset keyboard",
            "reset mouse",
            "reset touchpad",
            "reset pointer",
        ],
        values: Values::Choice(&["now"]),
        does: true,
        rows: &["pieces: Forget what was chosen here"],
        ..PLAIN
    },
    Setting {
        key: "night-light",
        title: "the night light, which makes the light warmer",
        names: &["night light", "night mode", "warmer light", "blue light"],
        values: Values::Choice(&["off", "on", "night"]),
        aliases: &[
            ("sunset", "night"),
            ("at night", "night"),
            ("auto", "night"),
            ("automatic", "night"),
        ],
        about: "night: from sunset to sunrise.",
        rows: &["display: Warmer light"],
        ..PLAIN
    },
    Setting {
        key: "night-light-warmth",
        title: "how warm the night light is, in Kelvin: less is warmer",
        names: &[
            "warmth",
            "night light warmth",
            "colour temperature",
            "color temperature",
        ],
        values: Values::Number(2500, 6000),
        rows: &["display: Warmth"],
        ..PLAIN
    },
    Setting {
        key: "display-resolution",
        title: "the focused display's resolution",
        names: &["resolution", "display resolution", "screen resolution"],
        values: Values::Words("a size the display has, like 1920x1080"),
        risky: true,
        rows: &["display: Resolution"],
        ..PLAIN
    },
    Setting {
        key: "display-refresh-rate",
        title: "the focused display's refresh rate",
        names: &["refresh rate", "hertz"],
        values: Values::Words("a rate the display has, like 60"),
        risky: true,
        rows: &["display: Refresh rate"],
        ..PLAIN
    },
    Setting {
        key: "display-turned",
        title: "how the focused display's picture is turned, in degrees to the right",
        names: &[
            "rotate screen",
            "rotate display",
            "turn screen",
            "portrait mode",
            "display turned",
            "screen rotation",
            "display rotation",
        ],
        values: Values::Choice(&["0", "90", "180", "270"]),
        aliases: &[
            ("normal", "0"),
            ("landscape", "0"),
            ("portrait", "90"),
            ("upside down", "180"),
        ],
        risky: true,
        rows: &["display: Turned"],
        ..PLAIN
    },
    Setting {
        key: "display-position",
        title: "where the focused display is, seen from the other one",
        names: &["display position", "screen position", "monitor position"],
        values: Values::Choice(&["right", "left", "above", "below"]),
        risky: true,
        rows: &["display: Position"],
        ..PLAIN
    },
    Setting {
        key: "speakers",
        title: "where the sound comes out",
        names: &[
            "speakers",
            "speaker",
            "headphones",
            "sound output",
            "audio output",
            "loudspeaker",
        ],
        values: Values::Words("one of the outputs"),
        rows: &["sound: <name>"],
        ..PLAIN
    },
    Setting {
        key: "microphone",
        title: "the microphone that programs use",
        names: &["microphone", "mic", "audio input", "sound input"],
        values: Values::Words("one of the microphones"),
        rows: &["sound: <name>"],
        ..PLAIN
    },
    Setting {
        key: "microphone-volume",
        title: "the microphone's volume, in percent",
        names: &["microphone volume", "mic volume", "microphone level"],
        values: Values::Percent,
        rows: &["sound: <volume_name>"],
        ..PLAIN
    },
    Setting {
        key: "microphone-mute",
        title: "muting the microphone",
        names: &[
            "mute microphone",
            "mute mic",
            "unmute microphone",
            "unmute mic",
        ],
        values: Values::Switch,
        rows: &["sound: Mute"],
        ..PLAIN
    },
    Setting {
        key: "screen-off",
        title: "after how many idle minutes the screen goes off",
        names: &[
            "screen off",
            "screen timeout",
            "turn off the screen",
            "turn the screen off",
            "screen turns off",
            "screen go off",
            "screen goes off",
            "display off",
            "screen stays on",
            "screen stay on",
            "screen go dark",
        ],
        values: Values::Words("minutes or never; battery or plugged before it for one of the two"),
        rows: &["idle: Turn the screen off after"],
        ..PLAIN
    },
    Setting {
        key: "lock-after",
        title: "after how many idle minutes the screen is locked",
        names: &[
            "lock after",
            "auto lock",
            "lock automatically",
            "screen lock",
            "locks",
        ],
        values: Values::Words("minutes or never; battery or plugged before it for one of the two"),
        rows: &["idle: Lock after"],
        ..PLAIN
    },
    Setting {
        key: "suspend-after",
        title: "after how many idle minutes the computer sleeps",
        names: &[
            "suspend after",
            "suspend",
            "sleep",
            "sleeps",
            "go to sleep",
            "sleep time",
        ],
        values: Values::Words("minutes or never; battery or plugged before it for one of the two"),
        rows: &["idle: Suspend after"],
        ..PLAIN
    },
    Setting {
        key: "lid",
        title: "what closing the lid does",
        names: &["lid", "closing the lid"],
        values: Values::Choice(&["suspend", "lock", "nothing"]),
        aliases: &[("sleep", "suspend")],
        about: "With another display on, the computer goes on in any case.",
        rows: &["idle: Closing the lid"],
        ..PLAIN
    },
    Setting {
        key: "keep-awake",
        title: "keeping the computer awake for a while",
        names: &["keep awake", "stay awake", "caffeine", "awake"],
        values: Values::Words("minutes, on until it is turned off, or off"),
        rows: &["idle: Keep awake"],
        ..PLAIN
    },
    Setting {
        key: "lock",
        title: "locking the screen",
        names: &[
            "lock screen",
            "lock the screen",
            "lock my screen",
            "lock the computer",
            "lock my computer",
        ],
        values: Values::Choice(&["now"]),
        phrases: &[("lock screen", "now"), ("lock computer", "now")],
        does: true,
        rows: &["idle: Lock now", "idle: Lock"],
        ..PLAIN
    },
    Setting {
        key: "default-app",
        title: "which app is the default for a kind of thing",
        names: &[
            "default app",
            "default apps",
            "default browser",
            "default terminal",
            "default email",
            "default mail",
            "default calendar",
            "default editor",
            "default player",
            "default viewer",
            "default file manager",
            "by default",
            "as my default",
            "as default",
            "as the default",
            "my default",
        ],
        values: Values::Words("the kind and the app, like web browser Firefox"),
        about: "Kinds: web browser, email, calendar, file manager, text editor, image viewer, PDF viewer, video player, music player, terminal; or a file's ending, like .py.",
        rows: &[
            "defaults: <name>",
            "defaults: <kind.name>",
            "defaults: Terminal",
            "defaults: <&name>",
            "defaults: Add a file type",
            "defaults: Add",
            "defaults: <&format!>",
        ],
        ..PLAIN
    },
    Setting {
        key: "shortcut",
        title: "the keyboard shortcuts",
        names: &[
            "on super",
            "to super",
            "with super",
            "shortcut",
            "shortcuts",
            "hotkey",
            "keybinding",
            "key binding",
            "key combination",
        ],
        values: Values::Words(
            "what the shortcut does or the app it opens, then its keys (Super+Shift+S), none, or default",
        ),
        about: "Keys that something has already are told with what has them: ask, and add instead to take them over. An app's name makes a shortcut that opens it. all default puts every shortcut back.",
        rows: &[
            "shortcuts: <&title>",
            "shortcuts: <name>",
            "shortcuts: Reset",
            "shortcuts: Reset all",
            "shortcuts: Add a shortcut",
            "shortcuts: <&format!>",
            "shortcuts: Choose keys",
            "choose: Other keys",
            "choose: Swap",
            "choose: <words>",
        ],
        ..PLAIN
    },
    Setting {
        key: "agent",
        title: "the system agent: which agent answers new chats",
        names: &[
            "system agent",
            "main agent",
            "default agent",
            "new chats",
            "my agent",
        ],
        values: Values::Words("an agent's name"),
        costs: true,
        about: "A chat that has its own choice in its header keeps it.",
        rows: &["agents: New chats"],
        ..PLAIN
    },
    Setting {
        key: "model",
        title: "an agent's model and effort for new chats",
        names: &["model", "models", "effort"],
        values: Values::Words(
            "the agent, the model and the effort, like Claude Code Opus low; what is clear can be left out",
        ),
        costs: true,
        about: "It counts from the next request on, also in this chat unless its header has a choice of its own. Another agent answers new chats only once agent is set to it. Several that fit are told: ask which one.",
        rows: &["agents: <name>", "effort: Auto"],
        ..PLAIN
    },
    Setting {
        key: "developer",
        title: "the default developer agent",
        names: &[
            "developer agent",
            "development agent",
            "coding agent",
            "developer",
            "agent for development",
            "for development",
        ],
        values: Values::Words("a developer agent's name, or ask"),
        costs: true,
        rows: &["agents: Default agent for development"],
        ..PLAIN
    },
    Setting {
        key: "agent-in-terminal",
        title: "skyarch's copy of an agent for the person's own use in the terminal",
        names: &["agent in the terminal", "agent in terminal"],
        values: Values::Words("the agent, then on or off"),
        rows: &["agents: Also use it yourself in the terminal"],
        ..PLAIN
    },
    Setting {
        key: "agents-refresh",
        title: "asking the agents again which models and versions they have",
        names: &[
            "refresh agents",
            "new models",
            "agent versions",
            "versions of the agents",
        ],
        values: Values::Choice(&["now"]),
        does: true,
        rows: &["agents: Refresh"],
        ..PLAIN
    },
    Setting {
        key: "local-models",
        title: "the memory that local models take",
        names: &[
            "free memory",
            "free up memory",
            "unload model",
            "unload models",
        ],
        values: Values::Choice(&["rest"]),
        does: true,
        about: "rest frees it: a model is loaded again when it is asked.",
        ..PLAIN
    },
    Setting {
        key: "voice",
        title: "talking to the agent",
        names: &["voice", "voice control", "talk to you"],
        values: Values::Switch,
        rows: &["voice: Talk to the agent"],
        ..PLAIN
    },
    Setting {
        key: "talk-key",
        title: "the key that is held to talk to the agent",
        names: &["talk key", "push to talk"],
        values: Values::Words("keys, or default"),
        rows: &["talk_key: ", "talk_key: <which.title>", "talk_key: Reset"],
        ..PLAIN
    },
    Setting {
        key: "dictation-key",
        title: "the key that is held to dictate into an app",
        names: &["dictation key", "dictation", "dictate"],
        values: Values::Words("keys, or default"),
        rows: &["talk_key: ", "talk_key: <which.title>", "talk_key: Reset"],
        ..PLAIN
    },
    Setting {
        key: "voice-language",
        title: "the language the person speaks to the agent",
        names: &["spoken language", "voice language", "language i speak"],
        values: Values::Words("a language's code, like en or fi, or auto for the system's"),
        rows: &["voice: Language you speak"],
        ..PLAIN
    },
    Setting {
        key: "voice-model",
        title: "the model that understands speech",
        names: &["speech model", "voice model", "speech recognition"],
        values: Values::Words("a speech model that is here, or auto"),
        rows: &["voice: <>"],
        ..PLAIN
    },
    Setting {
        key: "voice-stop",
        title: "listening for the word stop",
        names: &["stop word", "listen for stop"],
        values: Values::Choice(&["spoken", "always", "never"]),
        rows: &["voice: Listen for “stop”"],
        ..PLAIN
    },
    Setting {
        key: "voice-interrupt",
        title: "interrupting the agent by speaking",
        names: &["interrupt"],
        values: Values::Switch,
        rows: &["voice: Let me interrupt it"],
        ..PLAIN
    },
    Setting {
        key: "read-aloud",
        title: "when the agent speaks its answers",
        names: &[
            "read aloud",
            "reading aloud",
            "speak answers",
            "speak your answers",
            "speak the answers",
            "read answers",
            "spoken answers",
        ],
        values: Values::Choice(&["spoken", "always", "never"]),
        aliases: &[("on", "always"), ("off", "never")],
        about: "spoken: when the request was spoken.",
        rows: &["voice: Speak the answers"],
        ..PLAIN
    },
    Setting {
        key: "reading-voice",
        title: "the voice that answers are spoken with",
        names: &[
            "your voice",
            "different voice",
            "another voice",
            "reading voice",
        ],
        values: Values::Words("a voice that is here, or auto"),
        rows: &["voice: <>"],
        ..PLAIN
    },
    Setting {
        key: "reading-speed",
        title: "how fast answers are spoken, in percent",
        names: &[
            "reading speed",
            "talk faster",
            "speak faster",
            "talk slower",
            "speak slower",
            "speaking speed",
        ],
        values: Values::Number(50, 200),
        aliases: &[("normal", "100")],
        rows: &["voice: How fast"],
        ..PLAIN
    },
    Setting {
        key: "voice-microphone",
        title: "the microphone that the agent listens with",
        names: &["microphone for voice", "voice microphone"],
        values: Values::Words("one of the microphones, or auto"),
        rows: &["voice: Microphone"],
        ..PLAIN
    },
    Setting {
        key: "voice-speaker",
        title: "where the agent's voice comes out",
        names: &["voice speaker", "voice loudspeaker"],
        values: Values::Words("one of the outputs, or auto"),
        rows: &["voice: Loudspeaker"],
        ..PLAIN
    },
    Setting {
        key: "skill",
        title: "a skill or a workflow, on or off",
        names: &["skill", "skills", "workflow", "workflows"],
        values: Values::Words("the skill's name, then on or off"),
        about: "System skills are for the system agent, developer skills for the developer agents, and workflows are started by the person with /name. One that brings tools or programs and was never on, or has changed, shows first what it may do.",
        rows: &["skills: <name>"],
        ..PLAIN
    },
    Setting {
        key: "feature",
        title: "a feature that was built for the person, on or off",
        names: &["feature", "features", "custom feature", "custom features"],
        values: Values::Words("the feature's name, then on or off"),
        about: "A version of skyarch with it is built, which takes minutes; it is used after the next login.",
        rows: &[
            "features: <&feature.name>",
            "features: <text>",
            "features: <on>",
        ],
        ..PLAIN
    },
    Setting {
        key: "time-zone",
        title: "the time zone",
        names: &["time zone", "timezone"],
        values: Values::Words("a city, or a zone like Europe/London"),
        about: "The person's password may be asked for, by the system.",
        rows: &["region: Time zone"],
        ..PLAIN
    },
    Setting {
        key: "automatic-time",
        title: "setting the clock from the network",
        names: &[
            "automatic time",
            "network time",
            "automatic clock",
            "set the clock",
        ],
        values: Values::Switch,
        about: "The person's password may be asked for, by the system.",
        rows: &["region: Set the clock from the network"],
        ..PLAIN
    },
    Setting {
        key: "language",
        title: "the language of the system and its apps",
        names: &["system language", "language"],
        values: Values::Words("a language, with its country if there are several"),
        about: "It is used after the next login. The person's password is asked for, by the system.",
        rows: &["region: Language"],
        ..PLAIN
    },
    Setting {
        key: "formats",
        title: "whose dates, numbers and paper sizes are used",
        names: &["formats", "date format", "number format", "paper size"],
        values: Values::Words("a language with its country"),
        about: "It is used after the next login. The person's password is asked for, by the system.",
        rows: &["region: Formats"],
        ..PLAIN
    },
    Setting {
        key: "updates",
        title: "updates of skyarch, the system and the apps",
        names: &[
            "updates",
            "up to date",
            "system update",
            "update skyarch",
            "update my computer",
            "update the system",
            "update everything",
            "update the apps",
        ],
        values: Values::Choice(&["check", "install", "stop"]),
        aliases: &[("now", "install"), ("look", "check")],
        does: true,
        about: "Its value says what there is and how far it is. install starts what the page Updates does: the person types their password there, never the agent.",
        rows: &[
            "updates: Check now",
            "updates: <&on>",
            "updates: <name>",
            "updates: Update",
            "updates: Update anyway",
            "updates: Stop",
            "updates: ",
        ],
        ..PLAIN
    },
    Setting {
        key: "daily-updates",
        title: "looking for updates once a day",
        names: &["daily updates", "look for updates", "updates once a day"],
        values: Values::Switch,
        rows: &["updates: Look for updates once a day"],
        ..PLAIN
    },
    Setting {
        key: "wifi-network",
        title: "the Wi-Fi network in use, of those that are known here",
        names: &[
            "wifi network",
            "wi fi network",
            "to the network",
            "join the network",
            "connect to wifi",
            "connect to wi fi",
            "which network",
        ],
        values: Values::Words("a known network's name, or none to leave"),
        rows: &[
            "network: <&network.name>",
            "network: Connect",
            "network: <word>",
        ],
        ..PLAIN
    },
    Setting {
        key: "wifi-by-itself",
        title: "whether a known Wi-Fi network is joined by itself",
        names: &[
            "connect by itself",
            "connect automatically",
            "join automatically",
        ],
        values: Values::Words("the network's name, then on or off"),
        rows: &["network: Connect by itself"],
        ..PLAIN
    },
    Setting {
        key: "wired",
        title: "the network cable's connection",
        names: &["wired", "ethernet", "network cable"],
        values: Values::Switch,
        rows: &["network: <&port.name>"],
        ..PLAIN
    },
    Setting {
        key: "bluetooth-device",
        title: "connecting a Bluetooth device that is paired",
        names: &[
            "bluetooth device",
            "headphones",
            "headset",
            "earbuds",
            "airpods",
            "connect my",
        ],
        values: Values::Words("a paired device's name, then on or off"),
        rows: &["bluetooth: <&device.name>", "bluetooth: <word>"],
        ..PLAIN
    },
];

/// Something in the settings app that the agent leaves to the person, and why. Asked for it, the agent opens the page
/// and says what to press there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theirs {
    /// Its key, as `set` names it: `sign-in`.
    pub key: &'static str,
    /// Words people use for it, lowercase: matched whole in a request.
    pub names: &'static [&'static str],
    /// The page of the settings app, as `skyarch-settings` takes it.
    pub page: &'static str,
    pub why: &'static str,
    /// What to press there, as one sentence.
    pub press: &'static str,
    /// As [`Setting::rows`].
    pub rows: &'static [&'static str],
}

/// All that is left to the person.
pub const THEIRS: &[Theirs] = &[
    Theirs {
        key: "api-key",
        names: &[
            "api key",
            "api keys",
            "api model",
            "api models",
            "hugging face token",
        ],
        page: "api",
        why: "keys are secrets, and models paid by use cost money",
        press: "Press Add a service, choose it, and paste the key; the models are switched on in the same list.",
        rows: &[
            "api: <name>",
            "api: <model.shown>",
            "api: <text>",
            "api: Add a service",
            "api: <&format!>",
            "api: Save",
            "api: Add",
            "local: Hugging Face token",
            "api: <go>",
            "api: Done",
            "agents: Add a provider",
            "agents: Add a server",
            "agents: Add",
        ],
    },
    Theirs {
        key: "sign-in",
        names: &[
            "sign in to claude",
            "sign in to codex",
            "sign in to the agent",
            "sign out of claude",
            "sign out of codex",
            "agent account",
            "agent accounts",
        ],
        page: "agents",
        why: "accounts and passwords are only the person's",
        press: "Press Sign in at the agent; Sign out is under its More.",
        rows: &[
            "agents: Sign in",
            "agents: Sign out",
            "agents: Also sign out, and delete its settings",
        ],
    },
    Theirs {
        key: "agent-install",
        names: &[
            "install claude code",
            "install codex",
            "install pi",
            "install opencode",
            "install antigravity",
            "remove the agent",
        ],
        page: "agents",
        why: "another program would get to act for the person",
        press: "Press Install at the agent; Remove is under its More.",
        rows: &["agents: Install", "agents: Remove"],
    },
    Theirs {
        key: "local-model",
        names: &[
            "download a model",
            "install a model",
            "llama.cpp",
            "llama cpp",
            "local model",
            "local models",
        ],
        page: "local",
        why: "a model is many gigabytes to fetch, and gone when it is removed",
        press: "Press Find a model, or Use a file you have; the switch or the bin at a model starts or removes it.",
        rows: &[
            "local: Find a model",
            "local: Use a file you have",
            "local: <one.name>",
            "local: <model.shown>",
            "local: <text>",
            "local: Download",
            "local: llama.cpp",
            "local: Install",
            "local: <&quant.name>",
            "local: ",
            "local: <title>",
            "local: Delete",
        ],
    },
    Theirs {
        key: "model-clicks",
        names: &[
            "how a model clicks",
            "click positions",
            "calibrate the model",
            "thousandths or pixels",
        ],
        page: "local",
        why: "in the wrong one the agent clicks beside everything, and a check may cost money",
        press: "Press the mouse at a model, here or in API models; Check now finds which numbers it gives.",
        rows: &[
            "positions: What it gives",
            "positions: <&format!>",
            "positions: Check now",
            "positions: Done",
        ],
    },
    Theirs {
        key: "new-network",
        names: &[
            "wifi password",
            "wi fi password",
            "new network",
            "hidden network",
            "forget the network",
            "forget network",
        ],
        page: "network",
        why: "it needs the network's password, and one that is forgotten needs it again",
        press: "Choose the network and type its password; Forget is under its details.",
        rows: &[
            "network: Join a hidden network",
            "network: Forget",
            "network: Open the page",
            "network: <&known.name>",
        ],
    },
    Theirs {
        key: "pairing",
        names: &["pair my", "pair a", "bluetooth pairing", "unpair"],
        page: "bluetooth",
        why: "both sides have to show the same code, which only the person sees",
        press: "Switch the device to pairing, choose it under Nearby and compare the code; the bin at a device forgets it.",
        rows: &[
            "bluetooth: <yes>",
            "bluetooth: Forget",
            "bluetooth: <&format!>",
        ],
    },
    Theirs {
        key: "display-use",
        names: &[
            "use this display",
            "turn off this display",
            "disable the display",
            "disable the monitor",
            "reset the displays",
        ],
        page: "display",
        why: "with the wrong display off nothing can be seen",
        press: "Choose the display, switch Use this display, and press Keep.",
        rows: &["display: Use this display", "display: Keep"],
    },
    Theirs {
        key: "clock",
        names: &["set the time", "change the time", "set the date"],
        page: "region",
        why: "a wrong clock breaks sign-ins and secure websites",
        press: "Switch off Set the clock from the network, and press Change at the clock.",
        rows: &["region: ", "region: Change", "region: Set"],
    },
    Theirs {
        key: "login-keyboard",
        names: &["login screen keyboard", "keyboard at login"],
        page: "keyboard",
        why: "with a wrong layout the person can't type their password at the login screen",
        press: "Press Use it there too, below the layout.",
        rows: &[
            "keyboard: At the login screen and in the console",
            "keyboard: Use it there too",
        ],
    },
    Theirs {
        key: "awake-holders",
        names: &["keeps it awake", "keeping it awake", "kept awake"],
        page: "power",
        why: "another program asked for it, and may be in the middle of something",
        press: "Press End at the program that keeps it awake.",
        rows: &[
            "idle: Kept awake at the moment",
            "idle: <name>",
            "idle: End",
            "idle: <&format!>",
        ],
    },
    Theirs {
        key: "voice-models",
        names: &["download a voice", "another speech model"],
        page: "voice",
        why: "it is a large download, and gone when it is removed",
        press: "Press the download sign at the voice or the model.",
        rows: &[
            "downloads: <&model.name>",
            "voice: Try it",
            "voice: Hear how it sounds",
            "voice: Play",
        ],
    },
    Theirs {
        key: "skill-files",
        names: &[
            "add a skill",
            "remove a skill",
            "delete a skill",
            "remove the skill",
            "write a skill",
            "add a workflow",
            "delete a workflow",
        ],
        page: "skills",
        why: "a skill's files change what the agent does from now on",
        press: "Choose the tab for its kind, and press New, Add from a folder or Add a file; Edit and the bin are at a skill.",
        rows: &[
            "skills: Add a file",
            "skills: Add from a folder",
            "skills: New",
            "skills: Edit",
            "skills: <&words>",
            "skills: <spoken>",
        ],
    },
    Theirs {
        key: "feature-build",
        names: &["build a feature", "build me a feature"],
        page: "features",
        why: "a developer agent changes skyarch itself, and the person says what",
        press: "Press Have one built, and say what you miss.",
        rows: &["features: Have one built"],
    },
    Theirs {
        key: "icon-sets",
        names: &[
            "draw icons",
            "new icon set",
            "delete the icon set",
            "rename the icon set",
        ],
        page: "icons",
        why: "sets hold the person's own pictures, and a deleted one is gone",
        press: "Choose the set: Rename, Duplicate and the bin are at its top, and Have a set drawn is below the list.",
        rows: &[
            "icons: New set",
            "icons: Have a set drawn",
            "icons: Draw the missing ones",
            "icons: Have it drawn…",
            "icons: Duplicate",
            "icons: Rename…",
            "icons: Delete this set",
            "icons: Change…",
            "icons: Choose…",
            "icons: Take out",
            "icons: <&app.name>",
            "icons: <&line.app.name>",
            "icons: <yes>",
            "icon_drafts: <&line.name>",
            "icon_drafts: Change…",
            "icon_drafts: Redo…",
            "icon_drafts: Throw this draft away",
        ],
    },
    Theirs {
        key: "approvals",
        names: &[
            "approval",
            "approvals",
            "without asking",
            "stop asking",
            "private app",
            "private apps",
            "may use the desktop",
        ],
        page: "agents",
        why: "what the agent may do without asking is decided by the person alone",
        press: "Approvals are answered on the card where they come up; there is nothing that switches them off.",
        rows: &[],
    },
    Theirs {
        key: "own-version",
        names: &["official version", "own version", "switch version"],
        page: "about",
        why: "a version that doesn't start could leave the person without their desktop",
        press: "Choose the version there; it is used after the next login.",
        rows: &["about: <text>", "about: <&name>", "about: <name>"],
    },
    Theirs {
        key: "instructions",
        names: &[
            "your instructions",
            "agent instructions",
            "agent s instructions",
            "system prompt",
            "system instructions",
        ],
        page: "skills",
        why: "what the system agent is told is the person's own text",
        press: "Press Edit at Instructions, on the tab System; Back to the original is in the same window.",
        rows: &[
            "skills: Instructions",
            "editor: Save",
            "editor: Back to the original",
        ],
    },
    Theirs {
        key: "nvidia-driver",
        names: &["nvidia", "graphics driver"],
        page: "about",
        why: "a driver that doesn't fit leaves the screen black, and the system asks for the password",
        press: "Press Open at NVIDIA's driver, under Computer; it is there only on computers with such a card.",
        rows: &["about: NVIDIA's driver", "about: Open"],
    },
    Theirs {
        key: "shortcut-tour",
        names: &["shortcut tour", "shortcuts tour"],
        page: "shortcuts",
        why: "it is practised with the person's own keys",
        press: "Press Start at Tour.",
        rows: &["shortcuts: Tour", "shortcuts: Start"],
    },
];

/// What is left to the person, by its key.
pub fn theirs(key: &str) -> Option<&'static Theirs> {
    THEIRS.iter().find(|t| t.key == key)
}

/// The setting with this key.
pub fn setting(key: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.key == key)
}

impl Setting {
    /// The value `said` means for this setting, as `set` takes it: `"On"` is `on`, `"50%"` is
    /// `50`, `"battery saver"` is `power-saver`.
    pub fn value(&self, said: &str) -> Result<String, String> {
        let whole = said.trim();
        let said = whole.trim_end_matches('.').to_lowercase();
        let said = self
            .aliases
            .iter()
            .find(|(alias, _)| *alias == said)
            .map_or(said.as_str(), |(_, value)| value);
        match self.values {
            Values::Choice(values) => values
                .iter()
                .find(|v| **v == said || v.replace('-', " ") == said)
                .map(|v| (*v).to_owned())
                .ok_or_else(|| format!("{} takes {}, not {said:?}", self.key, values.join(", "))),
            Values::Switch => match said {
                "on" | "true" | "yes" | "enabled" | "enable" | "1" => Ok("on".into()),
                "off" | "false" | "no" | "disabled" | "disable" | "0" => Ok("off".into()),
                _ => Err(format!("{} is on or off, not {said:?}", self.key)),
            },
            Values::Percent => said
                .trim_end_matches('%')
                .trim_end_matches(" percent")
                .trim()
                .parse::<u8>()
                .ok()
                .filter(|p| *p <= 100)
                .map(|p| p.to_string())
                .ok_or_else(|| format!("{} is a percentage, 0 to 100, not {said:?}", self.key)),
            Values::Number(least, most) => said
                .split([' ', '%'])
                .next()
                .and_then(|number| number.parse::<u32>().ok())
                .filter(|number| (least..=most).contains(number))
                .map(|number| number.to_string())
                .ok_or_else(|| {
                    format!("{} is a number, {least} to {most}, not {said:?}", self.key)
                }),
            // As it was said: names of models and of apps have capitals.
            Values::Words(_) if !whole.is_empty() => Ok(whole.to_owned()),
            Values::Words(takes) => Err(format!("{} takes {takes}", self.key)),
        }
    }

    /// The values it takes, in words: `dark or light`, `on or off`, `0 to 100`.
    pub fn takes(&self) -> String {
        match self.values {
            Values::Choice(values) => values.join(" or "),
            Values::Switch => "on or off".into(),
            Values::Percent => "0 to 100".into(),
            Values::Number(least, most) => format!("{least} to {most}"),
            Values::Words(takes) => takes.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_as_people_say_them() {
        let theme = setting("theme").unwrap();
        assert_eq!(theme.value("Dark").unwrap(), "dark");
        assert_eq!(theme.value("night").unwrap(), "dark");
        assert!(theme.value("blue").is_err());
        let wifi = setting("wifi").unwrap();
        assert_eq!(wifi.value("enabled").unwrap(), "on");
        assert_eq!(wifi.value("OFF").unwrap(), "off");
        let brightness = setting("brightness").unwrap();
        assert_eq!(brightness.value("50%").unwrap(), "50");
        assert_eq!(brightness.value("70 percent").unwrap(), "70");
        assert!(brightness.value("150").is_err());
        let light = setting("keyboard-light").unwrap();
        assert_eq!(light.value("Off").unwrap(), "0");
        assert_eq!(light.value("40%").unwrap(), "40");
        let power = setting("power-profile").unwrap();
        assert_eq!(power.value("battery saver").unwrap(), "power-saver");
        assert_eq!(power.value("power saver").unwrap(), "power-saver");
        assert_eq!(power.value("Performance").unwrap(), "performance");
    }

    #[test]
    fn what_is_left_to_the_person_says_why_and_what_to_press() {
        for one in THEIRS {
            assert!(setting(one.key).is_none(), "{}", one.key);
            assert!(
                !one.why.is_empty() && one.press.ends_with('.'),
                "{}",
                one.key
            );
        }
    }

    #[test]
    fn numbers_and_words_are_taken_as_they_are_said() {
        assert_eq!(setting("text-size").unwrap().value("125 %").unwrap(), "125");
        assert_eq!(
            setting("text-size").unwrap().value("normal").unwrap(),
            "100"
        );
        assert!(setting("text-size").unwrap().value("20").is_err());
        let model = setting("model").unwrap();
        assert_eq!(
            model.value(" Claude Code Opus low ").unwrap(),
            "Claude Code Opus low"
        );
        assert!(model.value(" ").is_err());
    }

    #[test]
    fn keys_are_unique_and_phrases_give_valid_values() {
        for (i, s) in SETTINGS.iter().enumerate() {
            assert!(SETTINGS[..i].iter().all(|o| o.key != s.key), "{}", s.key);
            for (phrase, value) in s.phrases {
                assert_eq!(&s.value(value).unwrap(), value, "{phrase}");
            }
            // A request that names a setting has one of its hints.
            for name in s.names {
                let hinted = name.split(' ').any(|word| s.hints.contains(&word));
                assert!(s.hints.is_empty() || hinted, "{name}");
            }
            for (_, value) in s.aliases {
                assert!(s.value(value).is_ok(), "{value}");
            }
        }
    }
}
