// SPDX-License-Identifier: MIT

//! The optional `media-index` content index, asked over its Unix socket.
//!
//! Strata never starts or manages `media-index`. Each request is one short-lived connection to
//! `$XDG_RUNTIME_DIR/media-index.sock` carrying one line of JSON each way (protocol v1). When the
//! socket is missing or refuses, callers get [`ContentError::Offline`] and nothing else changes;
//! a daemon that took the request but gave no answer in time has [`ContentError::Failed`].
//! Every call blocks until the daemon answers or its timeout passes, so callers run it off the UI
//! thread.

use std::{
    collections::BTreeMap,
    env,
    io::{BufRead, BufReader, Read, Write},
    ops::Range,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

const SOCKET_NAME: &str = "media-index.sock";
const STATUS_TIMEOUT: Duration = Duration::from_millis(800);
const EXACT_TIMEOUT: Duration = Duration::from_millis(1500);
/// A hybrid search can load the encoder on its first query.
const HYBRID_TIMEOUT: Duration = Duration::from_secs(10);
/// A control request (pause, resume, removing a folder) the daemon answers at once.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
/// `estimate` walks the whole folder and checks each file against the index.
const ESTIMATE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// `index_folders` answers when the folder is indexed, which takes as long as its files do.
const INDEX_TIMEOUT: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// `index_folders` with `confirm` first walks the whole folder and checks each file against the
/// index.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MAX_REPLY_BYTES: u64 = 16 * 1024 * 1024;
/// The most hits one search asks for (`search`'s `limit`).
pub const MAX_CONTENT_HITS: usize = 200;

/// How a content search matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContentMode {
    /// Exact words and file names only: no encoder, fast enough to run on every keystroke.
    Exact,
    /// Exact words fused with semantic similarity: slower, so asked after typing pauses.
    Hybrid,
}

impl ContentMode {
    fn wire(self) -> &'static str {
        match self {
            Self::Exact => "fts",
            Self::Hybrid => "hybrid",
        }
    }

    fn timeout(self) -> Duration {
        match self {
            Self::Exact => EXACT_TIMEOUT,
            Self::Hybrid => HYBRID_TIMEOUT,
        }
    }
}

/// Where in a file a hit lies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContentPlace {
    /// A 1-based PDF page.
    Page(u32),
    /// An offset into audio or video.
    Time(Duration),
}

/// A passage of a hit, with the byte ranges of the words that matched.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snippet {
    pub text: String,
    pub marks: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ContentHit {
    pub path: PathBuf,
    /// The daemon's file kind: `image`, `pdf`, `document`, `audio` or `video`.
    pub kind: String,
    /// Relevance in `0.0..=1.0`.
    pub score: f32,
    pub place: Option<ContentPlace>,
    pub snippet: Option<Snippet>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContentStatus {
    /// `idle`, `running` or `paused`.
    pub state: String,
    pub indexed_files: u64,
    /// The folders the daemon indexes.
    pub roots: Vec<PathBuf>,
    /// Indexed files by the daemon's kind: `image`, `pdf`, `document`, `audio`, `video`.
    pub counts_by_kind: BTreeMap<String, u64>,
    /// Files that failed to index, with why.
    pub failed: Vec<(PathBuf, String)>,
    /// The indexing requests running now, or waiting their turn.
    pub runs: Vec<IndexRun>,
    /// The folders of each request waiting for `resume`, paused before it could run.
    pub queued: Vec<Vec<PathBuf>>,
    /// The requests `index_folders` made that have not ended, and those that ended in the last
    /// minutes, in id order.
    pub requests: Vec<IndexRequest>,
    /// The daemon process, fixed for its life: a request id from another is gone. Empty from a
    /// daemon too old to say.
    pub instance: String,
    /// The embedding model.
    pub model: Option<String>,
    /// Whether the model is loaded on the GPU.
    pub gpu_resident: Option<bool>,
}

/// An indexing request's folders, as the daemon resolved them, with the files it found to index
/// and those it has finished.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexRun {
    pub roots: Vec<PathBuf>,
    /// Waiting its turn or still walking its folders: its totals are not known yet.
    pub scanning: bool,
    pub total_files: u64,
    pub total_bytes: u64,
    pub done_files: u64,
    pub done_bytes: u64,
}

