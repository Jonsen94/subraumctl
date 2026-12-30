//! Key binding descriptions for the footer and the help overlay.

use crate::tui::app::{FocusZone, Section};

#[derive(Copy, Clone, Debug)]
pub struct KeyBinding {
    pub keys: &'static str,
    pub action: &'static str,
}

const GLOBAL: &[KeyBinding] = &[
    #[cfg(feature = "tui-mouse")]
    KeyBinding {
        keys: "Mouse",
        action: "click/select, scroll",
    },
    KeyBinding {
        keys: "Q",
        action: "quit now",
    },
    KeyBinding {
        keys: "q",
        action: "back/quit",
    },
    KeyBinding {
        keys: "Tab",
        action: "focus",
    },
    KeyBinding {
        keys: "[ ]",
        action: "section",
    },
    KeyBinding {
        keys: "Enter",
        action: "activate",
    },
    KeyBinding {
        keys: "?",
        action: "help",
    },
    KeyBinding {
        keys: "Ctrl+L",
        action: "log",
    },
    KeyBinding {
        keys: "Ctrl+T",
        action: "traffic",
    },
    KeyBinding {
        keys: "Ctrl+G",
        action: "focus log",
    },
    KeyBinding {
        keys: "S",
        action: "safe",
    },
    KeyBinding {
        keys: "C",
        action: "connection menu (connect/disconnect/reconnect)",
    },
    KeyBinding {
        keys: "r",
        action: "refresh the current tab",
    },
];

const FOOTER_GLOBAL: &[KeyBinding] = &[
    #[cfg(feature = "tui-mouse")]
    KeyBinding {
        keys: "Mouse",
        action: "select/scroll, double-click send",
    },
    KeyBinding {
        keys: "q",
        action: "back",
    },
    KeyBinding {
        keys: "Q",
        action: "quit",
    },
    KeyBinding {
        keys: "Tab",
        action: "focus",
    },
    KeyBinding {
        keys: "[ ]",
        action: "section",
    },
    KeyBinding {
        keys: "?",
        action: "help",
    },
    KeyBinding {
        keys: "Ctrl+L",
        action: "log",
    },
    KeyBinding {
        keys: "S",
        action: "safe",
    },
    KeyBinding {
        keys: "C",
        action: "conn",
    },
];

const SIDEBAR: &[KeyBinding] = &[
    KeyBinding {
        keys: "↑ ↓",
        action: "section",
    },
    KeyBinding {
        keys: "Enter",
        action: "open content",
    },
    KeyBinding {
        keys: "[ ]",
        action: "section",
    },
];

const CONTENT_CLIMATE: &[KeyBinding] = &[
    KeyBinding {
        keys: "g",
        action: "table/overlay/separate graphs",
    },
    KeyBinding {
        keys: "+ -",
        action: "longer/shorter graph window",
    },
    KeyBinding {
        keys: "t",
        action: "graph temperature/humidity",
    },
    KeyBinding {
        keys: "← → / m",
        action: "sampling mode",
    },
    KeyBinding {
        keys: "r",
        action: "refresh",
    },
    KeyBinding {
        keys: "↑ ↓",
        action: "scroll rooms/charts",
    },
];

const CONTENT_POWER: &[KeyBinding] = &[
    KeyBinding {
        keys: "g",
        action: "table/overlay/separate graphs",
    },
    KeyBinding {
        keys: "+ -",
        action: "longer/shorter graph window",
    },
    KeyBinding {
        keys: "↑ ↓",
        action: "scroll charts",
    },
    KeyBinding {
        keys: "← → / m",
        action: "sampling mode",
    },
    KeyBinding {
        keys: "r",
        action: "refresh",
    },
];

const CONTENT_OVERVIEW: &[KeyBinding] = &[
    KeyBinding {
        keys: "↑ ↓",
        action: "select section",
    },
    KeyBinding {
        keys: "Enter",
        action: "open",
    },
];

