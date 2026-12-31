//! Whether this computer is in the subraum network, checked in the background.
//!
//! One check at start, one whenever the user refreshes the System tab or
//! connects from the connection menu; nothing polls. An automatic connect
//! waits for the first answer and is skipped outside the subraum, so the
//! screen shows one clear message instead of MQTT timeouts.

#[cfg(feature = "netdetect")]
pub use enabled::*;
#[cfg(not(feature = "netdetect"))]
pub use stand_in::*;

use super::app::App;

impl App {
    /// The latest answer of the network check; `Unknown` until the first one
    /// arrives, when detection is off and in builds without it.
    // Without network detection nothing in this package asks yet.
    #[cfg_attr(not(feature = "netdetect"), allow(dead_code))]
    pub fn network(&self) -> NetworkState {
        self.network.state
    }
}

#[cfg(not(feature = "netdetect"))]
mod stand_in {
    use super::App;

    /// The states of `subraumctl_netdetect::NetworkState`, so that
    /// [`App::network`] exists in every build. Only `Unknown` occurs here.
    #[allow(dead_code)]
    #[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
    pub enum NetworkState {
        Inside,
        Outside,
        #[default]
        Unknown,
    }

    #[derive(Default)]
    pub struct State {
        pub state: NetworkState,
    }

    /// Nothing sends on this channel in builds without network detection.
    pub type Event = std::convert::Infallible;

    impl App {
        pub(crate) fn defer_connect_for_network(&mut self) -> bool {
            false
        }

        pub(crate) fn check_network(&mut self, _announced: bool) -> bool {
            false
        }

        pub(crate) fn cancel_deferred_connect(&mut self) {}

        #[cfg(feature = "user")]
        pub(crate) fn network_answer_pending(&self) -> bool {
            false
        }

        #[cfg(feature = "user")]
        pub(crate) fn network_check_denies_inside(&self) -> bool {
            false
        }

        pub(crate) fn handle_network_event(&mut self, event: Event) {
            match event {}
        }
    }
}

#[cfg(feature = "netdetect")]
mod enabled {
    use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

    pub use subraumctl_netdetect::{NetworkState, Options, Report};

    use super::App;
    use crate::app::StatusKind;

    pub type Event = Report;

    #[derive(Default)]
    pub struct State {
        pub state: NetworkState,
        pub report: Option<Report>,
        pub tx: Option<UnboundedSender<()>>,
        pub busy: bool,
        /// The check in flight was asked for on the System tab, so its answer
        /// goes to the status bar.
        announced: bool,
        /// The automatic connect at start waits for the first answer.
        pub connect_deferred: bool,
    }

    pub fn spawn_worker(
        options: Options,
        mut rx: UnboundedReceiver<()>,
        tx: UnboundedSender<Event>,
    ) {
        tokio::spawn(async move {
            while rx.recv().await.is_some() {
                let report = subraumctl_netdetect::detect(&options).await;
                if tx.send(report).is_err() {
                    break;
                }
            }
        });
    }

    impl App {
        /// Hold back the automatic connect until the first check answers.
        /// `false` when there is nothing to wait for.
        pub(crate) fn defer_connect_for_network(&mut self) -> bool {
            self.network.connect_deferred = self.options.network.is_active();
            self.network.connect_deferred
        }

        /// The user took over the connection; the answer no longer decides.
        pub(crate) fn cancel_deferred_connect(&mut self) {
            self.network.connect_deferred = false;
        }

        /// A check is on and has not answered yet.
        #[cfg(feature = "user")]
        pub(crate) fn network_answer_pending(&self) -> bool {
            self.options.network.is_active() && self.network.report.is_none()
        }

        /// A check is on and did not find this computer attached to the
        /// subraum network: reaching it, as through a VPN, is not being
        /// there. With detection off nothing is known, and nothing is denied.
        #[cfg(feature = "user")]
        pub(crate) fn network_check_denies_inside(&self) -> bool {
            self.options.network.is_active()
                && !(self.network.report.as_ref()).is_some_and(|report| report.present)
        }

        /// Start a check unless one is running. `false` when detection is off.
        pub(crate) fn check_network(&mut self, announced: bool) -> bool {
            if !self.options.network.is_active() {
                return false;
            }
            self.network.announced |= announced;
            if !self.network.busy {
                self.network.busy = self
                    .network
                    .tx
                    .as_ref()
                    .is_some_and(|tx| tx.send(()).is_ok());
            }
            if announced {
                if self.network.busy {
                    self.set_status("Checking the network…", StatusKind::Info);
                } else {
                    self.network.announced = false;
                    self.set_status("Network check is not running", StatusKind::Error);
                }
            }
            true
        }

        pub(crate) fn handle_network_event(&mut self, report: Event) {
            let state = report.state;
            let summary = report.summary();
            tracing::info!("network: {state} ({summary})");
            self.network.busy = false;
            self.network.state = state;
            self.network.report = Some(report);
            let announced = std::mem::take(&mut self.network.announced);
            if std::mem::take(&mut self.network.connect_deferred) {
                if state == NetworkState::Outside {
                    self.set_status(
                        "Not in the subraum network — not connecting (C to connect anyway)",
                        StatusKind::Error,
                    );
                } else {
                    self.connect_automatically();
                }
            } else if announced {
                let kind = match state {
                    NetworkState::Inside => StatusKind::Success,
                    NetworkState::Outside | NetworkState::Unknown => StatusKind::Info,
                };
                self.set_status(format!("Network: {state} — {summary}"), kind);
            }
            #[cfg(feature = "user")]
            self.resume_auto_login();
        }

