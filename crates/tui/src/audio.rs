//! The pactl side of the Audio tab: what the room sound servers report, and
//! tunnels from this computer to them. Commands still go over MQTT.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent};
use subraumctl_audio::{self as pulse, Connected, Options, Place, Reading, Stream, Target, Tunnel};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;

use super::app::{App, Popup, Section, StatusKind};
use super::safe_mode::{ConfirmChoice, PendingCommand};
use super::traffic::{TrafficDirection, TrafficEntry, now_hms};

/// How long a host has to stay quiet before it is read again: one volume
/// change arrives as several events.
const DEBOUNCE: Duration = Duration::from_millis(200);

/// Local sinks of the tunnels this run has created, shared with the guard
/// that removes them when the TUI ends.
pub type SessionTunnels = Arc<Mutex<Vec<String>>>;

#[derive(Debug, PartialEq)]
pub enum Request {
    /// The Audio tab was entered (`true`) or left.
    Watch(bool),
    /// Read every host and the tunnels again.
    Refresh,
    /// List the tunnels of this computer.
    Tunnels,
    Connect(Target),
    /// One tunnel, or all of them with `None`.
    Disconnect(Option<Target>),
}

pub enum Event {
    Reading {
        place: Place,
        reading: Reading,
    },
    Tunnels(Vec<Tunnel>),
    Connected {
        target: Target,
        result: Result<Connected, String>,
    },
    Disconnected(Result<Vec<Tunnel>, String>),
    /// pactl itself cannot be run.
    Unavailable(String),
    /// The process was asked to end by a signal.
    Shutdown,
}

pub struct State {
    pub tx: Option<UnboundedSender<Request>>,
    /// Indexed by [`Place::index`]; `None` until read.
    pub readings: [Option<Reading>; 5],
    /// `None` until listed.
    pub tunnels: Option<Vec<Tunnel>>,
    /// Why nothing can be read.
    pub unavailable: Option<String>,
    watching: bool,
    /// Tunnels found before this run created any were offered for removal.
    leftovers_offered: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            tx: None,
            readings: [const { None }; 5],
            tunnels: None,
            unavailable: None,
            watching: false,
            leftovers_offered: false,
        }
    }
}

impl State {
    /// Whether a tunnel to the music sink of `place` is loaded; `None` while
    /// the tunnels are not known.
    pub fn connected(&self, place: Place) -> Option<bool> {
        let sink = Target::music(place).local_sink();
        self.tunnels
            .as_ref()
            .map(|tunnels| tunnels.iter().any(|tunnel| tunnel.sink_name == sink))
    }
}

/// Removes the tunnels of this run when the TUI ends: on a normal exit, when
/// a panic unwinds and after a termination signal.
pub struct TunnelGuard {
    options: Options,
    session: SessionTunnels,
}

impl TunnelGuard {
    pub fn new(options: Options) -> Self {
        Self {
            options,
            session: SessionTunnels::default(),
        }
    }

    pub fn session(&self) -> SessionTunnels {
        self.session.clone()
    }
}

