//! TUI-only history state and background reads. Table sampling stays independent.

mod history;
mod view;
pub use view::draw;

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use super::{
    app::{App, Section, StatusKind},
    traffic::{TrafficDirection, TrafficEntry, now_hms},
};
pub use crate::history::Domain;
use crate::{cli::GraphLayout, influx::Options};
use history::History;

impl From<Domain> for Section {
    fn from(domain: Domain) -> Self {
        match domain {
            Domain::Climate => Self::Climate,
            Domain::Power => Self::Power,
        }
    }
}

pub struct State {
    pub layout: GraphLayout,
    pub minutes: u64,
    pub humidity: bool,
    /// First chart shown in the separate layout.
    pub scroll: usize,
    /// How far the separate layout could scroll in the last frame that drew
    /// it: the last page stays full.
    pub max_scroll: std::cell::Cell<usize>,
    pub history: Option<History>,
    pub attempted: Option<Instant>,
    pub updated: Option<Instant>,
    pub busy: bool,
    /// The window of the read in flight.
    reading_minutes: u64,
    /// The read in flight was asked for by the user, not by the poll.
    announced: bool,
    /// The window was changed during a read; the new window is read next.
    pub queued: bool,
    pub error: Option<String>,
}

impl State {
    fn new(minutes: u64, layout: GraphLayout) -> Self {
        Self {
            layout,
            minutes,
            humidity: false,
            scroll: 0,
            max_scroll: std::cell::Cell::new(usize::MAX),
            history: None,
            attempted: None,
            updated: None,
            busy: false,
            reading_minutes: minutes,
            announced: false,
            queued: false,
            error: None,
        }
    }
}

#[cfg(test)]
impl State {
    /// Load a raw InfluxDB response as if a history read had just completed.
    pub(crate) fn load(&mut self, response: &serde_json::Value, domain: Domain, now: u64) {
        self.history = Some(history::decode(response, domain, self.minutes, now).unwrap());
        self.attempted = Some(Instant::now());
        self.updated = Some(Instant::now());
        self.error = None;
    }
}

pub struct Graphs {
    pub climate: State,
    pub power: State,
    pub tx: Option<UnboundedSender<Request>>,
}

impl Graphs {
    pub fn new(minutes: u64, layout: GraphLayout) -> Self {
        Self {
            climate: State::new(minutes, layout),
            power: State::new(minutes, layout),
            tx: None,
        }
    }

    fn state(&self, domain: Domain) -> &State {
        match domain {
            Domain::Climate => &self.climate,
            Domain::Power => &self.power,
        }
    }