        /// `net: inside` for the header; `None` when detection is off.
        pub(crate) fn network_label(&self) -> Option<&'static str> {
            if !self.options.network.is_active() {
                return None;
            }
            Some(match self.network.report {
                Some(_) => self.network.state.name(),
                None => "checking",
            })
        }
    }
}

#[cfg(all(test, feature = "netdetect"))]
pub(crate) mod tests {
    use std::time::Duration;

    use crossterm::event::KeyCode;
    use subraumctl_netdetect::{NetworkState, Options, Report, Target};

    use crate::TuiOptions;
    use crate::app::{ConnectionState, Section};
    use crate::cli::TuiView;
    use crate::mqtt::MqttCommand;
    use crate::testing::{self, Harness, press};

    fn target() -> Target {
        Target {
            host: "unused".into(),
            port: 1883,
        }
    }

    /// An automatic connect with detection on. No worker runs in tests, so
    /// nothing is probed; the tests hand in the answers.
    pub(crate) fn detecting() -> TuiOptions {
        TuiOptions {
            connect: true,
            network: Options::probing(vec![target()]),
            ..testing::options(TuiView::System)
        }
    }

    pub(crate) fn report(state: NetworkState) -> Report {
        Report {
            state,
            answered: (state == NetworkState::Inside).then(target),
            ssid: None,
            // Inside means attached here: the subraum's router is in use.
            gateway: (state == NetworkState::Inside).then(|| subraumctl_netdetect::GatewayHint {
                address: std::net::Ipv4Addr::new(172, 31, 64, 1),
                mac: Some(subraumctl_netdetect::DEFAULT_GATEWAY_MAC.into()),
                matches: true,
            }),
            present: state == NetworkState::Inside,
            elapsed: Duration::from_millis(12),
            targets: vec![target()],
        }
    }

    #[test]
    fn outside_skips_the_automatic_connect_but_not_the_menu() {
        let Harness {
            mut app, mut mqtt, ..
        } = testing::harness(detecting());
        assert_eq!(app.network(), NetworkState::Unknown);
        assert!(mqtt.try_recv().is_err(), "the connect waits for the check");

        app.handle_network_event(report(NetworkState::Outside));
        assert_eq!(app.network(), NetworkState::Outside);
        assert!(mqtt.try_recv().is_err());
        assert!(matches!(app.connection, ConnectionState::Disconnected));
        assert_eq!(
            app.status.as_ref().unwrap().text,
            "Not in the subraum network — not connecting (C to connect anyway)"
        );

        press(&mut app, KeyCode::Char('C'));
        press(&mut app, KeyCode::Enter);
        assert!(matches!(mqtt.try_recv().unwrap(), MqttCommand::Connect));

        // A later answer never connects or disconnects by itself.
        app.handle_network_event(report(NetworkState::Inside));
        app.handle_network_event(report(NetworkState::Outside));
        assert!(mqtt.try_recv().is_err());
    }

    #[test]
    fn inside_and_unknown_connect_as_before() {
        for state in [NetworkState::Inside, NetworkState::Unknown] {
            let Harness {
                mut app, mut mqtt, ..
            } = testing::harness(detecting());
            app.handle_network_event(report(state));
            assert!(matches!(mqtt.try_recv().unwrap(), MqttCommand::Connect));
            assert!(matches!(app.connection, ConnectionState::Connecting { .. }));
        }
        // Detection off: the connect does not wait.
        let Harness { mut mqtt, .. } = testing::harness(TuiOptions {
            network: Options::disabled(),
            ..detecting()
        });
        assert!(matches!(mqtt.try_recv().unwrap(), MqttCommand::Connect));
        // --no-connect stays disconnected whatever the answer.
        let Harness {
            mut app, mut mqtt, ..
        } = testing::harness(TuiOptions {
            connect: false,
            ..detecting()
        });
        app.handle_network_event(report(NetworkState::Inside));
        assert!(mqtt.try_recv().is_err());
    }

    #[test]
    fn refresh_on_the_system_tab_and_the_menu_check_again() {
        let Harness { mut app, .. } = testing::harness(detecting());
        let (tx, mut checks) = tokio::sync::mpsc::unbounded_channel();
        app.network.tx = Some(tx);
        app.handle_network_event(report(NetworkState::Outside));

        assert_eq!(app.section, Section::System);
        press(&mut app, KeyCode::Char('r'));
        // A second request while one is running does not queue another.
        press(&mut app, KeyCode::Char('r'));
        assert!(checks.try_recv().is_ok() && checks.try_recv().is_err());
        app.handle_network_event(report(NetworkState::Inside));
        let status = &app.status.as_ref().unwrap().text;
        assert_eq!(
            status,
            "Network: inside — subraum router, unused:1883 answered in 12 ms"
        );

        press(&mut app, KeyCode::Char('C'));
        press(&mut app, KeyCode::Enter);
        assert!(checks.try_recv().is_ok());
        app.on_tick();
        assert!(checks.try_recv().is_err(), "nothing polls");
    }
}
