//! Loopback stand-ins for the services subraumctl talks to, for trying the
//! CLI and TUI away from the space:
//!
//! ```sh
//! cargo run --example fake_infra
//! ```
//!
//! It prints the flags that point subraumctl at the fakes. MQTT (with
//! retained status topics), MPD, Strichliste, InfluxDB and the smoothiesaur
//! command endpoint are covered. The AMQP services (Heizung, Pizzamat,
//! Soundboard) are not: use `scripts/amqp-tests.sh` for those.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

#[path = "../tests/common/mqtt.rs"]
mod mqtt;

const MQTT: &str = "127.0.0.1:18830";
const HTTP: &str = "127.0.0.1:18080";
const MPD: &str = "127.0.0.1:16600";
const ROOMS: [&str; 4] = ["hack", "make", "elab", "lounge"];

fn main() {
    let mut retained = vec![
        ("heimdallr/alert/condition".to_string(), "green".to_string()),
        ("smoothie/coolant/flow".into(), "4.2".into()),
        ("smoothie/safetyLoop".into(), "0x1f".into()),
        ("smoothie/laserpower".into(), "0".into()),
    ];
    for (topic, _) in subraumctl::smoothiesaur::TEMP_TOPICS {
        retained.push((topic.to_string(), "21.5".into()));
    }
    let _broker = mqtt::Broker::bind(
        MQTT,
        mqtt::Config {
            retained,
            ..mqtt::Config::default()
        },
    );
    thread::spawn(|| serve(MPD, mpd));
    println!("Fake infrastructure is listening. Try:\n");
    println!(
        "  cargo run -- --broker tcp://{MQTT} tui --influx-url http://{HTTP}/query \\\n    \
         --strichliste-url http://{HTTP}/strich-api --strichliste-user-id 27 \\\n    \
         --smoothiesaur-url http://{HTTP}/command --mpd-address {MPD}\n"
    );
    println!("Requests are logged below. Ctrl+C stops it.");
    serve(HTTP, http);
}

fn serve(address: &str, handler: fn(TcpStream) -> std::io::Result<()>) {
    let listener = TcpListener::bind(address).unwrap_or_else(|e| panic!("bind {address}: {e}"));
    for stream in listener.incoming().flatten() {
        thread::spawn(move || {
            let _ = handler(stream);
        });
    }
}

fn mpd(mut stream: TcpStream) -> std::io::Result<()> {
    println!("MPD   (new connection)");
    stream.write_all(b"OK MPD 0.23.5\n")?;
    let reader = BufReader::new(stream.try_clone()?);
    for line in reader.lines() {
        let line = line?;
        println!("MPD   {line}");
        stream.write_all(match line.as_str() {
            "status" => b"volume: 60\nstate: play\nelapsed: 61.0\nduration: 240.0\nOK\n",
            "currentsong" => {
                b"file: http://example.invalid/stream\nName: Fake FM\nArtist: Nobody\nTitle: Loopback\nOK\n"
            }
            _ => b"OK\n",
        })?;
    }
    Ok(())
}

/// Serves requests on the connection until the client closes it, as the real
/// services do; each new connection is logged.
fn http(mut stream: TcpStream) -> std::io::Result<()> {
    println!("HTTP  (new connection)");
    let mut reader = BufReader::new(stream.try_clone()?);
    loop {
        let mut request_line = String::new();
        if reader.read_line(&mut request_line)? == 0 {
            return Ok(());
        }
        let mut length = 0;
        loop {
            let mut header = String::new();
            reader.read_line(&mut header)?;
            if header.trim().is_empty() {
                break;
            }
            if let Some(value) = header.to_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        let mut parts = request_line.split_whitespace();
        let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        println!(
            "HTTP  {method} {path} {}",
            String::from_utf8_lossy(&body).trim()
        );
        let reply = match (method, path) {
            (_, "/query") => influx(&parameter(query, "q")),
            ("POST", "/command") => json!({}),
            (_, path) if path.starts_with("/strich-api/") => strichliste(method, path, query),
            _ => json!({"error": "not found"}),
        }
        .to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{reply}",
            reply.len()
        )?;
    }
}

