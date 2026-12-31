//! Detects whether this computer is in the subraum network.
//!
//! Two questions are answered separately:
//!
//! - *Reachable*: a probe resolves and TCP-connects to internal `host:port`
//!   targets within a short budget. It cannot tell the subraum from a VPN
//!   into it, or from a target that also answers on the internet.
//! - *Present*: this computer is attached to the subraum's own network. The
//!   router it uses has the subraum router's MAC address (read from the
//!   kernel's tables, which works without IPv6 and cannot be true through a
//!   VPN), or the WiFi it is connected to has one of the subraum's names
//!   (read through `nmcli`).
//!
//! Either makes the state [`NetworkState::Inside`]; [`Report::present`] says
//! whether the second one held. Nothing here needs privileges.

use std::fmt;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::process::Stdio;
use std::str::FromStr;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::task::JoinSet;

/// Budget for one detection: all probes and the SSID lookup together.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(1);

/// The subraum router's MAC address on the LAN.
pub const DEFAULT_GATEWAY_MAC: &str = "00:0d:b9:3c:b8:91";

/// The WiFi names of the subraum.
pub const DEFAULT_SSIDS: [&str; 2] = ["subraum", "subraum-legacy"];

/// Where Linux lists routes (`route`) and neighbours (`arp`).
const NET_DIR: &str = "/proc/net";

const MQTT_PORT: u16 = 1883;
const MQTT_TLS_PORT: u16 = 8883;

/// Where this computer is, as far as the detection can tell.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum NetworkState {
    /// A probe target answered, or this computer is attached to the
    /// subraum's network (see [`Report::present`]).
    Inside,
    /// Every check ran and none found the subraum.
    Outside,
    /// Detection is off or had nothing to check.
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
    /// MAC addresses of the subraum's router, as [`normalize_mac`] writes
    /// them. Empty: the router is not looked at.
    pub gateway_macs: Vec<String>,
    /// Send one empty UDP datagram to the router when the kernel has not
    /// learnt its MAC address yet, which makes it ask for it.
    pub nudge_gateway: bool,
    /// The `nmcli` binary; a bare name is looked up on `PATH`.
    pub nmcli: PathBuf,
    /// Directory of the kernel's `route` and `arp` tables.
    pub net_dir: PathBuf,
}

impl Options {
    /// Detection switched off.
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            targets: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
            ssids: Vec::new(),
            gateway_macs: Vec::new(),
            nudge_gateway: false,
            nmcli: PathBuf::from("nmcli"),
            net_dir: PathBuf::from(NET_DIR),
        }
    }

    /// Probe `targets` with the default budget; no WiFi or router check.
    pub fn probing(targets: Vec<Target>) -> Self {
        Self {
            enabled: true,
            targets,
            ..Self::disabled()
        }
    }

    /// Whether [`detect`] would do anything.
    pub fn is_active(&self) -> bool {
        self.enabled
            && !(self.targets.is_empty() && self.ssids.is_empty() && self.gateway_macs.is_empty())
    }
}

/// A MAC address in the one spelling the kernel uses: six lower-case hex
/// pairs separated by colons. `-` is accepted as a separator.
pub fn normalize_mac(value: &str) -> Result<String, String> {
    let pairs: Vec<&str> = value.trim().split([':', '-']).collect();
    let valid = pairs.len() == 6
        && pairs
            .iter()
            .all(|pair| pair.len() == 2 && pair.chars().all(|c| c.is_ascii_hexdigit()));
    if valid {
        Ok(pairs.join(":").to_ascii_lowercase())
    } else {
        Err(format!(
            "expected a MAC address like {DEFAULT_GATEWAY_MAC}, got {value:?}"
        ))
    }
}

