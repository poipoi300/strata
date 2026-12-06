// SPDX-License-Identifier: MIT

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixListener,
    thread,
    time::Duration,
};

use serde_json::{Value, json};

use super::{
    Asked, Caution, Consent, ContentError, ContentEstimate, ContentIndex, ContentMode,
    ContentPlace, IndexRequest, IndexRun, Indexed, Removed, RequestState, Requested, Snippet,
    parse_snippet,
};

/// A daemon on `socket` that answers `replies` in turn, returning each request it read.
fn daemon(socket: &std::path::Path, replies: Vec<Value>) -> thread::JoinHandle<Vec<Value>> {
    let listener = UnixListener::bind(socket).expect("bind the fake daemon");
    thread::spawn(move || {
        let mut heard = Vec::new();
        for reply in replies {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut line = String::new();
            BufReader::new(stream.try_clone().expect("clone"))
                .read_line(&mut line)
                .expect("read the request");
            heard.push(serde_json::from_str(&line).expect("a JSON request"));
            writeln!(stream, "{reply}").expect("reply");
        }
        heard
    })
}

#[test]
fn a_missing_daemon_is_offline() {
    let dir = tempfile::tempdir().expect("tempdir");
    let index = ContentIndex::at(dir.path().join("absent.sock"));
    assert!(matches!(index.status(), Err(ContentError::Offline(_))));
    assert!(matches!(
        index.search("fox", ContentMode::Exact, 20, None),
        Err(ContentError::Offline(_))
    ));
    assert_eq!(
        index.search("  ", ContentMode::Hybrid, 20, None),
        Ok(Vec::new())
    );
}

#[test]
fn a_daemon_that_never_answers_fails_and_is_not_offline() {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("media-index.sock");
    let listener = UnixListener::bind(&socket).expect("bind the fake daemon");
    let served = thread::spawn(move || {
        // Closes the first connection without a reply, and keeps the second one silent.
        drop(listener.accept().expect("accept"));
        let (silent, _) = listener.accept().expect("accept");
        thread::sleep(Duration::from_secs(2));
        drop(silent);
    });
    let index = ContentIndex::at(&socket);
    for _ in 0..2 {
        assert!(matches!(
            index.search("fox", ContentMode::Exact, 20, None),
            Err(ContentError::Failed(_))
        ));
    }
    served.join().expect("the daemon");
}

#[test]
fn status_and_searches_speak_protocol_v1() {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("media-index.sock");
    let served = daemon(
        &socket,
        vec![
            json!({"protocol_version": 1, "ok": true,
                "indexing": {"state": "idle", "indexed_files": 42, "roots": ["/srv/vault"]}}),
            json!({"protocol_version": 1, "ok": true, "mode": "fts", "hits": [
                {"path": "/srv/vault/report.pdf", "kind": "pdf", "score": 0.9, "page": 4,
                    "box": null, "time_range": null,
                    "snippet": "\u{2026}the <mark>quarterly</mark>\n  figures"},
                {"path": "/srv/vault/talk.mp3", "kind": "audio", "score": 0.5, "page": null,
                    "time_range": [85.5, 115.5], "snippet": null},
                {"path": "/srv/vault/cover.png", "kind": "image", "score": 0.4}
            ]}),
            json!({"protocol_version": 1, "ok": false,
                "error": {"code": "invalid_request", "message": "bad mode"}}),
        ],
    );
    let index = ContentIndex::at(&socket);

    let status = index.status().expect("status");
    assert_eq!(
        (status.state.as_str(), status.indexed_files, status.roots),
        ("idle", 42, vec!["/srv/vault".into()])
    );

    let hits = index
        .search(" quarterly ", ContentMode::Exact, 500, None)
        .expect("hits");
    let places: Vec<_> = hits.iter().map(|hit| hit.place).collect();
    assert_eq!(
        places,
        [
            Some(ContentPlace::Page(4)),
            Some(ContentPlace::Time(Duration::from_secs_f64(85.5))),
            None,
        ]
    );
    let snippet = hits[0].snippet.as_ref().expect("a snippet");
    assert_eq!(snippet.text, "\u{2026}the quarterly figures");
    assert_eq!(&snippet.text[snippet.marks[0].clone()], "quarterly");
    assert_eq!(hits[2].kind, "image");

    assert_eq!(
        index.search("fox", ContentMode::Hybrid, 0, None),
        Err(ContentError::Failed("invalid_request: bad mode".to_owned()))
    );

    let heard = served.join().expect("the daemon");
    assert_eq!(heard[0], json!({"cmd": "status"}));
    assert_eq!(
        heard[1],
        json!({"cmd": "search", "query": "quarterly", "mode": "fts", "limit": 200})
    );
    assert_eq!(
        heard[2],
        json!({"cmd": "search", "query": "fox", "mode": "hybrid", "limit": 1})
    );
}