/// What a folder holds for the index, and what of it isn't indexed yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContentEstimate {
    /// The folders counted, as the daemon resolved them (symbolic links followed), in the
    /// order asked; none from a daemon too old to say.
    pub roots: Vec<PathBuf>,
    pub total_files: u64,
    pub total_bytes: u64,
    /// New or changed files: what indexing the folder would process now.
    pub pending_files: u64,
    pub pending_bytes: u64,
}

/// A request `index_folders` made, as [`ContentStatus::requests`] lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexRequest {
    /// Unique within the daemon's [`ContentStatus::instance`].
    pub id: u64,
    pub state: RequestState,
    /// Its folders and progress; while paused, as they stood when it paused.
    pub run: IndexRun,
    /// Why it failed.
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestState {
    /// Waiting for older requests.
    Waiting,
    /// Walking its folders, or indexing.
    Running,
    /// Queued by a pause until `resume`.
    Paused,
    /// Ended normally, with nothing to do among them.
    Done,
    /// Ended with an error.
    Failed,
}

impl RequestState {
    fn parse(state: &str) -> Option<Self> {
        Some(match state {
            "waiting" => Self::Waiting,
            "running" => Self::Running,
            "paused" => Self::Paused,
            "done" => Self::Done,
            "failed" => Self::Failed,
            _ => return None,
        })
    }

    /// Waiting, running or paused.
    pub fn unfinished(self) -> bool {
        matches!(self, Self::Waiting | Self::Running | Self::Paused)
    }
}

/// Why the daemon asks the user before indexing a folder, gravest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caution {
    /// The whole file system.
    Root,
    /// The user's home folder.
    Home,
    /// A network share.
    Network,
    /// More to index than the client allowed.
    Size,
}

impl Caution {
    fn parse(why: &str) -> Option<Self> {
        Some(match why {
            "root" => Self::Root,
            "home" => Self::Home,
            "network" => Self::Network,
            "size" => Self::Size,
            _ => return None,
        })
    }
}

/// How the daemon answered a request to index a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// It asks the user first: nothing started.
    Consent(Consent),
    /// The request indexing the folder, made now or already there.
    Request(Requested),
}

/// What the daemon would index, and why it asks the user first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Consent {
    /// Gravest first; only those Strata knows.
    pub why: Vec<Caution>,
    /// The folders as the daemon resolved them: what the user agrees to.
    pub roots: Vec<PathBuf>,
    pub pending_files: u64,
    pub pending_bytes: u64,
}

/// The request indexing a folder: followed by its id in [`ContentStatus::requests`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Requested {
    pub id: u64,
    pub state: RequestState,
    /// The request's folders, as the daemon resolved them.
    pub roots: Vec<PathBuf>,
    /// What was left to index when a new request was made; none for one already there.
    pub pending_files: Option<u64>,
}

/// How a request to forget a folder ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removed {
    /// The daemon forgot the folder.
    Done,
    /// A running or paused request covers the folder: the daemon kept it.
    Busy,
}

/// How an `index_folders` request ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indexed {
    /// The folder is indexed.
    Done,
    /// Indexing is paused: the daemon keeps the request until `resume`
    /// ([`ContentStatus::queued`]).
    Paused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentError {
    /// Nothing listens on the socket: the daemon isn't running.
    Offline(String),
    /// The daemon took the request but answered with an error, a reply Strata can't read, or
    /// nothing in time.
    Failed(String),
}

impl std::fmt::Display for ContentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Offline(detail) | Self::Failed(detail) => f.write_str(detail),
        }
    }
}