impl Drop for TunnelGuard {
    fn drop(&mut self) {
        let names = match self.session.lock() {
            Ok(names) => names.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        if names.is_empty() {
            return;
        }
        // The runtime may be gone already, so this blocks (with pactl's
        // timeout). The terminal is back to normal by now.
        match pulse::disconnect_blocking(&self.options, &names) {
            Ok(removed) => {
                for tunnel in removed {
                    eprintln!("subraumctl: removed audio tunnel {}", tunnel.sink_name);
                }
            }
            Err(error) => eprintln!(
                "subraumctl: audio tunnels are still loaded ({error}); \
                 remove them with: subraumctl audio disconnect --all"
            ),
        }
    }
}

pub fn spawn_worker(
    options: Options,
    session: SessionTunnels,
    mut rx: UnboundedReceiver<Request>,
    tx: UnboundedSender<Event>,
) {
    spawn_signal_listener(tx.clone());
    tokio::spawn(async move {
        let mut watchers: Vec<JoinHandle<()>> = Vec::new();
        let mut watching = false;
        while let Some(request) = rx.recv().await {
            let list_tunnels = match request {
                Request::Watch(on) => {
                    watching = on;
                    restart(&mut watchers, on.then_some(true), &options, &tx);
                    on
                }
                Request::Refresh => {
                    restart(&mut watchers, Some(watching), &options, &tx);
                    true
                }
                Request::Tunnels => true,
                Request::Connect(target) => {
                    let result = pulse::connect(&options, target).await;
                    if let (Ok(Connected::Created(tunnel)), Ok(mut names)) =
                        (&result, session.lock())
                    {
                        names.push(tunnel.sink_name.clone());
                    }
                    let result = result.map_err(|error| error.to_string());
                    let _ = tx.send(Event::Connected { target, result });
                    true
                }
                Request::Disconnect(target) => {
                    let result = pulse::disconnect(&options, target).await;
                    if let (Ok(removed), Ok(mut names)) = (&result, session.lock()) {
                        names.retain(|name| removed.iter().all(|tunnel| tunnel.sink_name != *name));
                    }
                    let _ = tx.send(Event::Disconnected(
                        result.map_err(|error| error.to_string()),
                    ));
                    true
                }
            };
            if list_tunnels {
                let event = match pulse::tunnels(&options).await {
                    Ok(tunnels) => Event::Tunnels(tunnels),
                    Err(error) if error.is_fatal() => Event::Unavailable(error.to_string()),
                    // No sound server on this computer: nothing is connected.
                    Err(_) => Event::Tunnels(Vec::new()),
                };
                if tx.send(event).is_err() {
                    break;
                }
            }
        }
    });
}

/// Stop the running watchers and, with `Some`, read every place again;
/// `Some(true)` also follows its changes.
fn restart(
    watchers: &mut Vec<JoinHandle<()>>,
    subscribe: Option<bool>,
    options: &Options,
    tx: &UnboundedSender<Event>,
) {
    // Aborting drops the subscription, which stops its pactl.
    for watcher in watchers.drain(..) {
        watcher.abort();
    }
    let Some(subscribe) = subscribe else {
        return;
    };
    for place in Place::ALL {
        watchers.push(tokio::spawn(watch(
            options.clone(),
            place,
            subscribe,
            tx.clone(),
        )));
    }
}

/// Read one place, then read it again whenever its sound server reports a
/// change. There is no timer: a host that is unreachable is not asked again
/// until the next refresh.
async fn watch(options: Options, place: Place, subscribe: bool, tx: UnboundedSender<Event>) {
    // Subscribed before the first read, so no change in between is missed.
    let mut subscription = subscribe
        .then(|| pulse::subscribe(&options, place).ok())
        .flatten();
    loop {
        let reading = match pulse::read(&options, place).await {
            Ok(reading) => reading,
            Err(error) => {
                let _ = tx.send(Event::Unavailable(error.to_string()));
                return;
            }
        };
        let known = matches!(reading, Reading::Known(_));
        if tx.send(Event::Reading { place, reading }).is_err() || !known {
            return;
        }
        let Some(subscription) = subscription.as_mut() else {
            return;
        };
        if !subscription.changed(DEBOUNCE).await {
            // The server closed the connection: show what is left, once.
            if let Ok(reading) = pulse::read(&options, place).await {
                let _ = tx.send(Event::Reading { place, reading });
            }
            return;
        }
    }
}

/// Raw mode turns Ctrl+C into a key, so these signals only come from
/// outside. They end the TUI the normal way, which removes the tunnels.
fn spawn_signal_listener(tx: UnboundedSender<Event>) {
    #[cfg(unix)]
    tokio::spawn(async move {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut interrupt), Ok(mut terminate), Ok(mut hangup)) = (
            signal(SignalKind::interrupt()),
            signal(SignalKind::terminate()),
            signal(SignalKind::hangup()),
        ) else {
            return;
        };
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
            _ = hangup.recv() => {}
        }
        let _ = tx.send(Event::Shutdown);
    });
    #[cfg(not(unix))]
    drop(tx);
}

/// The focus positions after the maximum-volume toggle: one tunnel toggle
/// per place.
pub const TUNNEL_TOGGLES: usize = Place::ALL.len();

