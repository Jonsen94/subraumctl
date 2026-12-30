//! The GitHub releases API: which releases exist, and bounded downloads.

use std::time::Duration;

use reqwest::Url;
use reqwest::header::{ACCEPT, HeaderMap, HeaderValue};
use serde_json::Value;

use crate::{Build, Error};

/// No version and nothing about the machine: GitHub learns only that some
/// subraumctl asked.
const USER_AGENT: &str = "subraumctl-self-update (https://github.com/matthiasbeyer/subraumctl)";
const ACCEPT_JSON: &str = "application/vnd.github+json";
const ACCEPT_BINARY: &str = "application/octet-stream";

/// Releases looked at by a check. Releases are listed newest first, so the one
/// published last is among them.
const RELEASES_PER_CHECK: u32 = 10;
const MAX_JSON_BYTES: u64 = 4 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Where releases come from: a GitHub repository and the API serving it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    repo: String,
    api_url: Url,
}

impl Source {
    /// `repo` is `OWNER/NAME`. The API must be HTTPS; plain HTTP is accepted
    /// for a loopback address only, which is what tests use.
    pub fn new(repo: &str, api_url: &str) -> Result<Self, String> {
        let valid_part = |part: &str| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        match repo.split_once('/') {
            Some((owner, name)) if valid_part(owner) && valid_part(name) => {}
            _ => return Err(format!("invalid repository {repo:?}: expected OWNER/NAME")),
        }
        let api_url =
            Url::parse(api_url).map_err(|_| "invalid update API URL: not a URL".to_owned())?;
        if !api_url.username().is_empty() || api_url.password().is_some() {
            return Err("invalid update API URL: credentials are not supported".into());
        }
        if api_url.cannot_be_a_base()
            || !(api_url.scheme() == "https" || is_loopback_http(&api_url))
        {
            return Err("invalid update API URL: only HTTPS is allowed".into());
        }
        Ok(Self {
            repo: repo.to_owned(),
            api_url,
        })
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }

    /// `<api>/repos/<owner>/<name>/releases[/<tail>…]`.
    fn releases_url(&self, tail: &[&str]) -> Url {
        let mut url = self.api_url.clone();
        {
            // `new` rejects URLs that cannot be a base.
            let mut segments = url.path_segments_mut().expect("the API URL is a base URL");
            segments.pop_if_empty().push("repos");
            segments.extend(self.repo.split('/'));
            segments.push("releases");
            segments.extend(tail);
        }
        url
    }

    /// The URL a check requests first, for `--dry-run`.
    pub fn check_url(&self) -> String {
        let mut url = self.releases_url(&[]);
        url.query_pairs_mut()
            .append_pair("per_page", &RELEASES_PER_CHECK.to_string());
        url.into()
    }

    /// Download URLs come from the API's answer; they must be as safe as the
    /// API itself.
    fn checked(&self, url: &str) -> Result<Url, Error> {
        let insecure = || Error::InsecureUrl(redacted(url));
        let parsed = Url::parse(url).map_err(|_| insecure())?;
        let allowed = parsed.scheme() == "https"
            || (is_loopback_http(&self.api_url) && is_loopback_http(&parsed));
        if allowed { Ok(parsed) } else { Err(insecure()) }
    }
}

fn is_loopback_http(url: &Url) -> bool {
    url.scheme() == "http" && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// A URL for an error message: without credentials and query.
fn redacted(url: &str) -> String {
    match Url::parse(url) {
        Ok(mut url) => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.set_query(None);
            url.into()
        }
        Err(_) => "an unparsable URL".into(),
    }
}

/// A file attached to a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// The tag without its leading `v`; what `--version` of that build prints.
    pub version: String,
    pub published_at: String,
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|asset| asset.name == name)
    }
}

/// The answer of a check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// The release published last; `None` when the repository has none.
    pub latest: Option<Release>,
    /// Whether the running build's version is a release of the repository. A
    /// local build is not, and then "newer" cannot be known.
    pub current_is_release: bool,
}

impl Check {
    /// The release to offer: the latest one, unless it is what is running.
    pub fn update(&self, build: &Build) -> Option<&Release> {
        self.latest
            .as_ref()
            .filter(|release| release.version != build.version)
    }
}

/// Names from the server end up in messages and file names: only plain
/// version and file name characters are accepted.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

