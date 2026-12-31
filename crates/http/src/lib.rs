//! HTTP failure reporting shared by every HTTP service.
//!
//! Errors name the service and a short kind; the URL is only logged, without
//! credentials.

use subraumctl_core::output::redact_url;

/// Why an HTTP request failed, as a short kind without URL or library text.
pub fn http_error_kind(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        return "timed out";
    }
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        let refused = cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::ConnectionRefused);
        if refused {
            return "connection refused";
        }
        let text = cause.to_string().to_lowercase();
        if text.contains("dns error") || text.contains("failed to lookup address") {
            return "DNS lookup failed";
        }
        source = cause.source();
    }
    if error.is_connect() {
        "connection failed"
    } else if error.is_decode() || error.is_body() {
        "invalid response"
    } else {
        "request failed"
    }
}

/// `<service> request failed: <kind>`. The URL is only logged, at the level
/// `-v` shows, and without credentials.
pub fn http_failure(service: &str, url: &str, error: &reqwest::Error) -> eyre::Report {
    let kind = http_error_kind(error);
    log_failed_url(service, url, kind);
    eyre::eyre!("{service} request failed: {kind}")
}

/// Record which URL a failure belongs to, for `-v`.
pub fn log_failed_url(service: &str, url: &str, reason: &str) {
    tracing::info!("{service} request to {} failed: {reason}", redact_url(url));
}