/// The client for one daemon socket.
#[derive(Clone, Debug)]
pub struct ContentIndex {
    socket: PathBuf,
}

impl Default for ContentIndex {
    fn default() -> Self {
        Self::at(default_socket())
    }
}

impl ContentIndex {
    /// The client for the daemon listening on `socket`.
    pub fn at(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
        }
    }

    pub fn status(&self) -> Result<ContentStatus, ContentError> {
        let reply: StatusReply = self.ask(&Request::Status, STATUS_TIMEOUT)?;
        Ok(reply.into_status())
    }

    /// The best `limit` hits for `query`, best first, from files under `within` or anywhere.
    /// An empty query has none.
    pub fn search(
        &self,
        query: &str,
        mode: ContentMode,
        limit: usize,
        within: Option<&Path>,
    ) -> Result<Vec<ContentHit>, ContentError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let request = Request::Search {
            query,
            mode: mode.wire(),
            limit: limit.clamp(1, MAX_CONTENT_HITS),
            roots: within
                .map(wire_path)
                .transpose()?
                .map(|folder| vec![folder]),
        };
        let reply: SearchReply = self.ask(&request, mode.timeout())?;
        Ok(reply.hits.into_iter().map(WireHit::into_hit).collect())
    }

    /// What `folder` holds for the index, and what of it isn't indexed yet. It walks the whole
    /// folder, so it can take a while.
    pub fn estimate(&self, folder: &Path) -> Result<ContentEstimate, ContentError> {
        let request = Request::Estimate {
            roots: vec![wire_path(folder)?],
        };
        let reply: EstimateReply = self.ask(&request, ESTIMATE_TIMEOUT)?;
        Ok(reply.into_estimate())
    }

    /// Indexes `folder`, answering once it is done or paused: [`ContentStatus::runs`] shows its
    /// progress meanwhile. The daemon keeps `folder` as one of its own folders.
    pub fn index(&self, folder: &Path) -> Result<Indexed, ContentError> {
        let request = Request::IndexFolders {
            roots: vec![wire_path(folder)?],
        };
        let reply: IndexedReply = self.ask(&request, INDEX_TIMEOUT)?;
        Ok(match reply.state.as_deref() {
            Some("paused") => Indexed::Paused,
            _ => Indexed::Done,
        })
    }

    /// Asks the daemon to index `folder` in the background, answering at once with the request,
    /// new or joined, that [`ContentStatus::requests`] follows. With more than `above_bytes` to
    /// index, a home folder, the root or a network share, the daemon first asks for consent,
    /// unless `confirmed` names the folders it resolves `folder` to; it walks the folder to tell,
    /// so it can take a while. The daemon keeps `folder` as one of its own folders.
    pub fn request_index(
        &self,
        folder: &Path,
        above_bytes: u64,
        confirmed: Option<&[PathBuf]>,
    ) -> Result<Asked, ContentError> {
        let confirmed_roots = confirmed
            .map(|roots| roots.iter().map(|root| wire_path(root)).collect())
            .transpose()?;
        let request = Request::StartIndexing {
            roots: vec![wire_path(folder)?],
            wait: false,
            confirm: Confirm { above_bytes },
            confirmed_roots,
        };
        let reply: IndexReply = self.ask(&request, REQUEST_TIMEOUT)?;
        reply.into_asked()
    }

    /// Pauses indexing between files.
    pub fn pause(&self) -> Result<(), ContentError> {
        let _: serde::de::IgnoredAny = self.ask(&Request::Pause, CONTROL_TIMEOUT)?;
        Ok(())
    }

    /// Resumes indexing. The daemon answers once the paused requests it kept are done.
    pub fn resume(&self) -> Result<(), ContentError> {
        let _: serde::de::IgnoredAny = self.ask(&Request::Resume, INDEX_TIMEOUT)?;
        Ok(())
    }

    /// Forgets `folder`: the daemon drops what it indexed there. It refuses while a running or
    /// paused request covers `folder` ([`Removed::Busy`]).
    pub fn remove_folder(&self, folder: &Path) -> Result<Removed, ContentError> {
        let request = Request::RemoveRoot {
            root: wire_path(folder)?,
        };
        let reply = self.exchange(&request, CONTROL_TIMEOUT)?;
        let refused = serde_json::from_str::<Envelope>(&reply)
            .ok()
            .filter(|envelope| !envelope.ok)
            .and_then(|envelope| envelope.error)
            .is_some_and(|error| error.code == "busy");
        if refused {
            return Ok(Removed::Busy);
        }
        let _: serde::de::IgnoredAny = decode(&reply)?;
        Ok(Removed::Done)
    }

    fn ask<T: for<'de> Deserialize<'de>>(
        &self,
        request: &Request<'_>,
        timeout: Duration,
    ) -> Result<T, ContentError> {
        decode(&self.exchange(request, timeout)?)
    }

    /// Sends `request` and reads the daemon's reply line, whatever it says.
    fn exchange(&self, request: &Request<'_>, timeout: Duration) -> Result<String, ContentError> {
        let socket = self.socket.display();
        let mut stream = UnixStream::connect(&self.socket)
            .map_err(|error| ContentError::Offline(format!("{socket}: {error}")))?;
        let failed = |error: std::io::Error| ContentError::Failed(format!("{socket}: {error}"));
        stream
            .set_read_timeout(Some(timeout))
            .and_then(|()| stream.set_write_timeout(Some(timeout)))
            .map_err(failed)?;
        let mut line = serde_json::to_vec(request)
            .map_err(|error| ContentError::Failed(format!("request: {error}")))?;
        line.push(b'\n');
        stream.write_all(&line).map_err(failed)?;
        let mut reply = String::new();
        let read = BufReader::new(stream.take(MAX_REPLY_BYTES))
            .read_line(&mut reply)
            .map_err(failed)?;
        if read == 0 {
            return Err(ContentError::Failed(
                "media-index closed the connection without replying".to_owned(),
            ));
        }
        Ok(reply)
    }
}