#[test]
fn folders_index_with_progress_and_searches_keep_to_a_folder() {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("media-index.sock");
    let ok = |body: Value| {
        let mut reply = json!({"protocol_version": 1, "ok": true});
        let fields = body.as_object().expect("a reply body").clone();
        reply.as_object_mut().expect("a reply").extend(fields);
        reply
    };
    let served = daemon(
        &socket,
        vec![
            ok(
                json!({"roots": ["/srv/vault"], "counts": {"pdf": 2}, "total_files": 2,
                "total_bytes": 900, "pending_files": 1, "pending_bytes": 400,
                "estimated_seconds": 0.5}),
            ),
            // A daemon too old to say what is pending.
            ok(json!({"counts": {"pdf": 2}, "total_files": 2, "total_bytes": 900})),
            ok(json!({"state": "idle", "indexed": 1, "remaining": 0})),
            ok(json!({
                "indexing": {"state": "running", "indexed_files": 7, "roots": ["/srv/vault"],
                    "counts_by_kind": {"pdf": 5, "audio": 2},
                    "failed_paths": {"/srv/vault/broken.pdf": "not a PDF"},
                    "runs": [{"roots": ["/srv/vault"], "state": "running", "total_files": 4,
                        "total_bytes": 4000, "done_files": 1, "done_bytes": 250}]},
                "gpu": {"gpu_resident": true},
                "backend": {"model_id": "Qwen3-VL-Embedding-2B"}})),
            ok(json!({"mode": "fts", "hits": []})),
            ok(json!({"state": "paused"})),
            ok(json!({"root_path": "/srv/vault"})),
            json!({"protocol_version": 1, "ok": false,
                "error": {"code": "busy", "message": "a request covers /srv/vault"}}),
            json!({"protocol_version": 1, "ok": false,
                "error": {"code": "invalid_request", "message": "not a folder"}}),
        ],
    );
    let index = ContentIndex::at(&socket);
    let vault = std::path::Path::new("/srv/vault");

    let pending = ContentEstimate {
        roots: vec![vault.into()],
        total_files: 2,
        total_bytes: 900,
        pending_files: 1,
        pending_bytes: 400,
    };
    assert_eq!(index.estimate(vault), Ok(pending.clone()));
    // A daemon too old to say what is pending, or what it resolved.
    let all = ContentEstimate {
        roots: Vec::new(),
        pending_files: 2,
        pending_bytes: 900,
        ..pending
    };
    assert_eq!(index.estimate(vault), Ok(all));
    assert_eq!(index.index(vault), Ok(Indexed::Done));
    let status = index.status().expect("status");
    assert_eq!(
        status.runs,
        [IndexRun {
            roots: vec![vault.into()],
            total_files: 4,
            total_bytes: 4000,
            done_files: 1,
            done_bytes: 250,
            ..IndexRun::default()
        }]
    );
    assert_eq!(
        (status.counts_by_kind.get("pdf"), status.failed.len()),
        (Some(&5), 1)
    );
    assert_eq!(
        (status.model.as_deref(), status.gpu_resident),
        (Some("Qwen3-VL-Embedding-2B"), Some(true))
    );
    assert_eq!(
        index.search("fox", ContentMode::Exact, 20, Some(vault)),
        Ok(Vec::new())
    );
    assert_eq!(index.pause(), Ok(()));
    assert_eq!(index.remove_folder(vault), Ok(Removed::Done));
    // A request covers the folder: kept, which is no failure.
    assert_eq!(index.remove_folder(vault), Ok(Removed::Busy));
    assert!(matches!(
        index.remove_folder(vault),
        Err(ContentError::Failed(detail)) if detail.contains("not a folder")
    ));

    let heard = served.join().expect("the daemon");
    let folder = json!(["/srv/vault"]);
    // No `excludes`: the daemon keeps a registered folder's own, and a folder inside one
    // inherits them.
    assert_eq!(heard[0], json!({"cmd": "estimate", "roots": folder}));
    assert_eq!(heard[2], json!({"cmd": "index_folders", "roots": folder}));
    assert_eq!(
        heard[4],
        json!({"cmd": "search", "query": "fox", "mode": "fts", "limit": 20, "roots": folder})
    );
    assert_eq!(heard[5], json!({"cmd": "pause"}));
    assert_eq!(
        heard[6],
        json!({"cmd": "remove_root", "root": "/srv/vault"})
    );
}

