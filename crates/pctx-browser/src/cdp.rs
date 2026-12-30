use crate::playbook::SelectorTarget;
use crate::pruner::AxNode;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;
use thiserror::Error;

/// Default Chrome DevTools Protocol HTTP endpoint.
pub const DEFAULT_CDP_URL: &str = "http://127.0.0.1:9222";

/// Errors produced by CDP discovery or transport operations.
#[derive(Debug, Error)]
pub enum CdpError {
    #[error("element not found: {0}")]
    ElementNotFound(String),
    #[error("timeout waiting for {0}")]
    Timeout(String),
    #[error("navigation failed for {url}: {reason}")]
    NavigationFailed { url: String, reason: String },
    #[error("invalid CDP URL '{0}': {1}")]
    InvalidUrl(String, String),
    #[error("failed to connect to CDP endpoint '{0}': {1}")]
    ConnectionFailed(String, String),
    #[error("invalid CDP /json/version response: {0}")]
    InvalidResponse(String),
    #[error("action failed: {0}")]
    ActionFailed(String),
    #[error("cdp error: {0}")]
    Other(String),
}

/// Configuration for connecting to a CDP-compatible browser instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CdpConfig {
    pub cdp_url: String,
    pub request_timeout_ms: u64,
}

impl Default for CdpConfig {
    fn default() -> Self {
        Self {
            cdp_url: DEFAULT_CDP_URL.to_string(),
            request_timeout_ms: 5_000,
        }
    }
}

impl CdpConfig {
    /// Load CDP config from environment (`PCTX_CDP_URL`), falling back to `http://127.0.0.1:9222`.
    pub fn from_env() -> Self {
        let cdp_url = std::env::var("PCTX_CDP_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_CDP_URL.to_string());
        Self {
            cdp_url,
            ..Default::default()
        }
    }
}

/// Parsed subset of CDP `/json/version` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CdpVersionInfo {
    #[serde(rename = "Browser", default)]
    pub browser: String,
    #[serde(rename = "Protocol-Version", default)]
    pub protocol_version: String,
    #[serde(rename = "webSocketDebuggerUrl")]
    pub web_socket_debugger_url: String,
}

/// Parse a raw `/json/version` JSON string into `CdpVersionInfo`.
pub fn parse_version_response(json_str: &str) -> Result<CdpVersionInfo, CdpError> {
    let info: CdpVersionInfo = serde_json::from_str(json_str)
        .map_err(|e| CdpError::InvalidResponse(e.to_string()))?;
    if info.web_socket_debugger_url.trim().is_empty() {
        return Err(CdpError::InvalidResponse(
            "missing non-empty webSocketDebuggerUrl".to_string(),
        ));
    }
    Ok(info)
}

fn parse_http_host_port(base_url: &str) -> Result<(String, u16, String), CdpError> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let rest = if let Some(after) = trimmed.strip_prefix("http://") {
        after
    } else if trimmed.starts_with("https://") {
        return Err(CdpError::InvalidUrl(
            base_url.to_string(),
            "only plain http:// CDP discovery endpoints are supported in minimal transport"
                .to_string(),
        ));
    } else {
        return Err(CdpError::InvalidUrl(
            base_url.to_string(),
            "expected http://host:port".to_string(),
        ));
    };

    let (authority, path_prefix) = match rest.split_once('/') {
        Some((a, p)) => (a, format!("/{}", p.trim_end_matches('/'))),
        None => (rest, String::new()),
    };

    if authority.is_empty() {
        return Err(CdpError::InvalidUrl(
            base_url.to_string(),
            "empty host".to_string(),
        ));
    }

    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => {
            let port: u16 = p.parse().map_err(|_| {
                CdpError::InvalidUrl(base_url.to_string(), format!("invalid port '{p}'"))
            })?;
            (h.to_string(), port)
        }
        None => (authority.to_string(), 80),
    };

    Ok((host, port, path_prefix))
}

/// Perform a minimal built-in HTTP/1.1 GET request to `<base_url>/json/version`
/// and return its `webSocketDebuggerUrl`.
pub fn discover_cdp_version_url(base_url: &str) -> Result<String, CdpError> {
    discover_cdp_version_url_with_timeout(base_url, Duration::from_secs(5))
}

