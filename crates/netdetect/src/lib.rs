//! Detects whether this computer is in the subraum network.
//!
//! The signal is a reachability probe: resolve and TCP-connect to internal
//! `host:port` targets within a short budget. It needs no privileges and
//! works the same on WiFi and LAN, but it cannot tell the subraum from a VPN
//! into it, or from a target that also answers on the internet.
//!
//! The current WiFi SSID, read through `nmcli`, is an optional hint next to
//! the probe. It only decides the result when the caller trusts it.

use std::fmt;
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::process::Stdio;
use std::str::FromStr;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::task::JoinSet;

/// Budget for one detection: all probes and the SSID lookup together.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(1);

const MQTT_PORT: u16 = 1883;
const MQTT_TLS_PORT: u16 = 8883;

/// Where this computer is, as far as the detection can tell.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum NetworkState {
    /// A probe target answered (or a trusted SSID matched).
    Inside,
    /// Targets were probed and none answered in time.
    Outside,
    /// Detection is off or had nothing to probe.
    #[default]
    Unknown,
}

impl NetworkState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Inside => "inside",
            Self::Outside => "outside",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for NetworkState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// One `host:port` to probe. The host is a name or an IP address; IPv6
/// addresses are written in brackets, as in `[fd00::1]:1883`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: u16,
}

impl Target {
    /// The host and port of an MQTT broker URI such as
    /// `tcp://mqtt.subraum.c3pb.de:1883`. Without a port the scheme decides.
    pub fn from_broker(uri: &str) -> Option<Self> {
        let (scheme, rest) = uri.split_once("://")?;
        let authority = rest.split(['/', '?', '#']).next()?;
        // MQTT credentials are separate options, but a URI may still carry them.
        let authority = authority.rsplit('@').next()?;
        if let Ok(target) = authority.parse() {
            return Some(target);
        }
        let port = match scheme {
            "ssl" | "tls" | "mqtts" => MQTT_TLS_PORT,
            _ => MQTT_PORT,
        };
        format!("{authority}:{port}").parse().ok()
    }
}

impl FromStr for Target {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let invalid = || format!("expected HOST:PORT, got {value:?}");
        let (host, port) = value.rsplit_once(':').ok_or_else(invalid)?;
        let host = match host.strip_prefix('[') {
            Some(address) => address.strip_suffix(']').ok_or_else(invalid)?,
            // An unbracketed colon would make the port ambiguous.
            None if host.contains(':') => return Err(invalid()),
            None => host,
        };
        if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(invalid());
        }
        let port = port
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| format!("invalid port in {value:?}"))?;
        Ok(Self {
            host: host.to_owned(),
            port,
        })
    }
}

impl fmt::Display for Target {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(formatter, "[{}]:{}", self.host, self.port)
        } else {
            write!(formatter, "{}:{}", self.host, self.port)
        }
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    /// `false` skips everything; the result is [`NetworkState::Unknown`].
    pub enabled: bool,
    pub targets: Vec<Target>,
    pub timeout: Duration,
    /// WiFi names of the subraum. Empty: `nmcli` is never run.
    pub ssids: Vec<String>,
    /// A matching SSID counts as inside even when no target answered.
    pub trust_ssid: bool,
    /// The `nmcli` binary; a bare name is looked up on `PATH`.
    pub nmcli: PathBuf,
}

impl Options {
    /// Detection switched off.
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            targets: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
            ssids: Vec::new(),
            trust_ssid: false,
            nmcli: PathBuf::from("nmcli"),
        }
    }

    /// Probe `targets` with the default budget and no SSID hint.
    pub fn probing(targets: Vec<Target>) -> Self {
        Self {
            enabled: true,
            targets,
            ..Self::disabled()
        }
    }

    /// Whether [`detect`] would do anything.
    pub fn is_active(&self) -> bool {
        self.enabled && (!self.targets.is_empty() || !self.ssids.is_empty())
    }
}

/// The WiFi network this computer is connected to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsidHint {
    pub ssid: String,
    /// The SSID is one of [`Options::ssids`].
    pub matches: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub state: NetworkState,
    /// The first target that accepted a connection.
    pub answered: Option<Target>,
    /// `None` when no SSID was asked for, `nmcli` is missing or failed, or
    /// this computer is not on WiFi.
    pub ssid: Option<SsidHint>,
    pub elapsed: Duration,
    /// What was probed.
    pub targets: Vec<Target>,
}

impl Report {
    fn unknown(targets: Vec<Target>) -> Self {
        Self {
            state: NetworkState::Unknown,
            answered: None,
            ssid: None,
            elapsed: Duration::ZERO,
            targets,
        }
    }

    pub fn json(&self) -> Value {
        json!({
            "network": self.state.name(),
            "answered": self.answered.as_ref().map(Target::to_string),
            "targets": self.targets.iter().map(Target::to_string).collect::<Vec<_>>(),
            "ssid": self.ssid.as_ref().map(|hint| hint.ssid.as_str()),
            "ssid_matches": self.ssid.as_ref().map(|hint| hint.matches),
            "elapsed_ms": self.elapsed.as_millis() as u64,
        })
    }