const CONTENT_LIGHTING: &[KeyBinding] = &[
    KeyBinding {
        keys: "↑ ↓",
        action: "group",
    },
    KeyBinding {
        keys: "← →",
        action: "animation",
    },
    KeyBinding {
        keys: "Enter",
        action: "send",
    },
    KeyBinding {
        keys: "/",
        action: "filter",
    },
];

const CONTENT_WHITE_LIGHT: &[KeyBinding] = &[
    KeyBinding {
        keys: "↑ ↓",
        action: "focus",
    },
    KeyBinding {
        keys: "← →",
        action: "adjust",
    },
    KeyBinding {
        keys: "Space",
        action: "toggle cell",
    },
    KeyBinding {
        keys: "a n",
        action: "all/none",
    },
    KeyBinding {
        keys: "w c",
        action: "warm/cold",
    },
    KeyBinding {
        keys: "r",
        action: "request cell state",
    },
    KeyBinding {
        keys: "Enter",
        action: "apply/send",
    },
    KeyBinding {
        keys: "/",
        action: "filter",
    },
];

const CONTENT_OUTLETS: &[KeyBinding] = &[
    KeyBinding {
        keys: "↑ ↓",
        action: "outlet",
    },
    KeyBinding {
        keys: "← →",
        action: "on/off",
    },
    KeyBinding {
        keys: "Enter Space",
        action: "send",
    },
];

const CONTENT_ALERTS: &[KeyBinding] = &[
    KeyBinding {
        keys: "↑ ↓",
        action: "action",
    },
    KeyBinding {
        keys: "Enter",
        action: "send",
    },
];

const CONTENT_SYSTEM: &[KeyBinding] = &[
    KeyBinding {
        keys: "↑ ↓ ← →",
        action: "choose",
    },
    KeyBinding {
        keys: "Enter",
        action: "send",
    },
];

const CONTENT_SMOOTHIE: &[KeyBinding] = &[
    KeyBinding {
        keys: "↑ ↓",
        action: "item",
    },
    KeyBinding {
        keys: "← →",
        action: "choose",
    },
    KeyBinding {
        keys: "Enter",
        action: "send",
    },
    KeyBinding {
        keys: "z",
        action: "laser zero",
    },
    KeyBinding {
        keys: "digits",
        action: "laser power",
    },
];

const CONTENT_AUDIO: &[KeyBinding] = &[
    KeyBinding {
        keys: "↑ ↓",
        action: "select room control",
    },
    KeyBinding {
        keys: "← → +/-",
        action: "adjust focused volume",
    },
    KeyBinding {
        keys: "Enter/Space",
        action: "activate focused control / toggle max",
    },
    KeyBinding {
        keys: "Home End",
        action: "volume min/max",
    },
    KeyBinding {
        keys: "digits",
        action: "set exact volume %",
    },
    KeyBinding {
        keys: "a d",
        action: "attach/detach focused room",
    },
    KeyBinding {
        keys: "A D",
        action: "attach/detach all rooms",
    },
];

const CONTENT_THEME: &[KeyBinding] = &[
    KeyBinding {
        keys: "↑ ↓",
        action: "role",
    },
    KeyBinding {
        keys: "Enter",
        action: "color picker",
    },
    KeyBinding {
        keys: "x",
        action: "reset role",
    },
    KeyBinding {
        keys: "X",
        action: "reset theme",
    },
    KeyBinding {
        keys: "s",
        action: "save theme",
    },
];

const CONTENT_HEIZUNG: &[KeyBinding] = &[
    KeyBinding {
        keys: "↑ ↓",
        action: "item",
    },
    KeyBinding {
        keys: "← →",
        action: "adjust",
    },
    KeyBinding {
        keys: "Space",
        action: "toggle room",
    },
    KeyBinding {
        keys: "a n",
        action: "all/none",
    },
    KeyBinding {
        keys: "Enter",
        action: "edit/apply",
    },
    KeyBinding {
        keys: "r",
        action: "refresh",
    },
    KeyBinding {
        keys: "digits",
        action: "exact value",
    },
];

