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
    let info: CdpVersionInfo =
        serde_json::from_str(json_str).map_err(|e| CdpError::InvalidResponse(e.to_string()))?;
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

/// Discover the CDP `webSocketDebuggerUrl` from `<base_url>/json/version`.
pub fn discover_ws_debugger_url(base_url: &str) -> Result<String, CdpError> {
    discover_cdp_version_url(base_url)
}

fn http_get_body(base_url: &str, suffix: &str, timeout: Duration) -> Result<String, CdpError> {
    let (host, port, prefix) = parse_http_host_port(base_url)?;
    let path = if prefix.is_empty() {
        suffix.to_string()
    } else {
        format!("{prefix}{suffix}")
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

    // Read headers first, then read exactly Content-Length bytes when present.
    // Chrome's CDP HTTP server on Windows may ignore `Connection: close` and keep
    // the socket open, causing `read_to_string` to block until WSAETIMEDOUT (10060).
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = stream
            .read(&mut chunk)
            .map_err(|e| CdpError::ConnectionFailed(base_url.to_string(), e.to_string()))?;
        if n == 0 {
            break None;
        }
        raw.extend_from_slice(&chunk[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break Some((pos, 4));
        }
        if let Some(pos) = raw.windows(2).position(|w| w == b"\n\n") {
            break Some((pos, 2));
        }
    };

    let (head_len, sep_len) = header_end
        .ok_or_else(|| CdpError::InvalidResponse("missing HTTP header terminator".to_string()))?;
    let head = String::from_utf8_lossy(&raw[..head_len]).into_owned();
    let body_start = head_len + sep_len;

    let status_line = head.lines().next().unwrap_or_default();
    if !status_line.contains(" 200") {
        return Err(CdpError::InvalidResponse(format!(
            "unexpected HTTP status: {status_line}"
        )));
    }

    let content_length: Option<usize> = head.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        if k.trim().eq_ignore_ascii_case("content-length") {
            v.trim().parse::<usize>().ok()
        } else {
            None
        }
    });

    if let Some(expected_len) = content_length {
        while raw.len().saturating_sub(body_start) < expected_len {
            let n = stream
                .read(&mut chunk)
                .map_err(|e| CdpError::ConnectionFailed(base_url.to_string(), e.to_string()))?;
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..n]);
        }
    } else {
        let _ = stream.read_to_end(&mut raw);
    }

    let body_end = match content_length {
        Some(len) => (body_start + len).min(raw.len()),
        None => raw.len(),
    };
    Ok(String::from_utf8_lossy(&raw[body_start..body_end])
        .trim()
        .to_string())
}

/// Same as `discover_cdp_version_url` with an explicit socket timeout.
pub fn discover_cdp_version_url_with_timeout(
    base_url: &str,
    timeout: Duration,
) -> Result<String, CdpError> {
    let body = http_get_body(base_url, "/json/version", timeout)?;
    let info = parse_version_response(&body)?;
    Ok(info.web_socket_debugger_url)
}

/// Discover a page-level `webSocketDebuggerUrl` from `<base_url>/json/list`
/// (required for `Page.*`, `Accessibility.*`, and `Runtime.*` CDP commands on Chrome).
/// Falls back to `/json/version` if no page target is available.
pub fn discover_page_ws_debugger_url_with_timeout(
    base_url: &str,
    timeout: Duration,
) -> Result<String, CdpError> {
    if let Ok(body) = http_get_body(base_url, "/json/list", timeout) {
        if let Ok(targets) = serde_json::from_str::<Vec<serde_json::Value>>(&body) {
            if let Some(ws) = targets.iter().find_map(|t| {
                let kind = t.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if kind == "page" {
                    t.get("webSocketDebuggerUrl")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| s.to_string())
                } else {
                    None
                }
            }) {
                return Ok(ws);
            }
        }
    }
    discover_cdp_version_url_with_timeout(base_url, timeout)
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