    /// One line saying why the state is what it is.
    pub fn summary(&self) -> String {
        let elapsed = format!("{} ms", self.elapsed.as_millis());
        match (self.state, &self.answered) {
            (NetworkState::Inside, Some(target)) => format!("{target} answered in {elapsed}"),
            (NetworkState::Inside, None) => "trusted WiFi name, no target answered".into(),
            (NetworkState::Outside, _) => format!("no target answered in {elapsed}"),
            (NetworkState::Unknown, _) => "not checked".into(),
        }
    }
}

/// Run one detection. Never fails: what cannot be determined is reported as
/// [`NetworkState::Unknown`] or a missing hint.
pub async fn detect(options: &Options) -> Report {
    if !options.is_active() {
        return Report::unknown(options.targets.clone());
    }
    let started = Instant::now();
    let (answered, ssid) =
        tokio::join!(probe(&options.targets, options.timeout), ssid_hint(options));
    let trusted = options.trust_ssid && ssid.as_ref().is_some_and(|hint| hint.matches);
    let state = if answered.is_some() || trusted {
        NetworkState::Inside
    } else if options.targets.is_empty() {
        NetworkState::Unknown
    } else {
        NetworkState::Outside
    };
    Report {
        state,
        answered,
        ssid,
        elapsed: started.elapsed(),
        targets: options.targets.clone(),
    }
}

/// Connect to every target at once; the first that accepts wins. `None` when
/// none did within `budget`.
pub async fn probe(targets: &[Target], budget: Duration) -> Option<Target> {
    let mut probes = JoinSet::new();
    for target in targets {
        let target = target.clone();
        probes.spawn(async move { reachable(&target).await.then_some(target) });
    }
    let first_answer = async {
        while let Some(result) = probes.join_next().await {
            if let Ok(Some(target)) = result {
                return Some(target);
            }
        }
        None
    };
    // Dropping the set aborts the probes that are still running.
    tokio::time::timeout(budget, first_answer)
        .await
        .ok()
        .flatten()
}

async fn reachable(target: &Target) -> bool {
    let Some(addresses) = resolve(target).await else {
        return false;
    };
    // All addresses at once: an unroutable IPv6 address must not use up the
    // budget before IPv4 is tried.
    let mut attempts = JoinSet::new();
    for address in addresses {
        attempts.spawn(async move { TcpStream::connect(address).await.is_ok() });
    }
    while let Some(result) = attempts.join_next().await {
        if result.unwrap_or(false) {
            return true;
        }
    }
    false
}

async fn resolve(target: &Target) -> Option<Vec<SocketAddr>> {
    let (host, port) = (target.host.clone(), target.port);
    let (tx, rx) = tokio::sync::oneshot::channel();
    // A thread of its own, not Tokio's blocking pool: a lookup cannot be
    // cancelled, and the runtime waits for its pool on shutdown. Outside the
    // subraum a lookup can take much longer than the budget, and the process
    // must still be able to exit.
    std::thread::Builder::new()
        .name("netdetect-dns".into())
        .spawn(move || {
            let addresses = (host.as_str(), port)
                .to_socket_addrs()
                .map(Iterator::collect::<Vec<_>>);
            let _ = tx.send(addresses);
        })
        .ok()?;
    rx.await.ok()?.ok()
}

