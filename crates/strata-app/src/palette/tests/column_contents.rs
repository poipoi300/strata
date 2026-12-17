// SPDX-License-Identifier: MIT

use serde_json::{Value, json};
use strata_fs::services::content_search::IndexRun;

use super::*;

#[test]
fn ctrl_f_contents_filters_its_column_by_score_and_keeps_tab_navigation() {
    let runtime = tempfile::tempdir().unwrap();
    let env = [("XDG_RUNTIME_DIR", runtime.path().as_os_str())];
    crate::test_support::hosted_with_env(
        (
            "palette::tests::column_contents",
            "ctrl_f_contents_filters_its_column_by_score_and_keeps_tab_navigation",
        ),
        &env,
        |mut h| {
            let folder = ready(&mut h);
            let outside = tempfile::tempdir().unwrap();
            std::fs::write(outside.path().join("outside.txt"), "Synthetic note").unwrap();
            std::os::unix::fs::symlink(outside.path(), folder.path().join("linked")).unwrap();
            let root = resolved(&folder);
            let socket = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap())
                .join("media-index.sock");
            let spec = Spec::new();
            let large = crate::palette::indexing::LARGE + 1;
            spec.with(|d| d.left.insert(root.clone(), (2, large)));
            let served = root.clone();
            let progress_source = spec.clone();
            let daemon = spec.serve(&socket, move |_| {
                let progressed = progress_source.with(|d| d.jobs.iter().any(|job| job.done.0 > 0));
                search_reply(&served, progressed)
            });

            press(&mut h, Key::Text("f".into()), ctrl());
            type_q(&mut h, "readme");
            assert!(h.run_until(PATIENCE, |h| names(h) == ["readme.md"]));
            assert!(asks(&daemon).is_empty());
            press(&mut h, Key::Command('f'), ctrl_shift());
            assert!(h.run_until(PATIENCE, |h| {
                node_name(h, "filter-content-consent").is_some()
            }));
            assert_eq!(asks(&daemon), [ask_for(folder.path(), None)]);
            assert!(jobs(&spec).is_empty());
            assert!(h.run_until(PATIENCE, |_| !daemon.heard("search").is_empty()));
            assert!(daemon.heard("search").iter().all(|q| {
                q["roots"] == json!([root]) && q["query"] == "readme" && q["mode"] == "semantic"
            }));
            assert!(h.run_until(PATIENCE, |h| names(h) == ["todo.txt", "readme.md"]));

            tab_from_field(&mut h);
            press(&mut h, Key::Home, Mods::default());
            assert_eq!(
                node_name(&h, "filter-content-passage").as_deref(),
                Some("The best passage")
            );

            press(&mut h, Key::Tab, view::shift());
            press(&mut h, Key::Tab, view::shift());
            assert_eq!(focused(&mut h).as_deref(), Some("filter-content-consent"));
            press(&mut h, Key::Enter, Mods::default());
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            assert_eq!(
                asks(&daemon).last(),
                Some(&ask_for(folder.path(), Some(&root)))
            );
            spec.with(|d| d.progress(1, (1, 400), (2, 900)));
            let progress = crate::palette::indexing::progress(&IndexRun {
                total_files: 2,
                total_bytes: 900,
                done_files: 1,
                done_bytes: 400,
                ..IndexRun::default()
            });
            assert!(h.run_until(PATIENCE, |h| {
                node_name(h, "filter-content-index").is_some_and(|name| name.contains(&progress))
                    && names(h) == ["readme.md", "todo.txt"]
                    && node_name(h, "filter-content-passage").as_deref()
                        == Some("Updated best passage")
            }));

            tab_from_field(&mut h);
            press(&mut h, Key::Up, Mods::default());
            assert_eq!(
                node_name(&h, "filter-content-passage").as_deref(),
                Some("Another file")
            );

            press(&mut h, Key::Tab, view::shift());
            press(&mut h, Key::Command('f'), ctrl_shift());
            assert!(h.run_until(PATIENCE, |h| names(h) == ["readme.md"]));
            assert!(node_name(&h, "filter-content-passage").is_none());
        },
    );
}

#[test]
fn renaming_a_content_hit_removes_the_stale_row() {
    let runtime = tempfile::tempdir().unwrap();
    let env = [("XDG_RUNTIME_DIR", runtime.path().as_os_str())];
    crate::test_support::hosted_with_env(
        (
            "palette::tests::column_contents",
            "renaming_a_content_hit_removes_the_stale_row",
        ),
        &env,
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let socket = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap())
                .join("media-index.sock");
            let _daemon = Spec::new().serve(&socket, move |_| search_reply(&root, false));

            press(&mut h, Key::Text("f".into()), ctrl());
            press(&mut h, Key::Command('f'), ctrl_shift());
            type_q(&mut h, "quarterly");
            assert!(h.run_until(PATIENCE, |h| names(h) == ["todo.txt", "readme.md"]));

            let entry = crate::filter::targets::displayed_at(h.app(), 0)
                .unwrap()
                .remove(0);
            h.runtime().update(move |app, _| {
                crate::rename::start_typed_rename(app, 0, entry, "updated.txt".into());
            });
            assert!(h.run_until(PATIENCE, |h| {
                folder.path().join("updated.txt").is_file() && names(h) == ["readme.md"]
            }));
        },
    );
}

fn tab_from_field(h: &mut Offscreen) {
    let field = focused(h);
    assert!(crate::filter::column_field_has_focus(h.app(), field.as_deref()).is_some());
    press(h, Key::Tab, Mods::default());
    assert_eq!(focused(h).as_deref(), Some(crate::columns::VIEW));
}

fn search_reply(root: &str, progressed: bool) -> Value {
    let (score, passage) = if progressed {
        (0.4, "Updated <mark>best</mark> passage")
    } else {
        (0.9, "The <mark>best</mark> passage")
    };
    json!({
        "mode": "semantic",
        "hits": [
            {"path": format!("{root}/linked/outside.txt"), "kind": "text", "score": 0.98, "snippet": "Outside the indexed folder"},
            {"path": format!("{root}/readme.md"), "kind": "text", "score": 0.6},
            {"path": format!("{root}/todo.txt"), "kind": "text", "score": 0.3, "snippet": "Lower passage"},
            {"path": format!("{root}/readme.md"), "kind": "text", "score": 0.5, "snippet": "Another file"},
            {"path": format!("{root}/todo.txt"), "kind": "text", "score": score, "snippet": passage}
        ]
    })
}

fn names(h: &Offscreen) -> Vec<String> {
    crate::filter::targets::displayed_at(h.app(), 0)
        .unwrap_or_default()
        .into_iter()
        .map(|entry| entry.display_name)
        .collect()
}

fn node_name(h: &Offscreen, key: &str) -> Option<String> {
    view::all(&h.tree(), &|node| node["key"] == key)
        .first()
        .map(|node| view::text(node, "name"))
}