/// One percent-decoded query parameter.
fn parameter(query: &str, name: &str) -> String {
    let raw = query
        .split('&')
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
        .unwrap_or("");
    let mut bytes = Vec::new();
    let mut input = raw.bytes();
    while let Some(byte) = input.next() {
        bytes.push(match byte {
            b'+' => b' ',
            b'%' => {
                let hex = [input.next().unwrap_or(b'0'), input.next().unwrap_or(b'0')];
                u8::from_str_radix(std::str::from_utf8(&hex).unwrap_or("0"), 16).unwrap_or(b'?')
            }
            other => other,
        });
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The number in front of `suffix` after the last occurrence of `prefix`.
fn number(query: &str, prefix: &str) -> Option<u64> {
    let rest = &query[query.rfind(prefix)? + prefix.len()..];
    rest[..rest.find("ms")?].parse().ok()
}

fn influx(query: &str) -> Value {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let end = number(query, "time <= ").unwrap_or(now);
    let power = query.contains("\"modbus\"");
    // History reads bucket by time; table reads return one row.
    let times: Vec<u64> = match (number(query, "time >= "), number(query, "GROUP BY time(")) {
        (Some(start), Some(step)) => (0..600)
            .map(|bucket| start + bucket * step)
            .filter(|time| *time <= end)
            .collect(),
        _ => vec![end.saturating_sub(1000)],
    };
    let wave = |time: u64, offset: f64| offset + (time as f64 / 600_000.0).sin();
    if power {
        // The meter reports milliwatts.
        let scale = 1000.0;
        return json!({"results": [{"statement_id": 0, "series": [{
            "name": "modbus",
            "columns": ["time", "l1", "l2", "l3", "total"],
            "values": times.iter().map(|time| json!([
                time, scale * wave(*time, 400.0), scale * wave(*time, 250.0),
                scale * wave(*time, 120.0), scale * wave(*time, 770.0)
            ])).collect::<Vec<_>>(),
        }]}]});
    }
    let series = |name: &str, base: f64| -> Vec<Value> {
        ROOMS
            .iter()
            .enumerate()
            .map(|(room, location)| {
                json!({
                    "name": name,
                    "tags": {"location": location},
                    "columns": ["time", "value"],
                    "values": times.iter().map(|time| {
                        json!([time, wave(*time, base + room as f64)])
                    }).collect::<Vec<_>>(),
                })
            })
            .collect()
    };
    json!({"results": [
        {"statement_id": 0, "series": series("temp", 19.0)},
        {"statement_id": 1, "series": series("hum", 40.0)},
    ]})
}

fn strichliste(method: &str, path: &str, query: &str) -> Value {
    let me = json!({"id": 27, "name": "Me", "balance": 12.345, "weightedCountOfPurchases": 10.5});
    let offset: usize = parameter(query, "offset").parse().unwrap_or(0);
    let limit: usize = parameter(query, "limit").parse().unwrap_or(50);
    match (method, path.trim_start_matches("/strich-api/")) {
        ("GET", "user") => json!({"overallCount": 3, "limit": null, "offset": offset, "entries":
            if offset == 0 { json!([me,
                {"id": 30, "name": "Other", "balance": -9.5, "weightedCountOfPurchases": 15},
                {"id": 31, "name": "Third", "balance": 0, "weightedCountOfPurchases": 2}]) }
            else { json!([]) }}),
        ("GET", "user/27/transaction") => {
            let total = 120;
            json!({"overallCount": total, "limit": limit, "offset": offset, "entries":
                (offset..(offset + limit).min(total)).map(|index| json!({
                    "id": total - index, "userId": 27, "createDate": "2026-12-30 12:00:00",
                    "value": if index % 3 == 0 { 10.0 } else { -1.5 },
                    "comment": format!("transaction {}", total - index)})).collect::<Vec<_>>()})
        }
        ("POST", _) => json!({"id": 999, "userId": 27, "createDate": "2026-12-30 12:00:00",
            "value": 0, "comment": null}),
        _ => me,
    }
}