#[cfg(feature = "cdp-ws")]
mod ws_transport {
    use super::{discover_page_ws_debugger_url_with_timeout, CdpConfig, CdpError, CdpTransport};
    use crate::playbook::SelectorTarget;
    use crate::pruner::{AxNode, AxRole};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{json, Value};
    use std::collections::{HashMap, HashSet};
    use std::sync::{mpsc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};
    use tokio::sync::mpsc as tokio_mpsc;
    use tokio_tungstenite::tungstenite::Message;

    struct CommandRequest {
        method: String,
        params: Value,
        reply: mpsc::SyncSender<Result<Value, CdpError>>,
    }

    /// Real Chrome DevTools Protocol WebSocket transport backed by `tokio-tungstenite`.
    ///
    /// Runs a dedicated OS thread with its own single-threaded Tokio runtime so that
    /// synchronous `CdpTransport` calls work safely both outside and inside an existing
    /// Tokio runtime without panicking.
    pub struct WsCdpTransport {
        ws_url: String,
        request_timeout: Duration,
        tx: tokio_mpsc::UnboundedSender<CommandRequest>,
        cached_url: Mutex<Option<String>>,
        cached_title: Mutex<Option<String>>,
    }

    impl std::fmt::Debug for WsCdpTransport {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("WsCdpTransport")
                .field("ws_url", &self.ws_url)
                .field("request_timeout", &self.request_timeout)
                .finish()
        }
    }

    impl WsCdpTransport {
        /// Connect directly to a CDP `webSocketDebuggerUrl` using a 5s request timeout.
        pub fn connect(ws_url: &str) -> Result<Self, CdpError> {
            Self::connect_with_timeout(ws_url, Duration::from_secs(5))
        }

        /// Connect directly to a CDP `webSocketDebuggerUrl` with an explicit timeout.
        pub fn connect_with_timeout(ws_url: &str, timeout: Duration) -> Result<Self, CdpError> {
            let ws_url_owned = ws_url.trim().to_string();
            if !(ws_url_owned.starts_with("ws://") || ws_url_owned.starts_with("wss://")) {
                return Err(CdpError::InvalidUrl(
                    ws_url_owned,
                    "expected ws:// or wss:// WebSocket URL".to_string(),
                ));
            }

            let (tx, rx) = tokio_mpsc::unbounded_channel::<CommandRequest>();
            let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), CdpError>>(1);
            let thread_url = ws_url_owned.clone();

            thread::Builder::new()
                .name("pctx-cdp-ws".to_string())
                .spawn(move || {
                    let rt = match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(rt) => rt,
                        Err(e) => {
                            let _ = ready_tx.send(Err(CdpError::ConnectionFailed(
                                thread_url,
                                format!("failed to build tokio runtime: {e}"),
                            )));
                            return;
                        }
                    };
                    rt.block_on(run_ws_worker(thread_url, timeout, rx, ready_tx));
                })
                .map_err(|e| {
                    CdpError::ConnectionFailed(
                        ws_url_owned.clone(),
                        format!("failed to spawn CDP worker thread: {e}"),
                    )
                })?;

            match ready_rx.recv_timeout(timeout + Duration::from_secs(1)) {
                Ok(Ok(())) => Ok(Self {
                    ws_url: ws_url_owned,
                    request_timeout: timeout,
                    tx,
                    cached_url: Mutex::new(None),
                    cached_title: Mutex::new(None),
                }),
                Ok(Err(e)) => Err(e),
                Err(_) => Err(CdpError::Timeout(format!(
                    "connecting to CDP WebSocket {ws_url_owned}"
                ))),
            }
        }

        /// Discover a page-level `webSocketDebuggerUrl` from `config.cdp_url` (`/json/list`,
        /// falling back to `/json/version`) and connect.
        pub fn from_config(config: &CdpConfig) -> Result<Self, CdpError> {
            let timeout = Duration::from_millis(config.request_timeout_ms.max(100));
            let ws_url = discover_page_ws_debugger_url_with_timeout(&config.cdp_url, timeout)?;
            Self::connect_with_timeout(&ws_url, timeout)
        }

        /// Return the connected `webSocketDebuggerUrl`.
        pub fn ws_url(&self) -> &str {
            &self.ws_url
        }

        /// Send a raw CDP JSON-RPC command and wait for the matching response `result`.
        pub fn send_command(&self, method: &str, params: Value) -> Result<Value, CdpError> {
            let (reply_tx, reply_rx) = mpsc::sync_channel(1);
            self.tx
                .send(CommandRequest {
                    method: method.to_string(),
                    params,
                    reply: reply_tx,
                })
                .map_err(|_| {
                    CdpError::ConnectionFailed(
                        self.ws_url.clone(),
                        "CDP WebSocket worker is disconnected".to_string(),
                    )
                })?;

            match reply_rx.recv_timeout(self.request_timeout) {
                Ok(res) => res,
                Err(_) => Err(CdpError::Timeout(format!("CDP command {method}"))),
            }
        }

        fn evaluate_value(&self, expression: &str) -> Result<Value, CdpError> {
            let result = self.send_command(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": true,
                }),
            )?;

            if let Some(exc) = result.get("exceptionDetails") {
                let text = exc
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("runtime evaluation exception");
                return Err(CdpError::ActionFailed(text.to_string()));
            }

            Ok(result
                .get("result")
                .and_then(|r| r.get("value"))
                .cloned()
                .unwrap_or(Value::Null))
        }
    }

    async fn run_ws_worker(
        ws_url: String,
        connect_timeout: Duration,
        mut rx: tokio_mpsc::UnboundedReceiver<CommandRequest>,
        ready_tx: mpsc::SyncSender<Result<(), CdpError>>,
    ) {
        let connect_res =
            tokio::time::timeout(connect_timeout, tokio_tungstenite::connect_async(&ws_url)).await;

        let (ws_stream, _) = match connect_res {
            Ok(Ok(pair)) => pair,
            Ok(Err(e)) => {
                let _ = ready_tx.send(Err(CdpError::ConnectionFailed(ws_url, e.to_string())));
                return;
            }
            Err(_) => {
                let _ = ready_tx.send(Err(CdpError::Timeout(format!(
                    "WebSocket handshake with {ws_url}"
                ))));
                return;
            }
        };

        let _ = ready_tx.send(Ok(()));

        let (mut write, mut read) = ws_stream.split();
        let mut next_id: u64 = 1;
        let mut pending: HashMap<u64, mpsc::SyncSender<Result<Value, CdpError>>> = HashMap::new();

        loop {
            tokio::select! {
                maybe_req = rx.recv() => {
                    match maybe_req {
                        Some(req) => {
                            let id = next_id;
                            next_id += 1;
                            let payload = json!({
                                "id": id,
                                "method": req.method,
                                "params": req.params,
                            });
                            if let Err(e) = write.send(Message::Text(payload.to_string().into())).await {
                                let _ = req.reply.send(Err(CdpError::ConnectionFailed(ws_url.clone(), e.to_string())));
                                fail_all_pending(&mut pending, &ws_url, &e.to_string());
                                break;
                            }
                            pending.insert(id, req.reply);
                        }
                        None => {
                            let _ = tokio::time::timeout(Duration::from_millis(250), write.close()).await;
                            break;
                        }
                    }
                }
                maybe_msg = read.next() => {
                    match maybe_msg {
                        Some(Ok(Message::Text(text))) => {
                            let parsed: Value = match serde_json::from_str(&text) {
                                Ok(v) => v,
                                Err(_) => continue,
                            };
                            let Some(id) = parsed.get("id").and_then(|v| v.as_u64()) else {
                                // Ignore asynchronous CDP events without an `id`.
                                continue;
                            };
                            if let Some(reply) = pending.remove(&id) {
                                if let Some(err) = parsed.get("error") {
                                    let msg = err
                                        .get("message")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("unknown CDP error")
                                        .to_string();
                                    let _ = reply.send(Err(CdpError::Other(msg)));
                                } else {
                                    let result = parsed.get("result").cloned().unwrap_or(Value::Null);
                                    let _ = reply.send(Ok(result));
                                }
                            }
                        }
                        Some(Ok(Message::Ping(data))) => {
                            let _ = write.send(Message::Pong(data)).await;
                        }
                        Some(Ok(Message::Close(_))) | None => {
                            fail_all_pending(&mut pending, &ws_url, "WebSocket connection closed");
                            break;
                        }
                        Some(Err(e)) => {
                            fail_all_pending(&mut pending, &ws_url, &e.to_string());
                            break;
                        }
                        Some(Ok(_)) => {}
                    }
                }
            }
        }
    }

    fn fail_all_pending(
        pending: &mut HashMap<u64, mpsc::SyncSender<Result<Value, CdpError>>>,
        ws_url: &str,
        reason: &str,
    ) {
        for (_, reply) in pending.drain() {
            let _ = reply.send(Err(CdpError::ConnectionFailed(
                ws_url.to_string(),
                reason.to_string(),
            )));
        }
    }

    fn map_cdp_role(raw: &str) -> AxRole {
        match raw.to_ascii_lowercase().as_str() {
            "button" => AxRole::Button,
            "link" => AxRole::Link,
            "textbox" | "searchbox" => AxRole::Textbox,
            "combobox" | "listbox" => AxRole::Combobox,
            "checkbox" | "switch" => AxRole::Checkbox,
            "menuitem" | "menuitemcheckbox" | "menuitemradio" => AxRole::Menuitem,
            "heading" => AxRole::Heading,
            "alert" => AxRole::Alert,
            "status" => AxRole::Status,
            "form" => AxRole::Form,
            "table" | "grid" => AxRole::Table,
            "row" => AxRole::Row,
            "cell" | "gridcell" | "columnheader" | "rowheader" => AxRole::Cell,
            "list" => AxRole::List,
            "listitem" => AxRole::Listitem,
            "statictext" | "text" => AxRole::Text,
            "generic" | "rootwebarea" | "webarea" => AxRole::Generic,
            "presentation" => AxRole::Presentation,
            "none" => AxRole::None,
            "ignored" => AxRole::Ignored,
            _ => AxRole::Other(raw.to_string()),
        }
    }

    fn ax_value_to_string(v: Option<&Value>) -> Option<String> {
        let obj = v?;
        let inner = obj.get("value")?;
        if let Some(s) = inner.as_str() {
            Some(s.to_string())
        } else if inner.is_number() || inner.is_boolean() {
            Some(inner.to_string())
        } else {
            None
        }
    }

    fn parse_cdp_ax_tree(result: &Value) -> Result<Vec<AxNode>, CdpError> {
        let nodes_val = result
            .get("nodes")
            .and_then(|v| v.as_array())
            .ok_or_else(|| {
                CdpError::InvalidResponse("Accessibility.getFullAXTree missing nodes array".into())
            })?;

        if nodes_val.is_empty() {
            return Ok(Vec::new());
        }

        let mut by_id: HashMap<String, (AxNode, Vec<String>)> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        let mut referenced_children: HashSet<String> = HashSet::new();

        for raw in nodes_val {
            let node_id = raw
                .get("nodeId")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| {
                    raw.get("nodeId")
                        .and_then(|v| v.as_u64())
                        .map(|n| n.to_string())
                });
            let Some(id) = node_id else {
                continue;
            };

            let role_str = ax_value_to_string(raw.get("role")).unwrap_or_else(|| "generic".into());
            let name = ax_value_to_string(raw.get("name")).unwrap_or_default();
            let value = ax_value_to_string(raw.get("value"));
            let ignored = raw
                .get("ignored")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let backend_dom_node_id = raw.get("backendDOMNodeId").and_then(|v| v.as_u64());

            let mut level = None;
            let mut hidden = false;
            let mut disabled = false;
            let mut aria_invalid = false;
            let mut checked = None;

            if let Some(props) = raw.get("properties").and_then(|v| v.as_array()) {
                for prop in props {
                    let prop_name = prop.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let prop_val = prop.get("value").and_then(|v| v.get("value"));
                    match prop_name {
                        "level" => {
                            level = prop_val.and_then(|v| v.as_u64()).map(|n| n as u8);
                        }
                        "hidden" => {
                            hidden = prop_val.and_then(|v| v.as_bool()).unwrap_or(false);
                        }
                        "disabled" => {
                            disabled = prop_val.and_then(|v| v.as_bool()).unwrap_or(false);
                        }
                        "invalid" => {
                            aria_invalid = prop_val
                                .and_then(|v| v.as_str())
                                .map(|s| s != "false" && !s.is_empty())
                                .or_else(|| prop_val.and_then(|v| v.as_bool()))
                                .unwrap_or(false);
                        }
                        "checked" => {
                            checked = prop_val
                                .and_then(|v| v.as_str())
                                .map(|s| s == "true")
                                .or_else(|| prop_val.and_then(|v| v.as_bool()));
                        }
                        _ => {}
                    }
                }
            }

            let child_ids: Vec<String> = raw
                .get("childIds")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|c| {
                            c.as_str()
                                .map(|s| s.to_string())
                                .or_else(|| c.as_u64().map(|n| n.to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default();

            for cid in &child_ids {
                referenced_children.insert(cid.clone());
            }

            let node = AxNode {
                role: map_cdp_role(&role_str),
                name,
                value,
                level,
                hidden,
                ignored,
                aria_hidden: hidden,
                aria_invalid,
                disabled,
                checked,
                backend_dom_node_id,
                css_fallback: None,
                xpath_fallback: None,
                children: Vec::new(),
            };

            order.push(id.clone());
            by_id.insert(id, (node, child_ids));
        }

        fn build_node(
            id: &str,
            by_id: &HashMap<String, (AxNode, Vec<String>)>,
            visiting: &mut HashSet<String>,
        ) -> Option<AxNode> {
            if !visiting.insert(id.to_string()) {
                return None;
            }
            let (mut node, child_ids) = by_id.get(id)?.clone();
            for cid in child_ids {
                if let Some(child) = build_node(&cid, by_id, visiting) {
                    node.children.push(child);
                }
            }
            visiting.remove(id);
            Some(node)
        }

        let mut visiting = HashSet::new();
        let mut roots = Vec::new();
        for id in &order {
            if !referenced_children.contains(id) {
                if let Some(root) = build_node(id, &by_id, &mut visiting) {
                    roots.push(root);
                }
            }
        }
        Ok(roots)
    }

    fn selector_lookup_js(target: &SelectorTarget) -> String {
        let mut checks = Vec::new();
        if let Some(testid) = &target.data_testid {
            let sel = format!("[data-testid={}]", serde_json::to_string(testid).unwrap());
            let sel_js = serde_json::to_string(&sel).unwrap();
            checks.push(format!("document.querySelector({sel_js})"));
        }
        if let Some(label) = &target.aria_label {
            let sel = format!("[aria-label={}]", serde_json::to_string(label).unwrap());
            let sel_js = serde_json::to_string(&sel).unwrap();
            checks.push(format!("document.querySelector({sel_js})"));
        }
        if let Some(css) = &target.css {
            let sel_js = serde_json::to_string(css).unwrap();
            checks.push(format!("document.querySelector({sel_js})"));
        }
        if let Some(mark_id) = target.mark_id {
            let sel_js = serde_json::to_string(&format!("[data-pctx-mark=\"{mark_id}\"]")).unwrap();
            checks.push(format!("document.querySelector({sel_js})"));
        }
        if target.role.is_some() || target.name.is_some() {
            let role_js = serde_json::to_string(&target.role.as_deref().unwrap_or("")).unwrap();
            let name_js = serde_json::to_string(&target.name.as_deref().unwrap_or("")).unwrap();
            checks.push(format!(
                "(function(){{ const r = {role_js}.toLowerCase(); const n = {name_js}; \
                 const candidates = Array.from(document.querySelectorAll('button,a,input,textarea,select,[role]')); \
                 return candidates.find(el => {{ \
                   const er = (el.getAttribute('role') || el.tagName).toLowerCase(); \
                   const roleOk = !r || er === r || (r === 'textbox' && (er === 'input' || er === 'textarea')) || (r === 'combobox' && er === 'select') || (r === 'link' && er === 'a'); \
                   const text = (el.getAttribute('aria-label') || el.innerText || el.textContent || el.placeholder || el.value || '').trim(); \
                   const nameOk = !n || text === n || text.includes(n); \
                   return roleOk && nameOk; \
                 }}) || null; }})()"
            ));
        }

        if checks.is_empty() {
            return "null".to_string();
        }
        checks.join(" || ")
    }

    impl CdpTransport for WsCdpTransport {
        fn navigate(&mut self, url: &str) -> Result<(), CdpError> {
            let result = self.send_command("Page.navigate", json!({ "url": url }))?;
            if let Some(err_text) = result
                .get("errorText")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                return Err(CdpError::NavigationFailed {
                    url: url.to_string(),
                    reason: err_text.to_string(),
                });
            }
            if let Ok(mut guard) = self.cached_url.lock() {
                *guard = Some(url.to_string());
            }
            Ok(())
        }

        fn get_ax_tree(&self) -> Result<Vec<AxNode>, CdpError> {
            let result = self.send_command("Accessibility.getFullAXTree", json!({}))?;
            parse_cdp_ax_tree(&result)
        }

        fn click(&mut self, target: &SelectorTarget) -> Result<(), CdpError> {
            let lookup = selector_lookup_js(target);
            let expr = format!(
                "(function(){{ const el = {lookup}; if (!el) return {{found: false}}; \
                 if (el.scrollIntoView) el.scrollIntoView({{block: 'center', inline: 'center'}}); \
                 const r = el.getBoundingClientRect(); \
                 return {{found: true, x: r.left + r.width / 2, y: r.top + r.height / 2}}; }})()"
            );
            let val = self.evaluate_value(&expr)?;
            if !val.get("found").and_then(|v| v.as_bool()).unwrap_or(false) {
                return Err(CdpError::ElementNotFound(target.summary()));
            }
            let x = val.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let y = val.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);

            self.send_command(
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mousePressed",
                    "x": x,
                    "y": y,
                    "button": "left",
                    "clickCount": 1
                }),
            )?;
            self.send_command(
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseReleased",
                    "x": x,
                    "y": y,
                    "button": "left",
                    "clickCount": 1
                }),
            )?;
            Ok(())
        }

        fn fill(&mut self, target: &SelectorTarget, value: &str) -> Result<(), CdpError> {
            let lookup = selector_lookup_js(target);
            let val_js = serde_json::to_string(value).unwrap();
            let expr = format!(
                "(function(){{ const el = {lookup}; if (!el) return {{found: false}}; \
                 el.focus(); \
                 const proto = el.tagName === 'TEXTAREA' ? window.HTMLTextAreaElement.prototype : window.HTMLInputElement.prototype; \
                 const desc = proto && Object.getOwnPropertyDescriptor(proto, 'value'); \
                 if (desc && desc.set) desc.set.call(el, {val_js}); else el.value = {val_js}; \
                 el.dispatchEvent(new Event('input', {{bubbles: true}})); \
                 el.dispatchEvent(new Event('change', {{bubbles: true}})); \
                 return {{found: true}}; }})()"
            );
            let val = self.evaluate_value(&expr)?;
            if !val.get("found").and_then(|v| v.as_bool()).unwrap_or(false) {
                return Err(CdpError::ElementNotFound(target.summary()));
            }
            Ok(())
        }

        fn select(&mut self, target: &SelectorTarget, value: &str) -> Result<(), CdpError> {
            let lookup = selector_lookup_js(target);
            let val_js = serde_json::to_string(value).unwrap();
            let expr = format!(
                "(function(){{ const el = {lookup}; if (!el) return {{found: false}}; \
                 el.focus(); el.value = {val_js}; \
                 if (el.value !== {val_js} && el.options) {{ \
                   const opt = Array.from(el.options).find(o => o.text === {val_js} || o.value === {val_js}); \
                   if (opt) el.value = opt.value; \
                 }} \
                 el.dispatchEvent(new Event('input', {{bubbles: true}})); \
                 el.dispatchEvent(new Event('change', {{bubbles: true}})); \
                 return {{found: true}}; }})()"
            );
            let val = self.evaluate_value(&expr)?;
            if !val.get("found").and_then(|v| v.as_bool()).unwrap_or(false) {
                return Err(CdpError::ElementNotFound(target.summary()));
            }
            Ok(())
        }

        fn wait_for(&mut self, target: &SelectorTarget, timeout_ms: u64) -> Result<(), CdpError> {
            let lookup = selector_lookup_js(target);
            let expr = format!("Boolean({lookup})");
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            loop {
                let found = self.evaluate_value(&expr)?.as_bool().unwrap_or(false);
                if found {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(CdpError::Timeout(target.summary()));
                }
                thread::sleep(Duration::from_millis(50));
            }
        }

        fn wait_idle(&mut self, timeout_ms: u64) -> Result<(), CdpError> {
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            loop {
                let ready = self
                    .evaluate_value("document.readyState === 'complete'")?
                    .as_bool()
                    .unwrap_or(false);
                if ready {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(CdpError::Timeout("document.readyState complete".into()));
                }
                thread::sleep(Duration::from_millis(50));
            }
        }

        fn extract_table(
            &self,
            target: &SelectorTarget,
            max_rows: Option<usize>,
        ) -> Result<Value, CdpError> {
            let lookup = selector_lookup_js(target);
            let max_js = max_rows
                .map(|n| n.to_string())
                .unwrap_or_else(|| "null".to_string());
            let expr = format!(
                "(function(){{ const table = {lookup}; if (!table) return {{found: false}}; \
                 const headers = Array.from(table.querySelectorAll('thead th')).map(th => (th.innerText || th.textContent || '').trim()); \
                 let rows = Array.from(table.querySelectorAll('tbody tr')); \
                 if (!rows.length) rows = Array.from(table.querySelectorAll('tr')).slice(headers.length ? 1 : 0); \
                 const limit = {max_js}; if (limit !== null) rows = rows.slice(0, limit); \
                 const data = rows.map(tr => {{ \
                   const cells = Array.from(tr.querySelectorAll('td,th')).map(c => (c.innerText || c.textContent || '').trim()); \
                   if (headers.length === cells.length && headers.length > 0) {{ \
                     const obj = {{}}; headers.forEach((h, i) => obj[h] = cells[i]); return obj; \
                   }} \
                   return cells; \
                 }}); \
                 return {{found: true, rows: data}}; }})()"
            );
            let val = self.evaluate_value(&expr)?;
            if !val.get("found").and_then(|v| v.as_bool()).unwrap_or(false) {
                return Err(CdpError::ElementNotFound(target.summary()));
            }
            Ok(val.get("rows").cloned().unwrap_or_else(|| json!([])))
        }

        fn current_url(&self) -> Option<String> {
            if let Ok(val) = self.evaluate_value("window.location.href") {
                if let Some(s) = val.as_str() {
                    if !s.is_empty() {
                        if let Ok(mut guard) = self.cached_url.lock() {
                            *guard = Some(s.to_string());
                        }
                        return Some(s.to_string());
                    }
                }
            }
            self.cached_url.lock().ok().and_then(|g| g.clone())
        }

        fn current_title(&self) -> Option<String> {
            if let Ok(val) = self.evaluate_value("document.title") {
                if let Some(s) = val.as_str() {
                    if let Ok(mut guard) = self.cached_title.lock() {
                        *guard = Some(s.to_string());
                    }
                    return Some(s.to_string());
                }
            }
            self.cached_title.lock().ok().and_then(|g| g.clone())
        }
    }
}

