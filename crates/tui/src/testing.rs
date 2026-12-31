//! Shared fixtures for TUI tests: one way to build an [`App`], press keys and
//! render a frame, without any network or terminal.

use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use tokio::sync::mpsc::{self, UnboundedReceiver};

use crate::cli::{GraphLayout, TuiView};
use crate::color::{Theme, ThemePreset};
use crate::mqtt::{MqttCommand, MqttOptions};
use crate::smoothiesaur::HttpCommand;

use super::TuiOptions;
use super::app::App;

/// Options that never reach a real service: unroutable endpoints, no
/// network check, no automatic connect, safe mode on and live (non-dry-run) behaviour.
pub(crate) fn options(view: TuiView) -> TuiOptions {
    TuiOptions {
        mqtt: MqttOptions::new("tcp://unused:1883"),
        view,
        connect: false,
        safe_mode: true,
        theme: Theme::preset(ThemePreset::Dark),
        theme_preset: ThemePreset::Dark,
        theme_file: None,
        theme_notice: None,
        smoothie_url: String::new(),
        user: "subraumctl".into(),
        pizzamat: subraumctl_pizzamat::Options::default(),
        heizung: subraumctl_heizung::Options {
            amqp_url: "invalid://unused".into(),
            user: "subraumctl".into(),
            timeout: Duration::from_secs(1),
        },
        music: subraumctl_music::Options::default(),
        #[cfg(feature = "audio-pulse")]
        audio: subraumctl_audio::Options {
            pactl: "/nonexistent/pactl".into(),
            ..subraumctl_audio::Options::default()
        },
        soundboard: subraumctl_soundboard::Options::default(),
        #[cfg(feature = "user")]
        presence: super::PresenceOptions {
            // Never the real service: a login there is announced in the room.
            connection: subraumctl_presence::Options {
                amqp_url: "invalid://unused".into(),
                timeout: Duration::from_secs(1),
            },
            ..super::PresenceOptions::default()
        },
        #[cfg(feature = "strichliste")]
        strichliste: subraumctl_strichliste::Options::default(),
        influx: crate::influx::Options::default(),
        #[cfg(feature = "netdetect")]
        network: subraumctl_netdetect::Options::disabled(),
        #[cfg(feature = "self-update")]
        update: crate::update::Options::for_tests(),
        graph_minutes: 60,
        graph_layout: GraphLayout::Table,
        verbose: 0,
        dry_run: false,
        #[cfg(feature = "config")]
        config: Default::default(),
    }
}

/// An [`App`] plus the receiving end of every worker channel `App::new` takes.
///
/// Destructure it and keep only the receivers a test inspects; the others are
/// dropped, so sends to them fail exactly like a stopped worker.
// Not every receiver is inspected by a test in every feature combination.
#[allow(dead_code)]
pub(crate) struct Harness {
    pub app: App,
    pub mqtt: UnboundedReceiver<MqttCommand>,
    pub http: UnboundedReceiver<HttpCommand>,
    pub pizzamat: UnboundedReceiver<subraumctl_pizzamat::Request>,
    pub heizung: UnboundedReceiver<subraumctl_heizung::Request>,
    pub climate: UnboundedReceiver<crate::influx::Mode>,
    pub power: UnboundedReceiver<crate::influx::Mode>,
}

pub(crate) fn harness(options: TuiOptions) -> Harness {
    let (mqtt_tx, mqtt) = mpsc::unbounded_channel();
    let (http_tx, http) = mpsc::unbounded_channel();
    let (pizzamat_tx, pizzamat) = mpsc::unbounded_channel();
    let (heizung_tx, heizung) = mpsc::unbounded_channel();
    let (climate_tx, climate) = mpsc::unbounded_channel();
    let (power_tx, power) = mpsc::unbounded_channel();
    let app = App::new(
        options,
        mqtt_tx,
        http_tx,
        pizzamat_tx,
        heizung_tx,
        climate_tx,
        power_tx,
    );
    Harness {
        app,
        mqtt,
        http,
        pizzamat,
        heizung,
        climate,
        power,
    }
}

/// An [`App`] whose worker channels are all closed.
pub(crate) fn app(options: TuiOptions) -> App {
    harness(options).app
}

pub(crate) fn press(app: &mut App, code: KeyCode) {
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
}

/// Render one full frame and return the buffer.
pub(crate) fn render(app: &mut App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| super::ui::draw(frame, app)).unwrap();
    terminal.backend().buffer().clone()
}

/// Render one full frame and return every cell's symbol, row after row.
pub(crate) fn screen(app: &mut App, width: u16, height: u16) -> String {
    buffer_text(&render(app, width, height))
}

/// Render one full frame and return the position of the first occurrence of
/// `text`, for tests that click on what they see.
#[cfg(feature = "tui-mouse")]
pub(crate) fn locate(app: &mut App, width: u16, height: u16, text: &str) -> (u16, u16) {
    let screen: Vec<char> = screen(app, width, height).chars().collect();
    let needle: Vec<char> = text.chars().collect();
    let index = screen
        .windows(needle.len())
        .position(|window| window == needle)
        .unwrap_or_else(|| panic!("{text:?} is not on screen"));
    (
        (index % usize::from(width)) as u16,
        (index / usize::from(width)) as u16,
    )
}

pub(crate) fn buffer_text(buffer: &Buffer) -> String {
    buffer.content().iter().map(|cell| cell.symbol()).collect()
}
