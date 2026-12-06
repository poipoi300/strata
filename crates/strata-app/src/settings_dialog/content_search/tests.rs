// SPDX-License-Identifier: MIT

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    sync::mpsc,
    thread,
    time::Duration,
};

use strata_fs::services::content_search::{ContentIndex, ContentStatus};

use crate::{
    host::offscreen::Offscreen,
    test_support::{PATIENCE, hosted},
};

const MODULE: &str = "settings_dialog::content_search::tests";

/// Answers `stream`'s status request: `files` indexed.
fn answer(stream: &mut UnixStream, files: u64) {
    let mut line = String::new();
    BufReader::new(stream.try_clone().unwrap())
        .read_line(&mut line)
        .unwrap();
    let reply = serde_json::json!({"protocol_version": 1, "ok": true,
        "indexing": {"state": "idle", "indexed_files": files, "roots": []}});
    writeln!(stream, "{reply}").unwrap();
}

fn status_of(files: u64) -> String {
    let status = ContentStatus {
        state: "idle".to_owned(),
        indexed_files: files,
        ..ContentStatus::default()
    };
    crate::palette::content_status_line(&Ok(status))
}

fn shown(h: &Offscreen) -> Option<String> {
    h.app().settings_dialog.content_search.status.clone()
}

#[test]
fn a_late_status_from_an_earlier_opening_never_shows() {
    hosted(
        MODULE,
        "a_late_status_from_an_earlier_opening_never_shows",
        run,
    );
}
fn run(mut h: Offscreen) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("media-index.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let (first_asked, first_waits) = mpsc::channel();
    let (latest_shown, latest_waits) = mpsc::channel::<()>();
    // The first opening's question is answered only after the second's answer shows.
    let daemon = thread::spawn(move || {
        let (mut first, _) = listener.accept().unwrap();
        first_asked.send(()).unwrap();
        let (mut second, _) = listener.accept().unwrap();
        answer(&mut second, 2);
        latest_waits.recv().unwrap();
        answer(&mut first, 1);
    });
    h.runtime().update(move |a, _| {
        a.settings_dialog.content_search.index = ContentIndex::at(socket);
        super::on_open(a);
    });
    assert!(h.run_until(PATIENCE, |_| first_waits.try_recv().is_ok()));
    h.runtime().update(|a, _| super::on_open(a));
    assert!(h.run_until(PATIENCE, |h| shown(h) == Some(status_of(2))));
    latest_shown.send(()).unwrap();
    daemon.join().unwrap();
    assert!(!h.run_until(Duration::from_secs(1), |h| shown(h) != Some(status_of(2))));
}