/// The router this computer sends its IPv4 traffic to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayHint {
    pub address: Ipv4Addr,
    /// `None` while the kernel has not learnt it.
    pub mac: Option<String>,
    /// The MAC address is one of [`Options::gateway_macs`].
    pub matches: bool,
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
    /// `None` when no router was asked for, there is no IPv4 default route,
    /// or the kernel's tables cannot be read (not Linux).
    pub gateway: Option<GatewayHint>,
    /// This computer is attached to the subraum's own network: the router
    /// or the WiFi name matched. A VPN into the subraum does not make this
    /// true, so it is what "being there" should depend on.
    pub present: bool,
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
            gateway: None,
            present: false,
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
            "gateway": self.gateway.as_ref().map(|hint| hint.address.to_string()),
            "gateway_mac": self.gateway.as_ref().and_then(|hint| hint.mac.as_deref()),
            "gateway_matches": self.gateway.as_ref().map(|hint| hint.matches),
            "present": self.present,
            "elapsed_ms": self.elapsed.as_millis() as u64,
        })
    }

    /// What attaches this computer to the subraum's network, if anything.
    pub fn attachment(&self) -> Option<&'static str> {
        if self.gateway.as_ref().is_some_and(|hint| hint.matches) {
            Some("subraum router")
        } else if self.ssid.as_ref().is_some_and(|hint| hint.matches) {
            Some("subraum WiFi")
        } else {
            None
        }
    }

    /// The outcome of the probe alone, for where [`Self::attachment`] is
    /// shown next to it.
    pub fn probe_summary(&self) -> String {
        let elapsed = format!("{} ms", self.elapsed.as_millis());
        match (self.state, &self.answered) {
            (NetworkState::Unknown, _) => "not checked".into(),
            (_, Some(target)) => format!("{target} answered in {elapsed}"),
            (_, None) if self.targets.is_empty() => "nothing probed".into(),
            (_, None) => format!("no target answered in {elapsed}"),
        }
    }

    /// One line saying why the state is what it is.
    pub fn summary(&self) -> String {
        let elapsed = format!("{} ms", self.elapsed.as_millis());
        let attached = self.attachment();
        match (self.state, attached, &self.answered) {
            (NetworkState::Inside, Some(attached), Some(target)) => {
                format!("{attached}, {target} answered in {elapsed}")
            }
            (NetworkState::Inside, Some(attached), None) => {
                format!("{attached}, no target answered")
            }
            (NetworkState::Inside, None, Some(target)) => {
                format!("{target} answered in {elapsed}, but not attached to the subraum network")
            }
            (NetworkState::Inside, None, None) | (NetworkState::Outside, ..) => {
                format!("no subraum router or WiFi, no target answered in {elapsed}")
            }
            (NetworkState::Unknown, ..) => "not checked".into(),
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
    // After the probe: its traffic is what usually makes the kernel learn
    // the router's MAC address.
    let gateway = gateway_hint(options).await;
    let present = gateway.as_ref().is_some_and(|hint| hint.matches)
        || ssid.as_ref().is_some_and(|hint| hint.matches);
    let state = if answered.is_some() || present {
        NetworkState::Inside
    } else {
        NetworkState::Outside
    };
    Report {
        state,
        answered,
        ssid,
        gateway,
        present,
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

/// The IPv4 default router and what the kernel knows about it. With several
/// default routes the one that matches wins, else the preferred one.
async fn gateway_hint(options: &Options) -> Option<GatewayHint> {
    if options.gateway_macs.is_empty() {
        return None;
    }
    let routes = std::fs::read_to_string(options.net_dir.join("route")).ok()?;
    let gateways = default_gateways(&routes);
    let mut hints = read_gateways(options, &gateways);
    if options.nudge_gateway && hints.iter().any(|hint| hint.mac.is_none()) {
        for hint in hints.iter().filter(|hint| hint.mac.is_none()) {
            // Port 9 is discard. Nothing has to answer: sending is what
            // makes the kernel resolve the address.
            if let Ok(socket) = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await {
                let _ = socket.send_to(&[], (hint.address, 9)).await;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        hints = read_gateways(options, &gateways);
    }
    let matching = hints.iter().position(|hint| hint.matches).unwrap_or(0);
    (!hints.is_empty()).then(|| hints.swap_remove(matching))
}

fn read_gateways(options: &Options, gateways: &[(Ipv4Addr, String)]) -> Vec<GatewayHint> {
    let neighbours = std::fs::read_to_string(options.net_dir.join("arp")).unwrap_or_default();
    gateways
        .iter()
        .map(|(address, interface)| {
            let mac = neighbour_mac(&neighbours, *address, interface);
            let matches = mac
                .as_ref()
                .is_some_and(|mac| options.gateway_macs.contains(mac));
            GatewayHint {
                address: *address,
                mac,
                matches,
            }
        })
        .collect()
}

/// The routers of the default routes in `/proc/net/route`, preferred first,
/// each with its interface.
fn default_gateways(routes: &str) -> Vec<(Ipv4Addr, String)> {
    const RTF_GATEWAY: u32 = 0x2;
    let hex = |field: &str| u32::from_str_radix(field, 16).ok();
    let mut gateways: Vec<(u32, Ipv4Addr, String)> = routes
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let [
                interface,
                destination,
                gateway,
                flags,
                _,
                _,
                metric,
                mask,
                ..,
            ] = fields[..]
            else {
                return None;
            };
            let default = hex(destination)? == 0 && hex(mask)? == 0;
            if !default || hex(flags)? & RTF_GATEWAY == 0 {
                return None;
            }
            // The kernel prints the address as the number its four bytes
            // make on this machine.
            let address = Ipv4Addr::from(hex(gateway)?.to_ne_bytes());
            Some((metric.parse().ok()?, address, interface.to_owned()))
        })
        .collect();
    gateways.sort_by_key(|(metric, ..)| *metric);
    gateways
        .into_iter()
        .map(|(_, address, interface)| (address, interface))
        .collect()
}

/// The MAC address `/proc/net/arp` has for `address` on `interface`.
fn neighbour_mac(neighbours: &str, address: Ipv4Addr, interface: &str) -> Option<String> {
    const ATF_COM: u32 = 0x2;
    neighbours.lines().skip(1).find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [ip, _, flags, mac, _, device] = fields[..] else {
            return None;
        };
        let complete = u32::from_str_radix(flags.trim_start_matches("0x"), 16).ok()? & ATF_COM != 0;
        (complete && ip.parse() == Ok(address) && device == interface)
            .then(|| normalize_mac(mac).ok())
            .flatten()
            .filter(|mac| mac != "00:00:00:00:00:00")
    })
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

    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("netdetect-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_subraum_wifi_name_means_present_without_any_probe_answer() {
        use std::os::unix::fs::PermissionsExt;

        let directory = scratch("ssid");
        let nmcli = directory.join("nmcli");
        std::fs::write(
            &nmcli,
            "#!/bin/sh\necho no:guest\necho yes:subraum-legacy\n",
        )
        .unwrap();
        std::fs::set_permissions(&nmcli, std::fs::Permissions::from_mode(0o755)).unwrap();

        let options = Options {
            ssids: DEFAULT_SSIDS.map(String::from).to_vec(),
            nmcli: nmcli.clone(),
            ..Options::probing(vec![closed_port().await])
        };
        let report = detect(&options).await;
        assert_eq!((report.state, report.present), (NetworkState::Inside, true));
        let hint = SsidHint {
            ssid: "subraum-legacy".into(),
            matches: true,
        };
        assert_eq!(report.ssid, Some(hint));
        assert!(report.summary().starts_with("subraum WiFi, no target"));

        let other = Options {
            ssids: vec!["elsewhere".into()],
            ..options.clone()
        };
        let report = detect(&other).await;
        assert_eq!(
            (report.state, report.present),
            (NetworkState::Outside, false)
        );
        assert!(!report.ssid.unwrap().matches);

        let missing = Options {
            nmcli: directory.join("no-such-nmcli"),
            ..options
        };
        let report = detect(&missing).await;
        assert_eq!((report.state, report.ssid), (NetworkState::Outside, None));

        std::fs::remove_dir_all(&directory).unwrap();
    }

    /// `/proc/net/route` and `/proc/net/arp` as on a laptop in the subraum
    /// with a VPN, Docker and a second, less preferred default route.
    const ROUTES: &str = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
        wlp2s0\t00000000\t0100A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
        enp1s0\t00000000\t01401FAC\t0003\t0\t0\t100\t00000000\t0\t0\t0\n\
        docker0\t000011AC\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0\n\
        enp1s0\t00401FAC\t00000000\t0001\t0\t0\t100\t00FEFFFF\t0\t0\t0\n";
    const NEIGHBOURS: &str = "IP address       HW type     Flags       HW address            Mask     Device\n\
        172.31.64.140    0x1         0x2         66:bb:46:2c:9a:bc     *        enp1s0\n\
        172.31.64.1      0x1         0x0         00:00:00:00:00:00     *        wlp2s0\n\
        172.31.64.1      0x1         0x2         00:0D:B9:3C:B8:91     *        enp1s0\n\
        192.168.0.1      0x1         0x2         aa:bb:cc:dd:ee:ff     *        wlp2s0\n";

    #[test]
    fn the_default_router_and_its_mac_are_read_from_the_kernel_tables() {
        if cfg!(target_endian = "big") {
            return; // The fixture holds addresses as a little-endian kernel prints them.
        }
        let gateways = default_gateways(ROUTES);
        let subraum = Ipv4Addr::new(172, 31, 64, 1);
        let home = Ipv4Addr::new(192, 168, 0, 1);
        assert_eq!(
            gateways,
            [(subraum, "enp1s0".to_owned()), (home, "wlp2s0".to_owned())]
        );
        assert_eq!(
            neighbour_mac(NEIGHBOURS, subraum, "enp1s0").as_deref(),
            Some(DEFAULT_GATEWAY_MAC)
        );
        // An unresolved entry and another interface's entry are no answer.
        assert_eq!(neighbour_mac(NEIGHBOURS, subraum, "wlp2s0"), None);
        assert_eq!(neighbour_mac(NEIGHBOURS, home, "enp1s0"), None);
        assert_eq!(default_gateways("garbage\nmore garbage\n"), []);
    }

    #[test]
    fn mac_addresses_are_normalized_or_refused() {
        assert_eq!(
            normalize_mac(" 00-0D-b9-3C-B8-91 ").as_deref(),
            Ok(DEFAULT_GATEWAY_MAC)
        );
        for invalid in ["", "00:0d:b9:3c:b8", "00:0d:b9:3c:b8:9g", "000db93cb891"] {
            assert!(normalize_mac(invalid).is_err(), "{invalid}");
        }
    }

    #[tokio::test]
    async fn the_subraum_router_means_present_without_any_probe_answer() {
        if cfg!(target_endian = "big") {
            return;
        }
        let directory = scratch("gateway");
        std::fs::write(directory.join("route"), ROUTES).unwrap();
        std::fs::write(directory.join("arp"), NEIGHBOURS).unwrap();
        let options = Options {
            gateway_macs: vec![DEFAULT_GATEWAY_MAC.into()],
            net_dir: directory.clone(),
            ..Options::probing(vec![closed_port().await])
        };
        let report = detect(&options).await;
        assert_eq!((report.state, report.present), (NetworkState::Inside, true));
        let json = report.json();
        assert_eq!(json["gateway"], "172.31.64.1");
        assert_eq!(json["gateway_mac"], DEFAULT_GATEWAY_MAC);
        assert_eq!(
            (&json["gateway_matches"], &json["present"]),
            (&true.into(), &true.into())
        );

        // Another router: its address and MAC are reported, nothing matches.
        let elsewhere = Options {
            gateway_macs: vec!["02:00:00:00:00:01".into()],
            ..options.clone()
        };
        let report = detect(&elsewhere).await;
        assert_eq!(
            (report.state, report.present),
            (NetworkState::Outside, false)
        );
        let hint = report.gateway.unwrap();
        assert_eq!(hint.mac.as_deref(), Some(DEFAULT_GATEWAY_MAC));
        assert!(!hint.matches);

        // A probe that answers without the router is reachable, not present:
        // what a VPN into the subraum looks like.
        let (_listener, open) = listener().await;
        let vpn = Options {
            targets: vec![open],
            ..elsewhere
        };
        let report = detect(&vpn).await;
        assert_eq!(
            (report.state, report.present),
            (NetworkState::Inside, false)
        );
        assert!(
            report.summary().contains("not attached"),
            "{}",
            report.summary()
        );

        // No tables (not Linux): no hint, and no failure.
        let missing = Options {
            net_dir: directory.join("missing"),
            ..options
        };
        assert_eq!(detect(&missing).await.gateway, None);
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