#[test]
fn a_paused_daemon_keeps_the_request_and_lists_it_as_queued() {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("media-index.sock");
    let served = daemon(
        &socket,
        vec![
            json!({"protocol_version": 1, "ok": true, "state": "paused"}),
            json!({"protocol_version": 1, "ok": true, "indexing": {"state": "paused",
                "indexed_files": 0, "queued": [["/srv/vault", "/srv/notes"]],
                "runs": [{"roots": ["/srv/music"], "state": "running", "scanning": true,
                    "total_files": 0, "total_bytes": 0, "done_files": 0, "done_bytes": 0}]}}),
        ],
    );
    let index = ContentIndex::at(&socket);
    let vault = std::path::Path::new("/srv/vault");
    assert_eq!(index.index(vault), Ok(Indexed::Paused));
    let status = index.status().expect("status");
    assert_eq!(
        status.queued,
        [vec![vault.to_path_buf(), "/srv/notes".into()]]
    );
    assert_eq!(
        status.runs,
        [IndexRun {
            roots: vec!["/srv/music".into()],
            scanning: true,
            ..IndexRun::default()
        }]
    );
    served.join().expect("the daemon");
}

#[test]
fn folders_index_by_request_with_progress_and_searches_keep_to_a_folder() {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("media-index.sock");
    let ok = |body: Value| {
        let mut reply = json!({"protocol_version": 1, "ok": true});
        let fields = body.as_object().expect("a reply body").clone();
        reply.as_object_mut().expect("a reply").extend(fields);
        reply
    };
    let served = daemon(
        &socket,
        vec![
            ok(
                json!({"state": "needs_consent", "why": ["home", "later", "size"],
                "roots": ["/srv/vault"], "pending_files": 3, "pending_bytes": 4000}),
            ),
            ok(
                json!({"request": 7, "state": "waiting", "roots": ["/srv/vault"],
                "joined": false, "pending_files": 3, "pending_bytes": 4000}),
            ),
            ok(json!({"request": 7, "state": "paused", "roots": ["/srv/vault"], "joined": true})),
            ok(json!({
                "indexing": {"state": "running", "indexed_files": 7, "roots": ["/srv/vault"],
                    "counts_by_kind": {"pdf": 5, "audio": 2},
                    "failed_paths": {"/srv/vault/broken.pdf": "not a PDF"},
                    "runs": [{"request": 7, "roots": ["/srv/vault"], "state": "running",
                        "scanning": false, "total_files": 4, "total_bytes": 4000,
                        "done_files": 1, "done_bytes": 250}],
                    "requests": [
                        {"request": 6, "roots": ["/srv/old"], "state": "failed",
                            "scanning": false, "total_files": 0, "total_bytes": 0,
                            "done_files": 0, "done_bytes": 0, "error": "cancelled"},
                        {"request": 7, "roots": ["/srv/vault"], "state": "running",
                            "scanning": false, "total_files": 4, "total_bytes": 4000,
                            "done_files": 1, "done_bytes": 250, "error": null},
                        {"request": 8, "roots": ["/srv/new"], "state": "unheard-of"}],
                    "instance": "3f9c"},
                "gpu": {"gpu_resident": true},
                "backend": {"model_id": "Qwen3-VL-Embedding-2B"}})),
            ok(json!({"mode": "fts", "hits": []})),
            ok(json!({"state": "paused"})),
            ok(json!({"root_path": "/srv/vault"})),
            json!({"protocol_version": 1, "ok": false,
                "error": {"code": "busy", "message": "a request covers /srv/vault"}}),
            json!({"protocol_version": 1, "ok": false,
                "error": {"code": "invalid_request", "message": "not a folder"}}),
        ],
    );
    let index = ContentIndex::at(&socket);
    let vault = std::path::Path::new("/srv/vault");
    let roots = vec![vault.to_path_buf()];

    // A reason Strata doesn't know is left out.
    assert_eq!(
        index.request_index(vault, 3000, None),
        Ok(Asked::Consent(Consent {
            why: vec![Caution::Home, Caution::Size],
            roots: roots.clone(),
            pending_files: 3,
            pending_bytes: 4000,
        }))
    );
    assert_eq!(
        index.request_index(vault, 3000, Some(&roots)),
        Ok(Asked::Request(Requested {
            id: 7,
            state: RequestState::Waiting,
            roots: roots.clone(),
            pending_files: Some(3),
        }))
    );
    assert_eq!(
        index.request_index(vault, 3000, None),
        Ok(Asked::Request(Requested {
            id: 7,
            state: RequestState::Paused,
            roots: roots.clone(),
            pending_files: None,
        }))
    );
    let status = index.status().expect("status");
    let run = IndexRun {
        roots: roots.clone(),
        total_files: 4,
        total_bytes: 4000,
        done_files: 1,
        done_bytes: 250,
        ..IndexRun::default()
    };
    assert_eq!(status.runs, std::slice::from_ref(&run));
    // A request in a state Strata doesn't know is left out.
    assert_eq!(
        status.requests,
        [
            IndexRequest {
                id: 6,
                state: RequestState::Failed,
                run: IndexRun {
                    roots: vec!["/srv/old".into()],
                    ..IndexRun::default()
                },
                error: Some("cancelled".to_owned()),
            },
            IndexRequest {
                id: 7,
                state: RequestState::Running,
                run,
                error: None,
            }
        ]
    );
    assert_eq!(status.instance, "3f9c");
    assert_eq!(
        (status.counts_by_kind.get("pdf"), status.failed.len()),
        (Some(&5), 1)
    );
    assert_eq!(
        (status.model.as_deref(), status.gpu_resident),
        (Some("Qwen3-VL-Embedding-2B"), Some(true))
    );
    assert_eq!(
        index.search("fox", ContentMode::Exact, 20, Some(vault)),
        Ok(Vec::new())
    );
    assert_eq!(index.pause(), Ok(()));
    assert_eq!(index.remove_folder(vault), Ok(Removed::Done));
    // A request covers the folder: kept, which is no failure.
    assert_eq!(index.remove_folder(vault), Ok(Removed::Busy));
    assert!(matches!(
        index.remove_folder(vault),
        Err(ContentError::Failed(detail)) if detail.contains("not a folder")
    ));

    let heard = served.join().expect("the daemon");
    let folder = json!(["/srv/vault"]);
    // No `excludes`: the daemon keeps a registered folder's own, and a folder inside one
    // inherits them. The reply comes at once: the request is followed by its id.
    let asked = json!({"cmd": "index_folders", "roots": folder, "wait": false,
        "confirm": {"above_bytes": 3000}});
    assert_eq!(heard[0], asked);
    let mut confirmed = asked.clone();
    confirmed["confirmed_roots"] = folder.clone();
    assert_eq!(heard[1], confirmed);
    assert_eq!(
        heard[4],
        json!({"cmd": "search", "query": "fox", "mode": "fts", "limit": 20, "roots": folder})
    );
    assert_eq!(heard[5], json!({"cmd": "pause"}));
    assert_eq!(
        heard[6],
        json!({"cmd": "remove_root", "root": "/srv/vault"})
    );
}