fn parse_release(value: &Value) -> Option<Release> {
    if value["draft"].as_bool() == Some(true) {
        return None;
    }
    let tag = value["tag_name"].as_str()?;
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let published_at = value["published_at"].as_str()?;
    if !is_plain_name(version) {
        return None;
    }
    let assets = value["assets"]
        .as_array()
        .map(|assets| {
            assets
                .iter()
                .filter_map(|asset| {
                    let name = asset["name"].as_str().filter(|name| is_plain_name(name))?;
                    Some(Asset {
                        name: name.to_owned(),
                        url: asset["browser_download_url"].as_str()?.to_owned(),
                        size: asset["size"].as_u64()?,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Release {
        version: version.to_owned(),
        published_at: published_at.to_owned(),
        assets,
    })
}

fn parse_releases(body: &[u8]) -> Result<Vec<Release>, Error> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|_| Error::InvalidResponse("the release list is not JSON".into()))?;
    let releases = value
        .as_array()
        .ok_or_else(|| Error::InvalidResponse("the release list is not an array".into()))?;
    Ok(releases.iter().filter_map(parse_release).collect())
}

/// The release published last. `published_at` is an ISO 8601 UTC timestamp,
/// which sorts as text.
fn latest(releases: Vec<Release>) -> Option<Release> {
    releases
        .into_iter()
        .max_by(|a, b| a.published_at.cmp(&b.published_at))
}

/// Talks to one [`Source`]. Requests carry no token and no information about
/// the user or the machine.
#[derive(Clone, Debug)]
pub struct Client {
    http: reqwest::Client,
    source: Source,
}

impl Client {
    pub fn new(source: Source) -> Result<Self, Error> {
        let mut headers = HeaderMap::new();
        headers.insert(
            "X-GitHub-Api-Version",
            HeaderValue::from_static("2022-11-28"),
        );
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .default_headers(headers)
            .connect_timeout(CONNECT_TIMEOUT)
            // Also applies to redirects, such as the one to the asset storage.
            .https_only(!is_loopback_http(&source.api_url))
            .build()
            .map_err(|_| Error::Request("could not create the HTTP client"))?;
        Ok(Self { http, source })
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    /// Ask which release was published last and whether `build` is a release.
    /// `timeout` bounds each of the at most two requests.
    pub async fn check(&self, build: &Build, timeout: Duration) -> Result<Check, Error> {
        let body = self
            .get(
                &self.source.check_url(),
                ACCEPT_JSON,
                MAX_JSON_BYTES,
                timeout,
            )
            .await?;
        let releases = parse_releases(&body)?;
        let mut current_is_release = releases
            .iter()
            .any(|release| release.version == build.version);
        if !current_is_release && !releases.is_empty() {
            // An old release is not on the first page; ask for it by its tag.
            let tag = format!("v{}", build.version);
            let url = self.source.releases_url(&["tags", &tag]);
            current_is_release = match self
                .get(url.as_str(), ACCEPT_JSON, MAX_JSON_BYTES, timeout)
                .await
            {
                Ok(_) => true,
                Err(Error::Status(404)) => false,
                Err(error) => return Err(error),
            };
        }
        Ok(Check {
            latest: latest(releases),
            current_is_release,
        })
    }

    pub(crate) async fn download(
        &self,
        asset: &crate::Asset,
        limit: u64,
        timeout: Duration,
    ) -> Result<Vec<u8>, Error> {
        if asset.size > limit {
            return Err(Error::TooLarge {
                name: asset.name.clone(),
                limit,
            });
        }
        self.get(&asset.url, ACCEPT_BINARY, limit, timeout)
            .await
            .map_err(|error| match error {
                Error::TooLarge { limit, .. } => Error::TooLarge {
                    name: asset.name.clone(),
                    limit,
                },
                other => other,
            })
    }

    /// GET `url` and return at most `limit` bytes; a longer body is an error,
    /// whatever length the server announced.
    async fn get(
        &self,
        url: &str,
        accept: &'static str,
        limit: u64,
        timeout: Duration,
    ) -> Result<Vec<u8>, Error> {
        let checked = self.source.checked(url)?;
        let failed = |error: reqwest::Error| {
            let kind = subraumctl_http::http_error_kind(&error);
            subraumctl_http::log_failed_url("GitHub", url, kind);
            Error::Request(kind)
        };
        let mut response = self
            .http
            .get(checked)
            .header(ACCEPT, accept)
            .timeout(timeout)
            .send()
            .await
            .map_err(failed)?;
        let status = response.status();
        if !status.is_success() {
            subraumctl_http::log_failed_url("GitHub", url, &format!("HTTP {}", status.as_u16()));
            return Err(Error::Status(status.as_u16()));
        }
        let too_large = || Error::TooLarge {
            name: "the response".into(),
            limit,
        };
        if response
            .content_length()
            .is_some_and(|length| length > limit)
        {
            return Err(too_large());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            if (body.len() + chunk.len()) as u64 > limit {
                return Err(too_large());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{Server, build, release_json};

    #[test]
    fn sources_are_https_repositories() {
        assert!(Source::new("matthiasbeyer/subraumctl", "https://api.github.com").is_ok());
        assert!(Source::new("o/r", "http://127.0.0.1:1/").is_ok());
        for repo in ["subraumctl", "a/b/c", "../x", "o/r?x", ""] {
            assert!(
                Source::new(repo, "https://api.github.com").is_err(),
                "{repo}"
            );
        }
        for url in [
            "http://api.github.com",
            "ftp://127.0.0.1",
            "https://user:secret@api.github.com",
            "nonsense",
        ] {
            let error = Source::new("o/r", url).unwrap_err();
            assert!(!error.contains("secret"), "{url}");
        }
        let source = Source::new("o/r", "https://ghe.example/api/v3/").unwrap();
        assert_eq!(
            source.check_url(),
            "https://ghe.example/api/v3/repos/o/r/releases?per_page=10"
        );
        // A real API never hands out plain HTTP downloads.
        assert!(matches!(
            source.checked("http://127.0.0.1/x?token=secret"),
            Err(Error::InsecureUrl(url)) if !url.contains("secret")
        ));
    }

    #[test]
    fn the_latest_release_is_the_one_published_last() {
        let body = json!([
            release_json("0.1.0-gaaaaaaaaaaaa", "2026-01-01T10:00:00Z", &[]),
            release_json("0.1.0-gcccccccccccc", "2026-01-03T10:00:00Z", &[]),
            release_json("0.1.0-gbbbbbbbbbbbb", "2026-01-02T10:00:00Z", &[]),
            // Not published, and a name that must not reach a terminal.
            {"tag_name": "v9", "draft": true, "published_at": "2027-01-01T00:00:00Z"},
            {"tag_name": "v\u{1b}[31m", "published_at": "2027-01-01T00:00:00Z"},
        ]);
        let releases = parse_releases(body.to_string().as_bytes()).unwrap();
        assert_eq!(releases.len(), 3);
        let check = Check {
            latest: latest(releases),
            current_is_release: true,
        };
        let newest = "0.1.0-gcccccccccccc";
        assert_eq!(check.latest.as_ref().unwrap().version, newest);
        assert_eq!(
            check.update(&build("0.1.0-gaaaaaaaaaaaa")).unwrap().version,
            newest
        );
        assert!(check.update(&build(newest)).is_none());
        assert!(parse_releases(b"{}").is_err());
    }

    #[tokio::test]
    async fn a_check_tells_releases_from_local_builds() {
        let server = Server::start(|_| {
            vec![
                (
                    "/repos/o/r/releases?per_page=10".into(),
                    200,
                    json!([release_json(
                        "0.1.0-gbbbbbbbbbbbb",
                        "2026-01-02T10:00:00Z",
                        &[]
                    )])
                    .to_string()
                    .into_bytes(),
                ),
                (
                    "/repos/o/r/releases/tags/v0.1.0-gaaaaaaaaaaaa".into(),
                    200,
                    b"{}".to_vec(),
                ),
            ]
        });
        let client = server.client();
        let timeout = Duration::from_secs(5);

        let old = client.check(&build("0.1.0-gaaaaaaaaaaaa"), timeout).await;
        assert!(old.unwrap().current_is_release, "found by its tag");
        // The tag lookup answers 404 for a version that was never released.
        let local = client.check(&build("0.1.0"), timeout).await.unwrap();
        assert!(!local.current_is_release);
        assert!(local.update(&build("0.1.0")).is_some());
        let current = client.check(&build("0.1.0-gbbbbbbbbbbbb"), timeout).await;
        assert!(current.unwrap().current_is_release);
        // The request says nothing about who asks.
        let request = server.requests().remove(0).to_lowercase();
        assert!(request.contains("user-agent: subraumctl-self-update"));
        assert!(!request.contains("authorization") && !request.contains("cookie"));
    }

    #[tokio::test]
    async fn failures_and_oversized_answers_are_errors() {
        let server = Server::start(|_| {
            vec![(
                "/repos/o/r/releases?per_page=10".into(),
                403,
                b"rate limited".to_vec(),
            )]
        });
        let check = server
            .client()
            .check(&build("0.1.0"), Duration::from_secs(5))
            .await;
        assert!(matches!(check, Err(Error::Status(403))));

        let server = Server::start(|_| vec![("/big".into(), 200, vec![0; 2048])]);
        let asset = Asset {
            name: "big".into(),
            url: server.url("/big"),
            // The announced size is not trusted.
            size: 10,
        };
        let download = server
            .client()
            .download(&asset, 1024, Duration::from_secs(5))
            .await;
        assert!(matches!(download, Err(Error::TooLarge { name, .. }) if name == "big"));
    }
}