#[cfg(feature = "cdp-ws")]
pub use ws_transport::WsCdpTransport;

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

        let ws_url = discover_ws_debugger_url(&format!("http://127.0.0.1:{port}")).unwrap();
        assert_eq!(ws_url, "ws://127.0.0.1:9222/devtools/browser/test");
        handle.join().unwrap();
    }

    #[cfg(feature = "cdp-ws")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ws_transport_executes_cdp_json_rpc_commands() {
        use crate::pruner::AxRole;
        use futures_util::{SinkExt, StreamExt};
        use serde_json::{json, Value};
        use std::sync::{Arc, Mutex};
        use tokio::net::TcpListener as TokioTcpListener;
        use tokio_tungstenite::tungstenite::Message;

        let listener = TokioTcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let ws_url = format!("ws://{addr}/devtools/page/mock");

        let received_methods: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&received_methods);

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

            // Send an unsolicited CDP event before any responses to ensure worker ignores it.
            let _ = ws
                .send(Message::Text(
                    json!({"method": "Page.frameNavigated", "params": {}})
                        .to_string()
                        .into(),
                ))
                .await;

            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(text) = msg {
                    let req: Value = serde_json::from_str(&text).unwrap();
                    let id = req.get("id").and_then(|v| v.as_u64()).unwrap();
                    let method = req.get("method").and_then(|v| v.as_str()).unwrap();
                    let params = req.get("params").cloned().unwrap_or(Value::Null);
                    recorded.lock().unwrap().push(method.to_string());

                    let result = match method {
                        "Page.navigate" => json!({"frameId": "frame-1"}),
                        "Accessibility.getFullAXTree" => json!({
                            "nodes": [
                                {
                                    "nodeId": "1",
                                    "role": {"value": "RootWebArea"},
                                    "name": {"value": "Demo Page"},
                                    "childIds": ["2", "3"]
                                },
                                {
                                    "nodeId": "2",
                                    "role": {"value": "heading"},
                                    "name": {"value": "Orders"},
                                    "properties": [{"name": "level", "value": {"value": 1}}]
                                },
                                {
                                    "nodeId": "3",
                                    "role": {"value": "button"},
                                    "name": {"value": "Submit"},
                                    "backendDOMNodeId": 42,
                                    "properties": [{"name": "disabled", "value": {"value": false}}]
                                }
                            ]
                        }),
                        "Runtime.evaluate" => {
                            let expr = params
                                .get("expression")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if expr.contains("getBoundingClientRect") {
                                json!({"result": {"value": {"found": true, "x": 120.5, "y": 48.0}}})
                            } else if expr.contains("tbody tr") {
                                json!({"result": {"value": {"found": true, "rows": [{"id": "1", "total": "$10"}]}}})
                            } else {
                                json!({"result": {"value": {"found": true}}})
                            }
                        }
                        "Input.dispatchMouseEvent" => json!({}),
                        _ => json!({}),
                    };

                    let resp = json!({"id": id, "result": result});
                    ws.send(Message::Text(resp.to_string().into()))
                        .await
                        .unwrap();
                }
            }
        });

        // Exercise sync CdpTransport from INSIDE an active Tokio runtime!
        let mut transport = WsCdpTransport::connect(&ws_url).unwrap();
        assert_eq!(transport.ws_url(), ws_url);

        transport.navigate("https://example.test/orders").unwrap();
        let tree = transport.get_ax_tree().unwrap();
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].name, "Demo Page");
        assert_eq!(tree[0].children.len(), 2);
        assert_eq!(tree[0].children[0].role, AxRole::Heading);
        assert_eq!(tree[0].children[0].level, Some(1));
        assert_eq!(tree[0].children[1].role, AxRole::Button);
        assert_eq!(tree[0].children[1].backend_dom_node_id, Some(42));

        let btn = SelectorTarget::by_testid("submit-btn");
        transport.click(&btn).unwrap();

        let input = SelectorTarget::by_css("#email");
        transport.fill(&input, "alice@example.test").unwrap();

        let table = SelectorTarget::by_css("table.orders");
        let rows = transport.extract_table(&table, Some(10)).unwrap();
        assert_eq!(rows, json!([{"id": "1", "total": "$10"}]));

        drop(transport);
        let _ = server.await;

        let methods = received_methods.lock().unwrap().clone();
        assert_eq!(
            methods,
            vec![
                "Page.navigate",
                "Accessibility.getFullAXTree",
                "Runtime.evaluate",
                "Input.dispatchMouseEvent",
                "Input.dispatchMouseEvent",
                "Runtime.evaluate",
                "Runtime.evaluate",
            ]
        );
    }
}