/// Same as `discover_cdp_version_url` with an explicit socket timeout.
pub fn discover_cdp_version_url_with_timeout(
    base_url: &str,
    timeout: Duration,
) -> Result<String, CdpError> {
    let (host, port, prefix) = parse_http_host_port(base_url)?;
    let path = if prefix.is_empty() {
        "/json/version".to_string()
    } else {
        format!("{prefix}/json/version")
    };

    let addr = format!("{host}:{port}")
        .to_socket_addrs()
        .map_err(|e| CdpError::ConnectionFailed(base_url.to_string(), e.to_string()))?
        .next()
        .ok_or_else(|| {
            CdpError::ConnectionFailed(base_url.to_string(), "no resolved address".to_string())
        })?;

    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| CdpError::ConnectionFailed(base_url.to_string(), e.to_string()))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\nAccept: application/json\r\n\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| CdpError::ConnectionFailed(base_url.to_string(), e.to_string()))?;

    let mut buf = String::new();
    stream
        .read_to_string(&mut buf)
        .map_err(|e| CdpError::ConnectionFailed(base_url.to_string(), e.to_string()))?;

    let (head, body) = buf
        .split_once("\r\n\r\n")
        .or_else(|| buf.split_once("\n\n"))
        .ok_or_else(|| CdpError::InvalidResponse("missing HTTP header terminator".to_string()))?;

    let status_line = head.lines().next().unwrap_or_default();
    if !status_line.contains(" 200") {
        return Err(CdpError::InvalidResponse(format!(
            "unexpected HTTP status: {status_line}"
        )));
    }

    let info = parse_version_response(body.trim())?;
    Ok(info.web_socket_debugger_url)
}

/// Transport abstraction decoupling PlaybookRunner from the underlying CDP WebSocket driver.
pub trait CdpTransport {
    fn navigate(&mut self, url: &str) -> Result<(), CdpError>;
    fn get_ax_tree(&self) -> Result<Vec<AxNode>, CdpError>;
    fn click(&mut self, target: &SelectorTarget) -> Result<(), CdpError>;
    fn fill(&mut self, target: &SelectorTarget, value: &str) -> Result<(), CdpError>;
    fn select(&mut self, target: &SelectorTarget, value: &str) -> Result<(), CdpError>;
    fn wait_for(&mut self, target: &SelectorTarget, timeout_ms: u64) -> Result<(), CdpError>;
    fn wait_idle(&mut self, _timeout_ms: u64) -> Result<(), CdpError> {
        Ok(())
    }
    fn extract_table(
        &self,
        target: &SelectorTarget,
        max_rows: Option<usize>,
    ) -> Result<serde_json::Value, CdpError>;

    fn current_url(&self) -> Option<String> {
        None
    }

    fn current_title(&self) -> Option<String> {
        None
    }
}

/// Deterministic in-memory `CdpTransport` for unit and integration testing.
#[derive(Debug, Default)]
pub struct MockCdpTransport {
    pub url: Option<String>,
    pub title: Option<String>,
    pub ax_tree: Vec<AxNode>,
    pub tables: BTreeMap<String, serde_json::Value>,
    pub failing_selectors: BTreeSet<String>,
    /// Number of initial attempts to fail for a given selector summary before succeeding.
    pub transient_failures: BTreeMap<String, usize>,
    /// Optional AXTree injected right after a selector fails (simulates validation error appearing).
    pub ax_tree_on_failure: Option<Vec<AxNode>>,
    /// Log of executed actions in order (e.g., `click:data-testid="submit"`).
    pub actions: Vec<String>,
}

impl MockCdpTransport {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn with_ax_tree(mut self, tree: Vec<AxNode>) -> Self {
        self.ax_tree = tree;
        self
    }

    pub fn fail_selector(&mut self, selector_summary: impl Into<String>) {
        self.failing_selectors.insert(selector_summary.into());
    }

    pub fn fail_selector_times(&mut self, selector_summary: impl Into<String>, times: usize) {
        self.transient_failures
            .insert(selector_summary.into(), times);
    }

