use super::*;
use crate::{
    cli::TuiView,
    tui::{
        TuiOptions,
        testing::{self, press, screen},
    },
};
use crossterm::event::KeyCode;
use tokio::sync::mpsc;

fn app(connect: bool) -> (App, UnboundedReceiver<Request>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut app = testing::app(TuiOptions {
        connect,
        music: crate::music::Options {
            address: "127.0.0.1:1".into(),
            ..crate::music::Options::default()
        },
        ..testing::options(TuiView::Music)
    });
    app.music_tx = Some(tx);
    (app, rx)
}

#[test]
fn controls_and_stations_send_explicit_requests() {
    let (mut app, mut rx) = app(false);
    app.section = Section::Music;

    press(&mut app, KeyCode::Enter);
    assert_eq!(rx.try_recv().unwrap(), Request::Play);

    app.music.busy = false;
    press(&mut app, KeyCode::End);
    assert_eq!(app.music.focus, STATIONS_START + STATIONS.len() - 1);
    // Replacing the queue is confirmed in safe mode; Cancel is the default.
    press(&mut app, KeyCode::Enter);
    assert!(app.safe_mode && app.popup.is_some());
    assert!(rx.try_recv().is_err());
    press(&mut app, KeyCode::Char('y'));
    let Request::Station(station) = rx.try_recv().unwrap() else {
        panic!("expected station request");
    };
    assert_eq!(station.id(), STATIONS.last().unwrap().id);

    app.music.busy = false;
    app.music.status = Some(PlaybackStatus {
        state: "play".into(),
        ..PlaybackStatus::default()
    });
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(rx.try_recv().unwrap(), Request::Pause);

    app.music.busy = false;
    app.music.status = Some(PlaybackStatus {
        state: "pause".into(),
        ..PlaybackStatus::default()
    });
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(rx.try_recv().unwrap(), Request::Play);

    app.music.busy = false;
    press(&mut app, KeyCode::Char('n'));
    assert_eq!(rx.try_recv().unwrap(), Request::Next);
    app.music.busy = false;
    press(&mut app, KeyCode::Char('p'));
    assert_eq!(rx.try_recv().unwrap(), Request::Previous);
}

#[test]
fn status_and_station_catalogue_are_rendered() {
    let (mut app, _rx) = app(false);
    app.section = Section::Music;
    app.music.status = Some(PlaybackStatus {
        state: "play".into(),
        artist: Some("Artist".into()),
        title: Some("Current song".into()),
        elapsed: Some(65.0),
        duration: Some(125.0),
        volume: Some(50),
        ..PlaybackStatus::default()
    });
    app.music.updated = Some(std::time::Instant::now());
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("Music"));
    assert!(text.contains("Playing"));
    assert!(text.contains("Artist - Current song"));
    assert!(text.contains("Groove Salad"));
    assert!(text.contains("1:05 / 2:05"));
}

#[test]
fn completed_status_updates_state_and_errors_are_visible() {
    let (mut app, _rx) = app(false);
    app.section = Section::Music;
    app.music.busy = true;
    app.handle_music_event(Event {
        request: Request::Status,
        result: Ok(Outcome::Status(PlaybackStatus {
            state: "pause".into(),
            name: Some("SomaFM".into()),
            ..PlaybackStatus::default()
        })),
    });
    assert!(!app.music.busy);
    assert_eq!(app.music.status.as_ref().unwrap().display_title(), "SomaFM");
    assert!(app.music.message.starts_with("Paused"));

    app.music.busy = true;
    app.handle_music_event(Event {
        request: Request::Play,
        result: Err("MPD connection failed".into()),
    });
    assert_eq!(app.music.error.as_deref(), Some("MPD connection failed"));
}

#[test]
fn a_command_during_a_request_is_queued_latest_wins_and_polls_are_skipped() {
    let (mut app, mut rx) = app(true);
    app.on_tick();
    assert_eq!(rx.try_recv().unwrap(), Request::Status);

    // The poll is in flight: user commands wait, the latest one wins.
    press(&mut app, KeyCode::Char('p'));
    press(&mut app, KeyCode::Char('n'));
    assert!(rx.try_recv().is_err());
    assert!(screen(&mut app, 80, 24).contains("queued"));
    // Another poll is simply skipped.
    app.music.last_poll = None;
    app.on_tick();
    assert!(rx.try_recv().is_err());

    app.handle_music_event(Event {
        request: Request::Status,
        result: Ok(Outcome::Status(PlaybackStatus::default())),
    });
    assert_eq!(rx.try_recv().unwrap(), Request::Next);
    assert!(rx.try_recv().is_err());
    assert!(app.music.queued.is_none());
}
