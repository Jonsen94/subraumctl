use subraumctl_audio::{AudioRoom, PlaceState, SinkState, StreamState};

use super::*;
use crate::TuiOptions;
use crate::cli::TuiView;
use crate::testing::{self, press, screen};

const HACK: Place = Place::Room(AudioRoom::Hack);
const TOGGLES: usize = AudioRoom::ALL.len() * 4 + 1;

fn known(volume: u16, muted: bool, attached: bool) -> Reading {
    Reading::Known(PlaceState {
        music: StreamState {
            sink: Some(SinkState { volume, muted }),
            receiver: attached,
        },
        soundboard: StreamState {
            sink: Some(SinkState {
                volume: 73,
                muted: false,
            }),
            receiver: true,
        },
    })
}

fn read(app: &mut App, place: Place, reading: Reading) {
    app.handle_audio_event(Event::Reading { place, reading });
}

fn tunnel(target: Target) -> Tunnel {
    Tunnel {
        module: 40,
        sink_name: target.local_sink(),
        server: Some("tcp:gretel".into()),
    }
}

/// An app on the Audio tab with the worker's end of the channel.
fn app(connect: bool) -> (App, UnboundedReceiver<Request>) {
    let mut app = testing::app(TuiOptions {
        connect,
        ..testing::options(TuiView::Audio)
    });
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    app.audio_pulse.tx = Some(tx);
    (app, rx)
}

#[test]
fn hosts_are_followed_only_while_the_tab_is_open() {
    let (mut app, mut rx) = app(true);
    app.maybe_watch_audio();
    assert_eq!(rx.try_recv(), Ok(Request::Watch(true)));
    app.maybe_watch_audio();
    assert!(rx.try_recv().is_err(), "already following");

    press(&mut app, KeyCode::Esc);
    assert_eq!(app.section, Section::Overview);
    assert_eq!(rx.try_recv(), Ok(Request::Watch(false)));

    // --no-connect: nothing is read until the user asks.
    let (mut app, mut rx) = app_without_connect();
    app.maybe_watch_audio();
    app.check_audio_leftovers();
    assert!(rx.try_recv().is_err());
    press(&mut app, KeyCode::Char('r'));
    assert_eq!(rx.try_recv(), Ok(Request::Refresh));
}

fn app_without_connect() -> (App, UnboundedReceiver<Request>) {
    app(false)
}

#[test]
fn what_the_room_reports_replaces_unknown_and_sent_values() {
    let (mut app, _rx) = app(true);
    assert_eq!(app.audio.volumes[0], None);
    read(&mut app, HACK, known(65, true, false));
    assert_eq!(app.audio.volumes[0], Some(65));
    assert_eq!(app.audio.muted[0], Some(true));
    assert_eq!(app.audio.detached[0], Some(true));

    // A value assumed after sending lasts until the next read.
    app.audio.volumes[0] = Some(30);
    app.audio.muted[0] = Some(false);
    read(&mut app, HACK, known(31, false, true));
    assert_eq!(app.audio.volumes[0], Some(31));
    assert_eq!(app.audio.detached[0], Some(false));

    // An unreachable host keeps the last value set in this session.
    let make = Place::Room(AudioRoom::Make);
    app.audio.volumes[make.index()] = Some(40);
    read(&mut app, make, Reading::Unreachable("refused".into()));
    assert_eq!(app.audio.volumes[make.index()], Some(40));
}

#[test]
fn the_tab_shows_four_rooms_and_the_read_back_at_80x24() {
    let (mut app, _rx) = app(true);
    read(&mut app, HACK, known(65, false, true));
    read(
        &mut app,
        Place::Room(AudioRoom::Make),
        Reading::Unreachable("Connection refused".into()),
    );
    read(
        &mut app,
        Place::Room(AudioRoom::Cook),
        known(40, true, false),
    );
    read(&mut app, Place::Room(AudioRoom::Elab), Reading::NoHost);
    read(&mut app, Place::Master, known(100, false, false));
    app.handle_audio_event(Event::Tunnels(vec![tunnel(Target::music(HACK))]));
    // The tunnel was not created by this run, so its removal is offered.
    assert!(app.popup.take().is_some());

    let screen = screen(&mut app, 80, 24);
    for expected in [
        "Raise maximum volume",
        "[x] hack",
        "[ ] make",
        "[-] elab",
        "[ ] all ",
        "Master: music 100% · soundboard (sfx) 73%",
        "65%",
        "40%",
        "[ MUTED ]",
        "sfx 73%",
        "unreachable",
        "no host",
        "[a] Attach",
        "[d] Detach",
    ] {
        assert!(screen.contains(expected), "{expected:?} is not on screen");
    }
    // Every card still has its slider and all three controls.
    assert_eq!(screen.matches("Volume").count(), 4);
    assert_eq!(screen.matches("[d] Detach").count(), 4);
    // Unknown values stay marked as such: make and elab were never read.
    assert_eq!(screen.matches("[ MUTE ? ]").count(), 2);

    app.handle_audio_event(Event::Unavailable("pactl was not found".into()));
    assert!(screen_text(&mut app).contains("No read-back: pactl cannot be run"));
}

fn screen_text(app: &mut App) -> String {
    screen(app, 80, 24)
}

#[test]
fn connecting_is_confirmed_in_safe_mode_and_disconnecting_is_not() {
    let (mut app, mut rx) = app(true);
    app.handle_audio_event(Event::Tunnels(Vec::new()));
    app.audio.focus = TOGGLES + HACK.index();
    press(&mut app, KeyCode::Enter);
    let Some(Popup::ConfirmCommand { pending, .. }) = &app.popup else {
        panic!("connecting was not confirmed");
    };
    let preview = pending.preview_lines(4).join("\n");
    assert!(preview.contains("server=tcp:gretel sink=audio.hack sink_name=subraumctl.audio.hack"));
    assert!(preview.contains("audible in the room"));
    assert!(rx.try_recv().is_err());
    press(&mut app, KeyCode::Char('y'));
    assert_eq!(rx.try_recv(), Ok(Request::Connect(Target::music(HACK))));

    app.handle_audio_event(Event::Tunnels(vec![tunnel(Target::music(HACK))]));
    assert!(
        app.popup.is_none(),
        "leftovers are offered once, at the start"
    );
    press(&mut app, KeyCode::Enter);
    assert_eq!(
        rx.try_recv(),
        Ok(Request::Disconnect(Some(Target::music(HACK))))
    );

    // elab has no host to connect to.
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Right);
    assert_eq!(app.audio.focus, TOGGLES + 3);
    press(&mut app, KeyCode::Enter);
    assert!(app.popup.is_none() && rx.try_recv().is_err());
}

#[test]
fn tunnels_left_by_an_earlier_run_are_offered_for_removal() {
    let (mut app, mut rx) = app(true);
    app.check_audio_leftovers();
    assert_eq!(rx.try_recv(), Ok(Request::Tunnels));
    app.handle_audio_event(Event::Tunnels(vec![tunnel(Target::music(Place::Master))]));
    let Some(Popup::ConfirmCommand { pending, .. }) = &app.popup else {
        panic!("the leftover tunnel was not offered for removal");
    };
    assert!(pending.preview_lines(4)[1].contains("subraumctl.audio.subraum"));
    press(&mut app, KeyCode::Char('y'));
    assert_eq!(rx.try_recv(), Ok(Request::Disconnect(None)));
}

#[test]
fn a_termination_signal_ends_the_tui_the_normal_way() {
    let (mut app, _rx) = app(true);
    app.handle_audio_event(Event::Shutdown);
    assert!(app.should_quit);
}