/// A reply line as `T`, or the daemon's error.
fn decode<T: for<'de> Deserialize<'de>>(line: &str) -> Result<T, ContentError> {
    let envelope: Envelope = serde_json::from_str(line)
        .map_err(|error| ContentError::Failed(format!("invalid reply: {error}")))?;
    if !envelope.ok {
        let detail = envelope.error.map_or_else(
            || "request failed".to_owned(),
            |error| format!("{}: {}", error.code, error.message),
        );
        return Err(ContentError::Failed(detail));
    }
    serde_json::from_str(line)
        .map_err(|error| ContentError::Failed(format!("unexpected reply: {error}")))
}

/// A path as the daemon takes it: a string. A path that isn't UTF-8 has none: a lossy one could
/// name another folder.
fn wire_path(path: &Path) -> Result<String, ContentError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| ContentError::Failed(format!("{}: not a UTF-8 path", path.display())))
}

/// Where the daemon listens: `$XDG_RUNTIME_DIR/media-index.sock`, or under `~/.cache/media-index`
/// without a runtime directory (as `media-index` itself resolves it).
pub fn default_socket() -> PathBuf {
    if let Some(runtime) = env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty()) {
        return PathBuf::from(runtime).join(SOCKET_NAME);
    }
    let home = env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
    home.join(".cache").join("media-index").join(SOCKET_NAME)
}

