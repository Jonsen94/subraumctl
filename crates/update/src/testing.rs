//! Fixtures for the tests: a loopback HTTP server standing in for GitHub, a
//! fake installed executable in a temporary directory and release archives.
//! No test contacts GitHub or touches the test binary itself.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{Asset, Build, Client, Release, SUBRAUMCTL, Source};

pub const OLD: &str = "0.1.0-gaaaaaaaaaaaa";
pub const NEW: &str = "0.1.0-gbbbbbbbbbbbb";
pub const OLD_BINARY: &[u8] = b"\x7fELF old";
pub const NEW_BINARY: &[u8] = b"\x7fELF new";

pub fn build(version: &str) -> Build {
    Build {
        version: version.into(),
        target: "x86_64-unknown-linux-gnu".into(),
        variant: Some("default".into()),
    }
}

/// The archive of [`NEW`] for [`build`].
pub fn asset_name() -> String {
    build(OLD).asset_name(SUBRAUMCTL, NEW).unwrap()
}

/// One route: path with query, status and body.
pub type Route = (String, u16, Vec<u8>);

/// Answers GET requests from a fixed table (anything else is a 404) until it
/// is dropped.
pub struct Server {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Server {
    /// `routes` is given the base URL, for bodies that link back to the server.
    pub fn start(routes: impl FnOnce(&str) -> Vec<Route>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let routes = routes(&format!("http://{address}"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        // The thread ends with the test process.
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    match stream.read(&mut buffer) {
                        Ok(n) if n > 0 => request.extend_from_slice(&buffer[..n]),
                        _ => break,
                    }
                }
                let request = String::from_utf8_lossy(&request).into_owned();
                let path = request.split(' ').nth(1).unwrap_or_default();
                let (status, body) = routes
                    .iter()
                    .find(|(route, ..)| route == path)
                    .map_or((404, &b"{}"[..]), |(_, status, body)| (*status, &body[..]));
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
                seen.lock().unwrap().push(request);
            }
        });
        Self { address, requests }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    pub fn client(&self) -> Client {
        Client::new(Source::new("o/r", &self.url("")).unwrap()).unwrap()
    }

    /// The requests answered so far, head and all.
    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

/// One element of the API's release list.
pub fn release_json(version: &str, published_at: &str, assets: &[(&str, &str, usize)]) -> Value {
    let assets: Vec<Value> = assets
        .iter()
        .map(|(name, url, size)| json!({"name": name, "browser_download_url": url, "size": size}))
        .collect();
    json!({
        "tag_name": format!("v{version}"),
        "draft": false,
        "prerelease": true,
        "published_at": published_at,
        "assets": assets,
    })
}

/// A tar entry: path, type and content.
pub type Entry<'a> = (String, tar::EntryType, &'a [u8]);

/// A gzipped tar file with the given entries.
pub fn tar_gz(entries: &[Entry]) -> Vec<u8> {
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (path, kind, content) in entries {
        let mut header = tar::Header::new_gnu();
        // Written directly: `set_path` refuses the paths the tests are about.
        header.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
        header.set_entry_type(*kind);
        header.set_mode(0o755);
        header.set_size(content.len() as u64);
        if kind.is_symlink() || kind.is_hard_link() {
            header.set_link_name("subraumctl").unwrap();
        }
        header.set_cksum();
        builder.append(&header, *content).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap()
}

/// What the release workflow packs: a directory with the binary and a README.
pub fn archive(binary: &[u8]) -> Vec<u8> {
    let stem = asset_name().trim_end_matches(".tar.gz").to_owned();
    tar_gz(&[
        (format!("{stem}/"), tar::EntryType::Directory, b""),
        (
            format!("{stem}/subraumctl"),
            tar::EntryType::Regular,
            binary,
        ),
        (
            format!("{stem}/README.md"),
            tar::EntryType::Regular,
            b"readme",
        ),
    ])
}

/// A server offering release [`NEW`] with `archive` as its only archive, and
/// that release as a check would return it. `sums` replaces the correct
/// `SHA256SUMS`.
pub fn release_server(archive: Vec<u8>, sums: Option<String>) -> (Server, Release) {
    let name = asset_name();
    let digest: String = Sha256::digest(&archive)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let sums = sums.unwrap_or_else(|| format!("{digest}  ./{name}\n"));
    let size = archive.len() as u64;
    let sums_size = sums.len() as u64;
    let server = Server::start(|_| {
        vec![
            (format!("/download/{name}"), 200, archive),
            ("/download/SHA256SUMS".into(), 200, sums.into_bytes()),
        ]
    });
    let release = Release {
        version: NEW.into(),
        published_at: "2026-01-02T10:00:00Z".into(),
        assets: vec![
            Asset {
                url: server.url(&format!("/download/{name}")),
                name,
                size,
            },
            Asset {
                name: "SHA256SUMS".into(),
                url: server.url("/download/SHA256SUMS"),
                size: sums_size,
            },
        ],
    };
    (server, release)
}

/// A stand-in for the installed executable, in a directory of its own.
pub struct Installed {
    pub directory: tempfile::TempDir,
    pub executable: PathBuf,
}

impl Installed {
    pub fn new(mode: u32) -> Self {
        let directory = tempfile::tempdir().unwrap();
        // Resolved like the real executable path: the temporary directory may
        // be reached through a symlink.
        let executable = directory.path().canonicalize().unwrap().join("subraumctl");
        std::fs::write(&executable, OLD_BINARY).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(mode)).unwrap();
        Self {
            directory,
            executable,
        }
    }
}