#[test]
fn an_older_daemon_lists_no_requests_and_an_odd_answer_fails() {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("media-index.sock");
    let served = daemon(
        &socket,
        vec![
            json!({"protocol_version": 1, "ok": true, "indexing": {"state": "paused",
                "indexed_files": 0, "queued": [["/srv/vault", "/srv/notes"]],
                "runs": [{"roots": ["/srv/music"], "state": "running", "scanning": true,
                    "total_files": 0, "total_bytes": 0, "done_files": 0, "done_bytes": 0}]}}),
            // What a daemon that waits for the folder to be indexed answers.
            json!({"protocol_version": 1, "ok": true, "state": "idle", "indexed": 2}),
        ],
    );
    let index = ContentIndex::at(&socket);
    let vault = std::path::Path::new("/srv/vault");
    let status = index.status().expect("status");
    assert_eq!(
        status.queued,
        [vec![vault.to_path_buf(), "/srv/notes".into()]]
    );
    assert_eq!(
        status.runs,
        [IndexRun {
            roots: vec!["/srv/music".into()],
            scanning: true,
            ..IndexRun::default()
        }]
    );
    assert_eq!(
        (status.requests, status.instance),
        (Vec::new(), String::new())
    );
    assert!(matches!(
        index.request_index(vault, 0, None),
        Err(ContentError::Failed(detail)) if detail.contains("unexpected reply")
    ));
    served.join().expect("the daemon");
}