impl App {
    fn audio_request(&mut self, request: Request) -> bool {
        let sent = self
            .audio_pulse
            .tx
            .as_ref()
            .is_some_and(|tx| tx.send(request).is_ok());
        if !sent {
            self.set_status("Audio worker is not running", StatusKind::Error);
        }
        sent
    }

    /// Follow the room sound servers while the Audio tab is open, and only
    /// then.
    pub(super) fn maybe_watch_audio(&mut self) {
        let wanted =
            self.section == Section::Audio && self.options.connect && !self.options.dry_run;
        if wanted == self.audio_pulse.watching || self.audio_pulse.tx.is_none() {
            return;
        }
        if self.audio_request(Request::Watch(wanted)) {
            self.audio_pulse.watching = wanted;
        }
    }

    /// Look for tunnels an earlier run left behind. Not with `--no-connect`:
    /// asking the local sound server may start it.
    pub(super) fn check_audio_leftovers(&mut self) {
        if self.options.connect && !self.options.dry_run && self.audio_pulse.tx.is_some() {
            self.audio_request(Request::Tunnels);
        } else {
            self.audio_pulse.leftovers_offered = true;
        }
    }

    /// `r`: read every host and the tunnels now.
    pub(super) fn refresh_audio(&mut self) {
        if self.options.dry_run {
            self.set_status("Dry-run: audio state not read", StatusKind::Info);
        } else if self.audio_request(Request::Refresh) {
            self.audio_pulse.unavailable = None;
            self.set_status("Reading audio state…", StatusKind::Info);
        }
    }

    pub(super) fn handle_audio_tunnel_key(&mut self, key: KeyEvent, toggle: usize) {
        match key.code {
            KeyCode::Left if toggle > 0 => self.audio.focus -= 1,
            KeyCode::Right if toggle + 1 < TUNNEL_TOGGLES => self.audio.focus += 1,
            KeyCode::Char(' ') | KeyCode::Enter => self.toggle_audio_tunnel(Place::ALL[toggle]),
            _ => {}
        }
    }

    fn toggle_audio_tunnel(&mut self, place: Place) {
        let target = Target::music(place);
        if self.audio_pulse.connected(place) == Some(true) {
            self.send_audio_tunnel(Request::Disconnect(Some(target)), "unload-module".into());
            return;
        }
        let command = match pulse::load_invocation(&self.options.audio, target) {
            Ok(invocation) => invocation.arguments(),
            Err(error) => {
                self.set_status(error.to_string(), StatusKind::Error);
                return;
            }
        };
        if self.safe_mode {
            self.popup = Some(Popup::ConfirmCommand {
                pending: PendingCommand::AudioConnect { target, command },
                selected: ConfirmChoice::Cancel,
            });
        } else {
            self.send_audio_connect(target, command);
        }
    }

    pub(super) fn send_audio_connect(&mut self, target: Target, command: String) {
        self.send_audio_tunnel(Request::Connect(target), command);
    }

    /// Remove every tunnel, after the user agreed to drop the leftovers.
    pub(super) fn send_audio_cleanup(&mut self) {
        self.send_audio_tunnel(Request::Disconnect(None), "unload-module".into());
    }

    fn send_audio_tunnel(&mut self, request: Request, command: String) {
        if self.options.dry_run {
            self.traffic
                .push(self.audio_traffic(TrafficDirection::Dry, command.clone()));
            self.set_status(format!("Dry-run: pactl {command}"), StatusKind::Info);
        } else if self.audio_request(request) {
            self.traffic
                .push(self.audio_traffic(TrafficDirection::Tx, command));
        }
    }

    fn audio_traffic(&self, direction: TrafficDirection, payload: String) -> TrafficEntry {
        TrafficEntry {
            at: now_hms(),
            direction,
            transport: "pactl",
            target: "this computer".into(),
            payload,
            note: None,
            sections: Section::Overview.bit() | Section::Audio.bit(),
        }
    }

