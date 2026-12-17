// SPDX-License-Identifier: MIT

use std::{fs, os::unix::fs::symlink};

use super::*;

#[test]
fn a_passage_stays_with_the_file_the_daemon_searched() {
    let fixture = tempfile::tempdir().unwrap();
    let original = fixture.path().join("original");
    let replacement = fixture.path().join("replacement");
    let alias = fixture.path().join("alias");
    for folder in [&original, &replacement] {
        fs::create_dir(folder).unwrap();
        fs::write(
            folder.join("notes.txt"),
            folder.as_os_str().as_encoded_bytes(),
        )
        .unwrap();
    }
    symlink(&original, &alias).unwrap();
    let request = Request {
        edit: 0,
        text: "notes".to_owned(),
        listed: alias.clone(),
        root: original.clone(),
    };
    let hit = ContentHit {
        path: original.join("notes.txt"),
        kind: "text".to_owned(),
        score: 0.8,
        place: None,
        snippet: Some(strata_fs::services::content_search::parse_snippet(
            "Original passage",
        )),
    };
    let matching = ranked(vec![hit.clone()], &request);
    assert_eq!(matching.files[0].0.path, alias.join("notes.txt"));

    fs::remove_file(&alias).unwrap();
    symlink(&replacement, &alias).unwrap();
    assert!(ranked(vec![hit], &request).files.is_empty());
}