    pub fn set_table(&mut self, selector_summary: impl Into<String>, rows: serde_json::Value) {
        self.tables.insert(selector_summary.into(), rows);
    }

    fn check_selector(&mut self, op: &str, target: &SelectorTarget) -> Result<(), CdpError> {
        let key = target.summary();
        self.actions.push(format!("{op}:{key}"));

        if self.failing_selectors.contains(&key) {
            if let Some(tree) = self.ax_tree_on_failure.clone() {
                self.ax_tree = tree;
            }
            return Err(CdpError::ElementNotFound(key));
        }

        if let Some(remaining) = self.transient_failures.get_mut(&key) {
            if *remaining > 0 {
                *remaining -= 1;
                return Err(CdpError::ActionFailed(format!("transient error on {key}")));
            }
        }

        Ok(())
    }
}

impl CdpTransport for MockCdpTransport {
    fn navigate(&mut self, url: &str) -> Result<(), CdpError> {
        self.actions.push(format!("navigate:{url}"));
        self.url = Some(url.to_string());
        Ok(())
    }

    fn get_ax_tree(&self) -> Result<Vec<AxNode>, CdpError> {
        Ok(self.ax_tree.clone())
    }

    fn click(&mut self, target: &SelectorTarget) -> Result<(), CdpError> {
        self.check_selector("click", target)
    }

    fn fill(&mut self, target: &SelectorTarget, value: &str) -> Result<(), CdpError> {
        self.check_selector("fill", target)?;
        self.actions.push(format!("fill_val:{value}"));
        Ok(())
    }

    fn select(&mut self, target: &SelectorTarget, value: &str) -> Result<(), CdpError> {
        self.check_selector("select", target)?;
        self.actions.push(format!("select_val:{value}"));
        Ok(())
    }

    fn wait_for(&mut self, target: &SelectorTarget, _timeout_ms: u64) -> Result<(), CdpError> {
        self.check_selector("wait_for", target)
    }

    fn wait_idle(&mut self, _timeout_ms: u64) -> Result<(), CdpError> {
        self.actions.push("wait_idle".to_string());
        Ok(())
    }

    fn extract_table(
        &self,
        target: &SelectorTarget,
        max_rows: Option<usize>,
    ) -> Result<serde_json::Value, CdpError> {
        let key = target.summary();
        if self.failing_selectors.contains(&key) {
            return Err(CdpError::ElementNotFound(key));
        }
        let table = self
            .tables
            .get(&key)
            .cloned()
            .unwrap_or_else(|| serde_json::json!([]));
        if let (Some(limit), serde_json::Value::Array(mut rows)) = (max_rows, table.clone()) {
            rows.truncate(limit);
            return Ok(serde_json::Value::Array(rows));
        }
        Ok(table)
    }

    fn current_url(&self) -> Option<String> {
        self.url.clone()
    }

    fn current_title(&self) -> Option<String> {
        self.title.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn parses_cdp_version_json() {
        let raw = r#"{
            "Browser": "Chrome/132.0.0.0",
            "Protocol-Version": "1.3",
            "webSocketDebuggerUrl": "ws://127.0.0.1:9222/devtools/browser/abc-123"
        }"#;
        let info = parse_version_response(raw).unwrap();
        assert_eq!(info.browser, "Chrome/132.0.0.0");
        assert_eq!(info.protocol_version, "1.3");
        assert_eq!(
            info.web_socket_debugger_url,
            "ws://127.0.0.1:9222/devtools/browser/abc-123"
        );
    }

    #[test]
    fn discovers_cdp_version_over_local_http() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req_buf = [0u8; 512];
            let _ = stream.read(&mut req_buf);
            let body = r#"{"Browser":"Chrome/132","Protocol-Version":"1.3","webSocketDebuggerUrl":"ws://127.0.0.1:9222/devtools/browser/test"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).unwrap();
        });

        let ws_url = discover_cdp_version_url(&format!("http://127.0.0.1:{port}")).unwrap();
        assert_eq!(ws_url, "ws://127.0.0.1:9222/devtools/browser/test");
        handle.join().unwrap();
    }
}