/// A daemon snippet as plain text: whitespace runs collapse to one space, and each
/// `<mark>…</mark>` becomes a byte range of the text instead of tags.
pub fn parse_snippet(marked: &str) -> Snippet {
    const OPEN: &str = "<mark>";
    const CLOSE: &str = "</mark>";
    let mut out = Snippet::default();
    let mut space = false;
    let mut mark_start: Option<Option<usize>> = None;
    let mut rest = marked;
    while !rest.is_empty() {
        let tag = if mark_start.is_some() { CLOSE } else { OPEN };
        let (segment, after) = match rest.find(tag) {
            Some(at) => (&rest[..at], Some(&rest[at + tag.len()..])),
            None => (rest, None),
        };
        for ch in segment.chars() {
            if ch.is_whitespace() {
                space = !out.text.is_empty();
                continue;
            }
            if std::mem::take(&mut space) {
                out.text.push(' ');
            }
            if let Some(start @ None) = &mut mark_start {
                *start = Some(out.text.len());
            }
            out.text.push(ch);
        }
        let Some(after) = after else { break };
        match mark_start.take() {
            Some(Some(start)) => out.marks.push(start..out.text.len()),
            Some(None) => {}
            None => mark_start = Some(None),
        }
        rest = after;
    }
    if let Some(Some(start)) = mark_start {
        out.marks.push(start..out.text.len());
    }
    out
}

#[derive(Serialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum Request<'a> {
    Status,
    Search {
        query: &'a str,
        mode: &'a str,
        limit: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        roots: Option<Vec<String>>,
    },
    Estimate {
        roots: Vec<String>,
    },
    IndexFolders {
        roots: Vec<String>,
    },
    #[serde(rename = "index_folders")]
    StartIndexing {
        roots: Vec<String>,
        wait: bool,
        confirm: Confirm,
        #[serde(skip_serializing_if = "Option::is_none")]
        confirmed_roots: Option<Vec<String>>,
    },
    Pause,
    Resume,
    RemoveRoot {
        root: String,
    },
}

#[derive(Serialize)]
struct Confirm {
    above_bytes: u64,
}

#[derive(Deserialize)]
struct Envelope {
    ok: bool,
    error: Option<WireError>,
}

#[derive(Deserialize)]
struct WireError {
    code: String,
    message: String,
}

#[derive(Deserialize)]
struct StatusReply {
    indexing: WireIndexing,
    #[serde(default)]
    gpu: Option<WireGpu>,
    #[serde(default)]
    backend: Option<WireBackend>,
}

impl StatusReply {
    fn into_status(self) -> ContentStatus {
        let indexing = self.indexing;
        ContentStatus {
            state: indexing.state,
            indexed_files: indexing.indexed_files,
            roots: indexing.roots.into_iter().map(PathBuf::from).collect(),
            counts_by_kind: indexing.counts_by_kind,
            failed: indexing
                .failed_paths
                .into_iter()
                .map(|(path, why)| (PathBuf::from(path), why))
                .collect(),
            runs: indexing.runs.into_iter().map(WireRun::into_run).collect(),
            queued: indexing
                .queued
                .into_iter()
                .map(|roots| roots.into_iter().map(PathBuf::from).collect())
                .collect(),
            requests: indexing
                .requests
                .into_iter()
                .filter_map(WireRequest::into_request)
                .collect(),
            instance: indexing.instance,
            model: self.backend.map(|backend| backend.model_id),
            gpu_resident: self.gpu.map(|gpu| gpu.gpu_resident),
        }
    }
}

#[derive(Deserialize)]
struct WireIndexing {
    state: String,
    indexed_files: u64,
    #[serde(default)]
    roots: Vec<String>,
    #[serde(default)]
    counts_by_kind: BTreeMap<String, u64>,
    #[serde(default)]
    failed_paths: BTreeMap<String, String>,
    #[serde(default)]
    runs: Vec<WireRun>,
    #[serde(default)]
    queued: Vec<Vec<String>>,
    #[serde(default)]
    requests: Vec<WireRequest>,
    #[serde(default)]
    instance: String,
}

#[derive(Deserialize)]
struct WireRun {
    #[serde(default)]
    roots: Vec<String>,
    #[serde(default)]
    scanning: bool,
    #[serde(default)]
    total_files: u64,
    #[serde(default)]
    total_bytes: u64,
    #[serde(default)]
    done_files: u64,
    #[serde(default)]
    done_bytes: u64,
}