#[test]
fn a_folder_that_is_not_utf8_is_never_sent() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

    let dir = tempfile::tempdir().expect("tempdir");
    // Nothing listens: a request that went out would be offline.
    let index = ContentIndex::at(dir.path().join("absent.sock"));
    let folder = Path::new(OsStr::from_bytes(b"/srv/caf\xe9"));
    let failed = |result: Result<(), ContentError>| matches!(result, Err(ContentError::Failed(_)));
    assert!(failed(index.estimate(folder).map(drop)));
    assert!(failed(index.index(folder).map(drop)));
    assert!(failed(index.request_index(folder, 0, None).map(drop)));
    assert!(failed(
        index
            .request_index(Path::new("/srv"), 0, Some(&[folder.to_path_buf()]))
            .map(drop)
    ));
    assert!(failed(index.remove_folder(folder).map(drop)));
    assert!(failed(
        index
            .search("fox", ContentMode::Exact, 20, Some(folder))
            .map(drop)
    ));
}

#[test]
fn snippets_lose_their_tags_and_keep_marked_ranges() {
    let cases: [(&str, &str, &[&str]); 6] = [
        ("plain  text\n", "plain text", &[]),
        (
            "<mark>Invoices</mark> are due",
            "Invoices are due",
            &["Invoices"],
        ),
        (
            "a <mark>b</mark> and <mark> c </mark>!",
            "a b and c !",
            &["b", "c"],
        ),
        (
            "list<Drawable> <mark>blue</mark>_line",
            "list<Drawable> blue_line",
            &["blue"],
        ),
        ("<mark>unclosed tail", "unclosed tail", &["unclosed tail"]),
        ("<mark></mark>empty", "empty", &[]),
    ];
    for (marked, text, words) in cases {
        let Snippet { text: got, marks } = parse_snippet(marked);
        assert_eq!(got, text, "{marked}");
        let marked_words: Vec<&str> = marks.iter().map(|range| &got[range.clone()]).collect();
        assert_eq!(marked_words, words, "{marked}");
    }
}