/// The current WiFi SSID, or `None` whenever it cannot be read.
async fn ssid_hint(options: &Options) -> Option<SsidHint> {
    if options.ssids.is_empty() {
        return None;
    }
    let output = tokio::process::Command::new(&options.nmcli)
        .args(["-t", "-f", "active,ssid", "dev", "wifi"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        // A hanging nmcli is left behind by the timeout below.
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(options.timeout, output)
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let ssid = active_ssid(&String::from_utf8_lossy(&output.stdout))?;
    let matches = options.ssids.contains(&ssid);
    Some(SsidHint { ssid, matches })
}

/// The SSID of the `yes:<ssid>` line in `nmcli -t -f active,ssid dev wifi`.
fn active_ssid(output: &str) -> Option<String> {
    let escaped = output.lines().find_map(|line| line.strip_prefix("yes:"))?;
    // Terse mode escapes `:` and `\` with a backslash.
    let mut ssid = String::with_capacity(escaped.len());
    let mut characters = escaped.chars();
    while let Some(character) = characters.next() {
        match character {
            '\\' => ssid.extend(characters.next()),
            other => ssid.push(other),
        }
    }
    (!ssid.is_empty()).then_some(ssid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn listener() -> (TcpListener, Target) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let target = Target {
            host: "127.0.0.1".into(),
            port,
        };
        (listener, target)
    }

    /// A loopback port nothing listens on.
    async fn closed_port() -> Target {
        let (listener, target) = listener().await;
        drop(listener);
        target
    }

    #[test]
    fn targets_parse_and_print() {
        let target: Target = "mqtt.subraum.c3pb.de:1883".parse().unwrap();
        assert_eq!(
            (target.host.as_str(), target.port),
            ("mqtt.subraum.c3pb.de", 1883)
        );
        let v6: Target = "[fd00::1]:80".parse().unwrap();
        assert_eq!(v6.host, "fd00::1");
        assert_eq!(v6.to_string(), "[fd00::1]:80");
        for invalid in [
            "host",
            "host:",
            ":80",
            "host:0",
            "host:99999",
            "fd00::1:80",
            "a b:1",
        ] {
            assert!(invalid.parse::<Target>().is_err(), "{invalid}");
        }
    }

    #[test]
    fn broker_uris_give_the_default_target() {
        let target = |uri| Target::from_broker(uri).map(|target| target.to_string());
        assert_eq!(
            target("tcp://mqtt.subraum.c3pb.de:1883").as_deref(),
            Some("mqtt.subraum.c3pb.de:1883")
        );
        assert_eq!(target("tcp://broker").as_deref(), Some("broker:1883"));
        assert_eq!(target("ssl://broker").as_deref(), Some("broker:8883"));
        assert_eq!(target("tcp://[::1]:1884").as_deref(), Some("[::1]:1884"));
        assert_eq!(target("not a uri"), None);
    }

    #[tokio::test]
    async fn a_listener_is_inside_and_a_closed_port_outside() {
        let (_listener, open) = listener().await;
        let closed = closed_port().await;

        let report = detect(&Options::probing(vec![closed.clone(), open.clone()])).await;
        assert_eq!(report.state, NetworkState::Inside);
        assert_eq!(report.answered, Some(open));
        assert_eq!(report.json()["network"], "inside");

        let report = detect(&Options::probing(vec![closed])).await;
        assert_eq!(report.state, NetworkState::Outside);
        assert_eq!(report.answered, None);
    }

    #[tokio::test]
    async fn disabled_or_without_targets_is_unknown() {
        let (_listener, open) = listener().await;
        let disabled = Options {
            enabled: false,
            ..Options::probing(vec![open])
        };
        assert_eq!(detect(&disabled).await.state, NetworkState::Unknown);
        assert_eq!(
            detect(&Options::probing(Vec::new())).await.state,
            NetworkState::Unknown
        );
    }

    #[tokio::test]
    async fn an_unanswered_probe_ends_with_the_budget() {
        // Accepts nothing: with a full backlog further connects get no answer.
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = socket.local_addr().unwrap();
        let _listener = socket.listen(1).unwrap();
        let mut backlog = Vec::new();
        for _ in 0..16 {
            let connect = TcpStream::connect(address);
            match tokio::time::timeout(Duration::from_millis(100), connect).await {
                Ok(Ok(stream)) => backlog.push(stream),
                _ => break,
            }
        }
        let options = Options {
            timeout: Duration::from_millis(200),
            ..Options::probing(vec![Target {
                host: "127.0.0.1".into(),
                port: address.port(),
            }])
        };
        let started = Instant::now();
        let report = detect(&options).await;
        // Whether the kernel leaves the connect unanswered is up to its
        // backlog handling; the bound holds either way.
        assert!(started.elapsed() < Duration::from_millis(900), "{report:?}");
        if report.state == NetworkState::Outside {
            assert!(report.elapsed >= Duration::from_millis(200));
        }
    }

    #[test]
    fn the_active_ssid_is_unescaped() {
        assert_eq!(
            active_ssid("no:other\nyes:sub\\:raum\\\\x\n").as_deref(),
            Some("sub:raum\\x")
        );
        assert_eq!(active_ssid("no:other\n"), None);
        assert_eq!(active_ssid(""), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_ssid_is_a_hint_unless_trusted() {
        use std::os::unix::fs::PermissionsExt;

        let directory = std::env::temp_dir().join(format!("netdetect-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let nmcli = directory.join("nmcli");
        std::fs::write(&nmcli, "#!/bin/sh\necho no:guest\necho yes:subraum\n").unwrap();
        std::fs::set_permissions(&nmcli, std::fs::Permissions::from_mode(0o755)).unwrap();

        let options = Options {
            ssids: vec!["subraum".into()],
            nmcli: nmcli.clone(),
            ..Options::probing(vec![closed_port().await])
        };
        let report = detect(&options).await;
        assert_eq!(report.state, NetworkState::Outside);
        let hint = SsidHint {
            ssid: "subraum".into(),
            matches: true,
        };
        assert_eq!(report.ssid, Some(hint));

        let trusted = Options {
            trust_ssid: true,
            ..options.clone()
        };
        assert_eq!(detect(&trusted).await.state, NetworkState::Inside);

        let other = Options {
            ssids: vec!["elsewhere".into()],
            trust_ssid: true,
            ..options.clone()
        };
        let report = detect(&other).await;
        assert_eq!(report.state, NetworkState::Outside);
        assert!(!report.ssid.unwrap().matches);

        let missing = Options {
            nmcli: directory.join("no-such-nmcli"),
            trust_ssid: true,
            ..options
        };
        let report = detect(&missing).await;
        assert_eq!((report.state, report.ssid), (NetworkState::Outside, None));

        std::fs::remove_dir_all(&directory).unwrap();
    }
}