    fn state_mut(&mut self, domain: Domain) -> &mut State {
        match domain {
            Domain::Climate => &mut self.climate,
            Domain::Power => &mut self.power,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    domain: Domain,
    minutes: u64,
}

pub struct Event {
    request: Request,
    result: Result<Option<History>, String>,
}

pub fn spawn_worker(
    options: Options,
    dry_run: bool,
    mut rx: UnboundedReceiver<Request>,
    tx: UnboundedSender<Event>,
) {
    tokio::spawn(async move {
        // One client for the lifetime of the worker: polls reuse its connection.
        let client = crate::influx::Client::new(options).map_err(|e| e.to_string());
        while let Some(request) = rx.recv().await {
            let result = if dry_run {
                Ok(None)
            } else {
                match &client {
                    Ok(client) => history::read(client, request.domain, request.minutes)
                        .await
                        .map(Some)
                        .map_err(|e| e.to_string()),
                    Err(error) => Err(error.clone()),
                }
            };
            if tx.send(Event { request, result }).is_err() {
                break;
            }
        }
    });
}

impl App {
    pub(super) fn refresh_graph(&mut self, domain: Domain, force: bool) {
        let state = self.graphs.state(domain);
        if state.layout == GraphLayout::Table || self.graphs.tx.is_none() {
            return;
        }
        if state.busy {
            // A poll is skipped. A user request for another window is read
            // next; one for the same window is answered by the read in flight.
            if force {
                let queued = state.reading_minutes != state.minutes;
                let state = self.graphs.state_mut(domain);
                state.queued = queued;
                state.announced = true;
                if queued {
                    self.announce_queued(Section::from(domain).title());
                } else {
                    self.set_status(
                        format!("{} is already reading", Section::from(domain).title()),
                        StatusKind::Info,
                    );
                }
            }
            return;
        }
        if !force
            && (!self.options.connect
                || state
                    .attempted
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(30)))
        {
            return;
        }
        let request = Request {
            domain,
            minutes: state.minutes,
        };
        let sent = self
            .graphs
            .tx
            .as_ref()
            .expect("worker attached")
            .send(request)
            .is_ok();
        let state = self.graphs.state_mut(domain);
        state.attempted = Some(Instant::now());
        state.busy = sent;
        state.reading_minutes = request.minutes;
        state.announced = force;
        state.error = if sent {
            None
        } else {
            Some("Graph worker stopped".into())
        };
        // Polls stay out of the traffic pane unless they fail.
        if sent && force {
            self.traffic.push(traffic(
                domain,
                if self.options.dry_run {
                    TrafficDirection::Dry
                } else {
                    TrafficDirection::Tx
                },
                format!("history: last {} minutes", request.minutes),
            ));
        }
    }

    pub(super) fn handle_graph_key(&mut self, domain: Domain, key: KeyEvent) -> bool {
        let state = self.graphs.state_mut(domain);
        if key.code == KeyCode::Char('g') {
            state.layout = match state.layout {
                GraphLayout::Table => GraphLayout::Overlay,
                GraphLayout::Overlay => GraphLayout::Separate,
                GraphLayout::Separate => GraphLayout::Table,
            };
            if state.layout == GraphLayout::Overlay {
                self.refresh_graph(domain, true);
            }
            return true;
        }
        if state.layout == GraphLayout::Table {
            return false;
        }
        match key.code {
            KeyCode::Enter => self.refresh_graph(domain, true),
            KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Char('-') => {
                let ranges = [1, 5, 15, 30, 60, 180, 360, 720, 1440, 10080, 43200];
                let minutes = if key.code == KeyCode::Char('-') {
                    ranges
                        .into_iter()
                        .rev()
                        .find(|m| *m < state.minutes)
                        .unwrap_or(1)
                } else {
                    ranges
                        .into_iter()
                        .find(|m| *m > state.minutes)
                        .unwrap_or(43200)
                };
                if state.minutes != minutes {
                    state.minutes = minutes;
                    self.refresh_graph(domain, true);
                }
            }
            KeyCode::Char('t') if domain == Domain::Climate => {
                state.humidity = !state.humidity;
                state.scroll = 0;
            }
            // Only the separate layout has more charts than fit; the last
            // frame knows where its last full page starts.
            KeyCode::Up | KeyCode::Down if state.layout == GraphLayout::Separate => {
                let end = state.max_scroll.get();
                let scroll = state.scroll.min(end);
                state.scroll = if key.code == KeyCode::Up {
                    scroll.saturating_sub(1)
                } else {
                    scroll.saturating_add(1).min(end)
                };
            }
            _ => {}
        }
        true
    }

    pub(super) fn handle_graph_event(&mut self, event: Event) {
        let domain = event.request.domain;
        let state = self.graphs.state_mut(domain);
        state.busy = false;
        state.queued = false;
        if event.request.minutes != state.minutes {
            state.attempted = None;
            if self.section == Section::from(domain) {
                self.refresh_graph(domain, true);
            }
            return;
        }
        state.attempted = Some(Instant::now());
        let announced = state.announced;
        let (direction, message) = match event.result {
            Ok(history) => {
                state.error = None;
                if let Some(history) = history {
                    let message = format!(
                        "history: {} series, {} minutes, {}ms buckets",
                        history.series.len(),
                        history.minutes,
                        history.bucket_ms
                    );
                    state.history = Some(history);
                    state.updated = Some(Instant::now());
                    (TrafficDirection::Rx, message)
                } else {
                    (TrafficDirection::Dry, "dry-run: history read".into())
                }
            }
            Err(error) => {
                state.error = Some(error.clone());
                (TrafficDirection::Error, error)
            }
        };
        if announced || direction == TrafficDirection::Error {
            self.traffic.push(traffic(domain, direction, message));
        }
    }
}

fn traffic(domain: Domain, direction: TrafficDirection, payload: String) -> TrafficEntry {
    TrafficEntry {
        at: now_hms(),
        direction,
        transport: "http",
        target: format!("InfluxDB {} history", domain.database()),
        payload,
        note: None,
        sections: Section::Overview.bit() | Section::from(domain).bit(),
    }
}

#[cfg(test)]
mod tests;