    pub(super) fn handle_audio_event(&mut self, event: Event) {
        match event {
            Event::Reading { place, reading } => {
                if let (Place::Room(room), Reading::Known(state)) = (place, &reading) {
                    // What the server says replaces what was last sent.
                    let index = room.index();
                    if let Some(sink) = state.music.sink {
                        self.audio.volumes[index] = Some(sink.volume.min(200) as u8);
                        self.audio.muted[index] = Some(sink.muted);
                    }
                    self.audio.detached[index] = Some(!state.attached());
                }
                self.audio_pulse.readings[place.index()] = Some(reading);
            }
            Event::Tunnels(tunnels) => {
                let offer = !std::mem::replace(&mut self.audio_pulse.leftovers_offered, true)
                    && !tunnels.is_empty()
                    && self.popup.is_none();
                if offer {
                    self.popup = Some(Popup::ConfirmCommand {
                        pending: PendingCommand::AudioTunnelCleanup {
                            sinks: tunnels
                                .iter()
                                .map(|tunnel| tunnel.sink_name.clone())
                                .collect(),
                        },
                        selected: ConfirmChoice::Cancel,
                    });
                }
                self.audio_pulse.tunnels = Some(tunnels);
            }
            Event::Connected { target, result } => match result {
                Ok(connected) => {
                    let verb = match connected {
                        Connected::Created(_) => "Connected",
                        Connected::Existing(_) => "Already connected",
                    };
                    self.set_status(
                        format!(
                            "{verb}: choose output {} per application — audible in the room",
                            target.local_sink()
                        ),
                        StatusKind::Success,
                    );
                }
                Err(error) => self.audio_tunnel_failed("connect", &error),
            },
            Event::Disconnected(Ok(removed)) => {
                self.set_status(
                    format!("Removed {} audio tunnel(s)", removed.len()),
                    StatusKind::Success,
                );
            }
            Event::Disconnected(Err(error)) => self.audio_tunnel_failed("disconnect", &error),
            Event::Unavailable(error) => {
                // One message, however many hosts were being read.
                if self.audio_pulse.unavailable.is_none() {
                    self.set_status(format!("Audio state: {error}"), StatusKind::Error);
                }
                self.audio_pulse.unavailable = Some(error);
            }
            Event::Shutdown => self.should_quit = true,
        }
    }

    fn audio_tunnel_failed(&mut self, action: &str, error: &str) {
        self.traffic
            .push(self.audio_traffic(TrafficDirection::Error, error.to_string()));
        self.set_status(format!("Audio {action} failed: {error}"), StatusKind::Error);
    }
}

/// The read-only line of a room card: its soundboard sink, or why nothing is
/// known.
pub fn room_note(reading: Option<&Reading>) -> String {
    match reading {
        None => "not read yet".into(),
        Some(Reading::NoHost) => "no host".into(),
        Some(Reading::Unreachable(_)) => "host unreachable".into(),
        Some(Reading::Known(state)) => match state.soundboard.sink {
            Some(sink) if sink.muted => format!("sfx {}% muted", sink.volume),
            Some(sink) => format!("sfx {}%", sink.volume),
            None => "sfx: no sink".into(),
        },
    }
}

/// The master line above the room cards.
pub fn master_note(state: &State) -> String {
    if state.unavailable.is_some() {
        // The reason is in the status bar and the log; it does not fit here.
        return "No read-back: pactl cannot be run (see --pactl)".into();
    }
    let sink = |stream: Stream, state: &subraumctl_audio::PlaceState| {
        let sink = match stream {
            Stream::Music => state.music.sink,
            Stream::Soundboard => state.soundboard.sink,
        };
        match sink {
            Some(sink) if sink.muted => format!("{}% muted", sink.volume),
            Some(sink) => format!("{}%", sink.volume),
            None => "no sink".into(),
        }
    };
    match &state.readings[Place::Master.index()] {
        None => "Master: not read yet (r reads)".into(),
        Some(Reading::NoHost) => "Master: no host".into(),
        Some(Reading::Unreachable(_)) => "Master: host unreachable".into(),
        Some(Reading::Known(master)) => format!(
            "Master: music {} · soundboard (sfx) {}",
            sink(Stream::Music, master),
            sink(Stream::Soundboard, master)
        ),
    }
}

#[cfg(test)]
mod tests;