const CONTENT_MUSIC: &[KeyBinding] = &[
    KeyBinding {
        keys: "↑ ↓",
        action: "control/station",
    },
    KeyBinding {
        keys: "Enter",
        action: "activate",
    },
    KeyBinding {
        keys: "Space",
        action: "play/pause",
    },
    KeyBinding {
        keys: "n p",
        action: "next/previous",
    },
    KeyBinding {
        keys: "PgUp PgDn",
        action: "jump",
    },
    KeyBinding {
        keys: "r",
        action: "refresh",
    },
];

const TRAFFIC: &[KeyBinding] = &[
    KeyBinding {
        keys: "↑ ↓",
        action: "scroll",
    },
    KeyBinding {
        keys: "PgUp PgDn",
        action: "page",
    },
    KeyBinding {
        keys: "Enter",
        action: "detail",
    },
    KeyBinding {
        keys: "Esc q",
        action: "back",
    },
];

const APP_LOG: &[KeyBinding] = &[
    KeyBinding {
        keys: "Esc q",
        action: "close log",
    },
    KeyBinding {
        keys: "Ctrl+L",
        action: "toggle log",
    },
    KeyBinding {
        keys: "Ctrl+↑↓",
        action: "resize",
    },
    KeyBinding {
        keys: "t",
        action: "test line",
    },
];

pub fn global_bindings() -> &'static [KeyBinding] {
    FOOTER_GLOBAL
}

pub fn zone_bindings(zone: FocusZone) -> &'static [KeyBinding] {
    match zone {
        FocusZone::Sidebar => SIDEBAR,
        FocusZone::Content => CONTENT_OVERVIEW,
        FocusZone::Traffic => TRAFFIC,
        FocusZone::AppLog => APP_LOG,
    }
}

pub fn section_bindings(section: Section) -> &'static [KeyBinding] {
    match section {
        Section::Overview => CONTENT_OVERVIEW,
        Section::Lighting => CONTENT_LIGHTING,
        Section::WhiteLight => CONTENT_WHITE_LIGHT,
        Section::Outlets => CONTENT_OUTLETS,
        Section::Alerts => CONTENT_ALERTS,
        Section::System => CONTENT_SYSTEM,
        Section::Smoothie => CONTENT_SMOOTHIE,
        Section::Audio => CONTENT_AUDIO,
        Section::Theme => CONTENT_THEME,
        Section::Heizung => CONTENT_HEIZUNG,
        Section::Climate => CONTENT_CLIMATE,
        Section::Power => CONTENT_POWER,
        Section::Music => CONTENT_MUSIC,
        #[cfg(feature = "strichliste")]
        Section::Strichliste => &[
            KeyBinding {
                keys: "n/b",
                action: "older / newer transactions",
            },
            KeyBinding {
                keys: "t",
                action: "transactions / actions",
            },
            KeyBinding {
                keys: "r",
                action: "refresh account now (auto every 10s)",
            },
            KeyBinding {
                keys: "p",
                action: "rounded / full balance precision",
            },
            KeyBinding {
                keys: "↑ ↓",
                action: "action / recipient",
            },
            KeyBinding {
                keys: "Enter",
                action: "select / next field / submit",
            },
            KeyBinding {
                keys: "/",
                action: "clear live recipient search",
            },
            KeyBinding {
                keys: "Esc",
                action: "cancel form",
            },
            KeyBinding {
                keys: "Ctrl+C",
                action: "quit",
            },
        ],
        Section::Soundboard => &[
            KeyBinding {
                keys: "/",
                action: "edit search",
            },
            KeyBinding {
                keys: "Enter",
                action: "search / play selected sample",
            },
            KeyBinding {
                keys: "r",
                action: "repeat the last search",
            },
            KeyBinding {
                keys: "↑ ↓ PgUp PgDn",
                action: "select search field / result",
            },
            KeyBinding {
                keys: "Esc",
                action: "leave search input",
            },
            KeyBinding {
                keys: "Ctrl+C",
                action: "quit",
            },
        ],
        Section::Pizzamat => &[
            KeyBinding {
                keys: "↑ ↓",
                action: "action",
            },
            KeyBinding {
                keys: "Enter",
                action: "run / edit",
            },
            KeyBinding {
                keys: "r",
                action: "show orders",
            },
            KeyBinding {
                keys: "PgUp PgDn",
                action: "scroll reply",
            },
            KeyBinding {
                keys: "Home",
                action: "reply top",
            },
        ],
    }
}