impl WireRun {
    fn into_run(self) -> IndexRun {
        IndexRun {
            roots: self.roots.into_iter().map(PathBuf::from).collect(),
            scanning: self.scanning,
            total_files: self.total_files,
            total_bytes: self.total_bytes,
            done_files: self.done_files,
            done_bytes: self.done_bytes,
        }
    }
}

#[derive(Deserialize)]
struct WireRequest {
    request: u64,
    state: String,
    #[serde(flatten)]
    run: WireRun,
    #[serde(default)]
    error: Option<String>,
}

impl WireRequest {
    /// The request, unless it is in a state Strata doesn't know.
    fn into_request(self) -> Option<IndexRequest> {
        Some(IndexRequest {
            id: self.request,
            state: RequestState::parse(&self.state)?,
            run: self.run.into_run(),
            error: self.error,
        })
    }
}

#[derive(Deserialize)]
struct WireGpu {
    gpu_resident: bool,
}

#[derive(Deserialize)]
struct WireBackend {
    model_id: String,
}

#[derive(Deserialize)]
struct EstimateReply {
    #[serde(default)]
    roots: Vec<PathBuf>,
    #[serde(default)]
    total_files: u64,
    #[serde(default)]
    total_bytes: u64,
    pending_files: Option<u64>,
    pending_bytes: Option<u64>,
}

impl EstimateReply {
    /// A daemon too old to say what is pending has it all pending.
    fn into_estimate(self) -> ContentEstimate {
        ContentEstimate {
            roots: self.roots,
            total_files: self.total_files,
            total_bytes: self.total_bytes,
            pending_files: self.pending_files.unwrap_or(self.total_files),
            pending_bytes: self.pending_bytes.unwrap_or(self.total_bytes),
        }
    }
}

#[derive(Deserialize)]
struct IndexedReply {
    #[serde(default)]
    state: Option<String>,
}

#[derive(Deserialize)]
struct IndexReply {
    request: Option<u64>,
    state: String,
    #[serde(default)]
    roots: Vec<PathBuf>,
    #[serde(default)]
    why: Vec<String>,
    pending_files: Option<u64>,
    pending_bytes: Option<u64>,
}

impl IndexReply {
    fn into_asked(self) -> Result<Asked, ContentError> {
        let unexpected = || ContentError::Failed(format!("unexpected reply: {}", self.state));
        if self.state == "needs_consent" {
            return Ok(Asked::Consent(Consent {
                why: self
                    .why
                    .iter()
                    .filter_map(|why| Caution::parse(why))
                    .collect(),
                roots: self.roots,
                pending_files: self.pending_files.unwrap_or_default(),
                pending_bytes: self.pending_bytes.unwrap_or_default(),
            }));
        }
        let (Some(id), Some(state)) = (self.request, RequestState::parse(&self.state)) else {
            return Err(unexpected());
        };
        Ok(Asked::Request(Requested {
            id,
            state,
            roots: self.roots,
            pending_files: self.pending_files,
        }))
    }
}

#[derive(Deserialize)]
struct SearchReply {
    #[serde(default)]
    hits: Vec<WireHit>,
}

#[derive(Deserialize)]
struct WireHit {
    path: String,
    kind: String,
    score: f32,
    page: Option<u32>,
    time_range: Option<Vec<f64>>,
    snippet: Option<String>,
}

impl WireHit {
    fn into_hit(self) -> ContentHit {
        let page = self.page.filter(|&page| page > 0).map(ContentPlace::Page);
        let time = self
            .time_range
            .and_then(|range| range.first().copied())
            .filter(|start| start.is_finite() && *start >= 0.0)
            .map(|start| ContentPlace::Time(Duration::from_secs_f64(start)));
        let snippet = self
            .snippet
            .map(|marked| parse_snippet(&marked))
            .filter(|snippet| !snippet.text.is_empty());
        ContentHit {
            path: PathBuf::from(self.path),
            kind: self.kind,
            score: self.score,
            place: page.or(time),
            snippet,
        }
    }
}
