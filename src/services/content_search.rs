// SPDX-License-Identifier: MIT

//! Optional Unix-socket client for the `media-index` v1 content-search daemon.
//!
//! Strata never starts or manages `media-index` in the background. When the
//! user opens Ctrl+K in Contents mode (or views Settings), this module makes a
//! short-lived local request over `$XDG_RUNTIME_DIR/media-index.sock` using
//! newline-delimited JSON. If the socket does not exist or refuses connections,
//! callers receive a clean offline state and nothing else changes.

use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

use serde::{Deserialize, Serialize};

const SOCKET_FILENAME: &str = "media-index.sock";
const STATUS_TIMEOUT: Duration = Duration::from_millis(800);
const SEARCH_FTS_TIMEOUT: Duration = Duration::from_millis(1500);
const SEARCH_HYBRID_TIMEOUT: Duration = Duration::from_millis(5000);
const MAX_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContentSearchMode {
    /// Instant FTS5 exact-word / filename search while typing (zero encoder latency).
    Exact,
    /// Full hybrid FTS5 + semantic vector search after a short debounce pause.
    Hybrid,
}

impl ContentSearchMode {
    fn as_wire_str(self) -> &'static str {
        match self {
            Self::Exact => "fts",
            Self::Hybrid => "hybrid",
        }
    }

    fn timeout(self) -> Duration {
        match self {
            Self::Exact => SEARCH_FTS_TIMEOUT,
            Self::Hybrid => SEARCH_HYBRID_TIMEOUT,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ContentHit {
    pub path: PathBuf,
    pub name: String,
    pub kind: String,
    pub score: f32,
    /// 1-indexed page number for PDF hits.
    pub page: Option<u32>,
    /// Optional normalized `(x0, y0, x1, y1)` page bounding box.
    pub box_norm: Option<[f32; 4]>,
    /// Optional `[start_sec, end_sec]` interval for audio/video hits.
    pub time_range: Option<(f64, f64)>,
    /// Passage snippet with `<mark>...</mark>` around matched terms.
    pub snippet: Option<String>,
}

impl ContentHit {
    /// Compact badge displayed next to the filename (e.g. `p. 4` or `1:25`).
    pub(crate) fn location_badge(&self) -> Option<String> {
        if let Some(page) = self.page.filter(|page| *page > 0) {
            return Some(format!("p. {page}"));
        }
        if let Some((start_sec, _end_sec)) = self.time_range
            && start_sec.is_finite()
            && start_sec >= 0.0
        {
            return Some(format_timestamp(start_sec));
        }
        None
    }

    /// Start playback position for audio/video hits.
    pub(crate) fn start_position(&self) -> Option<Duration> {
        let (start_sec, _) = self.time_range?;
        if !start_sec.is_finite() || start_sec < 0.0 {
            return None;
        }
        Some(Duration::from_secs_f64(start_sec))
    }

    /// Convert `<mark>...</mark>` highlights into safe Pango markup (`<b>...</b>`).
    pub(crate) fn snippet_pango_markup(&self) -> Option<String> {
        let snippet = self.snippet.as_deref()?.trim();
        if snippet.is_empty() {
            return None;
        }
        Some(render_marked_snippet_pango(snippet))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ContentSearchStatus {
    Available {
        state: String,
        indexed_files: u64,
        indexed_units: u64,
        model_id: String,
        roots: Vec<String>,
    },
    Unavailable(String),
}

impl ContentSearchStatus {
    #[cfg(test)]
    pub(crate) fn is_available(&self) -> bool {
        matches!(self, Self::Available { .. })
    }

    pub(crate) fn summary_line(&self) -> String {
        match self {
            Self::Available {
                state,
                indexed_files,
                indexed_units,
                model_id,
                ..
            } => {
                let units_part = if *indexed_units > 0 {
                    format!(" ({indexed_units} units)")
                } else {
                    String::new()
                };
                let model_part = if model_id.is_empty() {
                    String::new()
                } else {
                    format!(" · {model_id}")
                };
                format!("Connected · {indexed_files} files{units_part} · {state}{model_part}")
            }
            Self::Unavailable(_) => {
                "Not running (start the optional media-index service to index files)".to_owned()
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ContentSearchError {
    Unavailable(String),
    Protocol(String),
}

impl ContentSearchError {
    pub(crate) fn user_message(&self) -> String {
        match self {
            Self::Unavailable(_) => {
                "media-index is not running.\nStart the optional media-index service to search file contents."
                    .to_owned()
            }
            Self::Protocol(message) => format!("Content search error: {message}"),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ContentSearchClient {
    socket_path: PathBuf,
}

impl Default for ContentSearchClient {
    fn default() -> Self {
        Self::new(default_socket_path())
    }
}

impl ContentSearchClient {
    pub(crate) fn new(socket_path: PathBuf) -> Self {
        Self { socket_path }
    }

    pub(crate) fn status(&self) -> ContentSearchStatus {
        let req = StatusRequest { cmd: "status" };
        match self.send_request::<_, StatusResponse>(&req, STATUS_TIMEOUT) {
            Ok(resp) => ContentSearchStatus::Available {
                state: resp.indexing.state,
                indexed_files: resp.indexing.indexed_files,
                indexed_units: resp.indexing.indexed_units.unwrap_or(0),
                model_id: resp.backend.map(|b| b.model_id).unwrap_or_default(),
                roots: resp.indexing.roots,
            },
            Err(ContentSearchError::Unavailable(detail))
            | Err(ContentSearchError::Protocol(detail)) => ContentSearchStatus::Unavailable(detail),
        }
    }

    pub(crate) fn search(
        &self,
        query: &str,
        mode: ContentSearchMode,
        limit: usize,
    ) -> Result<Vec<ContentHit>, ContentSearchError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let req = SearchRequest {
            cmd: "search",
            query: trimmed,
            mode: mode.as_wire_str(),
            limit: limit.clamp(1, 200),
        };
        let resp: SearchResponse = self.send_request(&req, mode.timeout())?;
        Ok(resp
            .hits
            .into_iter()
            .map(|wire| {
                let path = PathBuf::from(&wire.path);
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| wire.path.clone());
                let box_norm = wire.r#box.and_then(|vals| {
                    if vals.len() == 4 {
                        Some([vals[0], vals[1], vals[2], vals[3]])
                    } else {
                        None
                    }
                });
                let time_range = wire.time_range.and_then(|vals| {
                    if vals.len() == 2 {
                        Some((vals[0], vals[1]))
                    } else {
                        None
                    }
                });
                ContentHit {
                    path,
                    name,
                    kind: wire.kind,
                    score: wire.score,
                    page: wire.page,
                    box_norm,
                    time_range,
                    snippet: wire.snippet,
                }
            })
            .collect())
    }

    fn send_request<Req, Resp>(
        &self,
        payload: &Req,
        timeout: Duration,
    ) -> Result<Resp, ContentSearchError>
    where
        Req: Serialize,
        Resp: for<'de> Deserialize<'de>,
    {
        let mut stream = UnixStream::connect(&self.socket_path).map_err(|err| {
            ContentSearchError::Unavailable(format!("{}: {err}", self.socket_path.display()))
        })?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));

        let mut encoded = serde_json::to_vec(payload)
            .map_err(|err| ContentSearchError::Protocol(format!("serialize request: {err}")))?;
        encoded.push(b'\n');
        stream
            .write_all(&encoded)
            .and_then(|()| stream.flush())
            .map_err(|err| ContentSearchError::Unavailable(err.to_string()))?;

        let mut reader = BufReader::new(stream.take(MAX_RESPONSE_BYTES));
        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .map_err(|err| ContentSearchError::Unavailable(err.to_string()))?;
        if bytes == 0 {
            return Err(ContentSearchError::Unavailable(
                "media-index closed connection without replying".to_owned(),
            ));
        }

        let envelope: ResponseEnvelope = serde_json::from_str(&line)
            .map_err(|err| ContentSearchError::Protocol(format!("invalid JSON reply: {err}")))?;
        if !envelope.ok {
            let detail = envelope
                .error
                .map(|e| format!("{}: {}", e.code, e.message))
                .unwrap_or_else(|| "request failed".to_owned());
            return Err(ContentSearchError::Protocol(detail));
        }

        serde_json::from_str(&line).map_err(|err| {
            ContentSearchError::Protocol(format!("unexpected response shape: {err}"))
        })
    }
}

/// Resolve `$XDG_RUNTIME_DIR/media-index.sock` (falling back to `~/.cache/media-index/`).
pub(crate) fn default_socket_path() -> PathBuf {
    if let Some(runtime) = env::var_os("XDG_RUNTIME_DIR").filter(|val| !val.is_empty()) {
        return PathBuf::from(runtime).join(SOCKET_FILENAME);
    }
    let home = env::var_os("HOME").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    home.join(".cache")
        .join("media-index")
        .join(SOCKET_FILENAME)
}

/// Format seconds cleanly as `m:ss` (or `h:mm:ss` for clips >= 1 hour).
pub(crate) fn format_timestamp(seconds: f64) -> String {
    let total = seconds.max(0.0).floor() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    }
}

/// Escape plain text for Pango markup while translating `<mark>...</mark>` to `<b>...</b>`.
pub(crate) fn render_marked_snippet_pango(snippet: &str) -> String {
    let normalized = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(normalized.len() + 16);
    let mut rest = normalized.as_str();
    let mut in_mark = false;

    while !rest.is_empty() {
        let tag = if in_mark { "</mark>" } else { "<mark>" };
        match rest.find(tag) {
            Some(pos) => {
                push_xml_escaped(&mut out, &rest[..pos]);
                out.push_str(if in_mark { "</b>" } else { "<b>" });
                in_mark = !in_mark;
                rest = &rest[pos + tag.len()..];
            }
            None => {
                push_xml_escaped(&mut out, rest);
                break;
            }
        }
    }
    if in_mark {
        out.push_str("</b>");
    }
    out
}

fn push_xml_escaped(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
}

#[derive(Serialize)]
struct StatusRequest<'a> {
    cmd: &'a str,
}

#[derive(Serialize)]
struct SearchRequest<'a> {
    cmd: &'a str,
    query: &'a str,
    mode: &'a str,
    limit: usize,
}

#[derive(Deserialize)]
struct ResponseEnvelope {
    ok: bool,
    error: Option<WireError>,
}

#[derive(Deserialize)]
struct WireError {
    code: String,
    message: String,
}

#[derive(Deserialize)]
struct StatusResponse {
    indexing: WireIndexingStatus,
    backend: Option<WireBackendStatus>,
}

#[derive(Deserialize)]
struct WireIndexingStatus {
    state: String,
    indexed_files: u64,
    indexed_units: Option<u64>,
    #[serde(default)]
    roots: Vec<String>,
}

#[derive(Deserialize)]
struct WireBackendStatus {
    model_id: String,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    hits: Vec<WireHit>,
}

#[derive(Deserialize)]
struct WireHit {
    path: String,
    kind: String,
    score: f32,
    page: Option<u32>,
    r#box: Option<Vec<f32>>,
    time_range: Option<Vec<f64>>,
    snippet: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::net::UnixListener, thread};

    #[test]
    fn missing_socket_reports_unavailable_cleanly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let client = ContentSearchClient::new(dir.path().join("absent.sock"));
        assert!(!client.status().is_available());
        let err = client
            .search("hello", ContentSearchMode::Exact, 20)
            .expect_err("absent socket should return Unavailable");
        assert!(matches!(err, ContentSearchError::Unavailable(_)));
    }

    #[test]
    fn mock_socket_handles_status_and_search_modes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock_path = dir.path().join("media-index.sock");
        let listener = UnixListener::bind(&sock_path).expect("bind unix socket");

        let server = thread::spawn(move || {
            for stream in listener.incoming().take(3) {
                let mut stream = stream.expect("accept");
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut req_line = String::new();
                reader.read_line(&mut req_line).expect("read request");
                let req: serde_json::Value =
                    serde_json::from_str(&req_line).expect("parse request json");
                let reply = match req["cmd"].as_str() {
                    Some("status") => serde_json::json!({
                        "protocol_version": 1,
                        "ok": true,
                        "indexing": {
                            "state": "idle",
                            "indexed_files": 42,
                            "indexed_units": 128,
                            "roots": ["/tmp/vault"]
                        },
                        "backend": {"model_id": "stub-v1"}
                    }),
                    Some("search") => {
                        let mode = req["mode"].as_str().unwrap_or("hybrid");
                        serde_json::json!({
                            "protocol_version": 1,
                            "ok": true,
                            "mode": mode,
                            "hits": [
                                {
                                    "path": "/tmp/vault/invoice.pdf",
                                    "kind": "pdf",
                                    "score": 0.94,
                                    "page": 3,
                                    "box": [0.1, 0.2, 0.8, 0.4],
                                    "time_range": null,
                                    "snippet": "Total due: <mark>SCANNED4820</mark> & tax"
                                },
                                {
                                    "path": "/tmp/vault/memo.wav",
                                    "kind": "audio",
                                    "score": 0.81,
                                    "page": null,
                                    "box": null,
                                    "time_range": [65.0, 95.0],
                                    "snippet": "Calm voice, <mark>rain</mark> outside"
                                }
                            ]
                        })
                    }
                    _ => {
                        serde_json::json!({"ok": false, "error": {"code": "bad", "message": "bad"}})
                    }
                };
                let mut out = serde_json::to_vec(&reply).expect("serialize reply");
                out.push(b'\n');
                stream.write_all(&out).expect("write reply");
            }
        });

        let client = ContentSearchClient::new(sock_path);
        let st = client.status();
        assert!(st.is_available());
        assert!(st.summary_line().contains("42 files (128 units)"));

        let fts_hits = client
            .search("SCANNED4820", ContentSearchMode::Exact, 20)
            .expect("fts search");
        assert_eq!(fts_hits.len(), 2);
        assert_eq!(fts_hits[0].location_badge().as_deref(), Some("p. 3"));
        assert_eq!(
            fts_hits[0].snippet_pango_markup().as_deref(),
            Some("Total due: <b>SCANNED4820</b> &amp; tax")
        );
        assert_eq!(fts_hits[1].location_badge().as_deref(), Some("1:05"));
        assert_eq!(fts_hits[1].start_position(), Some(Duration::from_secs(65)));

        let hybrid_hits = client
            .search("rain", ContentSearchMode::Hybrid, 20)
            .expect("hybrid search");
        assert_eq!(hybrid_hits.len(), 2);

        server.join().expect("server thread");
    }

    #[test]
    fn pango_escaping_neutralizes_untrusted_markup_and_unclosed_marks() {
        assert_eq!(
            render_marked_snippet_pango("<script>x</script> <mark>a & b</mark> <mark>tail"),
            "&lt;script&gt;x&lt;/script&gt; <b>a &amp; b</b> <b>tail</b>"
        );
        assert_eq!(format_timestamp(0.0), "0:00");
        assert_eq!(format_timestamp(65.9), "1:05");
        assert_eq!(format_timestamp(3661.0), "1:01:01");
    }
}