pub fn help_text() -> String {
    let mut text = String::new();
    push_bindings(&mut text, "Global", GLOBAL);
    push_bindings(&mut text, "Sidebar", SIDEBAR);
    push_bindings(&mut text, "Traffic pane", TRAFFIC);
    push_bindings(&mut text, "Application log", APP_LOG);
    for section in Section::ALL {
        push_bindings(&mut text, section.title(), section_bindings(section));
    }
    text.push_str("Connection menu (C)\n");
    for (keys, action) in [
        ("↑ ↓", "choose connect/disconnect/reconnect"),
        ("Enter", "run the selected action"),
        ("c d r", "connect/disconnect/reconnect directly"),
        ("Esc q", "close"),
    ] {
        text.push_str(&format!("  {keys:<18} {action}\n"));
    }
    text.push_str("\nColor picker\n");
    for (keys, action) in [
        ("m", "switch RGB/HSV/HSL"),
        ("Tab", "next component"),
        ("← → / h l", "adjust component"),
        ("Shift+← → / H L", "big step"),
        ("Home End", "component min/max"),
        ("digits - .", "type an exact value"),
        ("p", "named-color palette"),
        ("/", "filter palette"),
        ("Space", "preview original"),
        ("r", "reset role"),
        ("Enter", "apply"),
        ("Esc", "cancel"),
    ] {
        text.push_str(&format!("  {keys:<18} {action}\n"));
    }
    text.push_str("\nSafe mode\n");
    text.push_str("  Safe mode is on by default and confirms device MQTT publishes,\n");
    text.push_str("  smoothiesaur HTTP commands and heating changes. It also confirms the\n");
    text.push_str("  destructive Pizzamat actions (reset everyone's orders, remove a\n");
    text.push_str("  delivery service) and switching the radio station, which replaces\n");
    text.push_str("  the music queue. Ordinary Pizzamat orders and play/pause/next/previous\n");
    text.push_str("  run immediately. Status reads need no confirmation.\n");
    text.push_str("  Press S to toggle safe mode; turning\n");
    text.push_str("  it off requires a second confirmation.\n");
    text.push_str("\nQuit semantics\n");
    text.push_str("  Q always quits immediately. q closes the current popup, log pane\n");
    text.push_str("  or traffic focus; otherwise it returns to Overview.\n");
    text.push_str("  In Overview, q opens the quit confirmation popup.\n");
    text.push_str("\nText fields\n");
    text.push_str("  While a text field is active (filters, exact values, Pizzamat and\n");
    text.push_str("  Strichliste forms, Soundboard search, color picker) every character\n");
    text.push_str("  including q and Q is typed into it. Esc leaves the field, Ctrl+C quits.\n");
    text.push_str("  The Soundboard search is edited after / or Enter; Enter searches.\n");
    text.push_str("  Soundboard playback requires safe-mode confirmation; searches do not.\n");
    #[cfg(feature = "strichliste")]
    text.push_str("  Payments and transfers use safe-mode confirmation; reads do not.\n");
    text
}

fn push_bindings(text: &mut String, title: &str, bindings: &[KeyBinding]) {
    text.push_str(title);
    text.push('\n');
    for binding in bindings {
        text.push_str(&format!("  {:<18} {}\n", binding.keys, binding.action));
    }
    text.push('\n');
}
