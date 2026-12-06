// SPDX-License-Identifier: MIT

use rune::{Key, Mods, Tx};
use strata_components::{
    search_palette::{Hint, PaletteItem, RowKind},
    thumbnails::State,
};
use strata_core::{i18n::tr, model::Location};
use strata_kit::icons::IconName;

use crate::{
    App,
    commands::{Holds, Situation},
    host::offscreen::Offscreen,
    shell,
    test_support::{
        PATIENCE, fixture,
        view::{self, hosted_in, idle, press},
    },
};

const MODULE: &str = "palette::tests";

fn ctrl() -> Mods {
    Mods {
        ctrl: true,
        ..Default::default()
    }
}
fn ctrl_shift() -> Mods {
    let mut m = ctrl();
    m.cmd = true;
    m.shift = true;
    m
}
fn ready(h: &mut Offscreen) -> tempfile::TempDir {
    let home = crate::launch::home_directory();
    for name in ["nav-alpha", "nav-beta", "nav-gamma"] {
        std::fs::create_dir_all(home.join(name)).unwrap();
    }
    let folder = fixture();
    h.app().open(Location::local(folder.path()));
    assert!(h.run_until(PATIENCE, |h| h.app().columns.listed(0)));
    folder
}
fn open_k(h: &mut Offscreen) {
    press(h, Key::Text("k".into()), ctrl());
    assert!(h.app().palette.state.is_open());
}
fn close_k(h: &mut Offscreen) {
    press(h, Key::Escape, Mods::default());
    assert!(h.run_until(PATIENCE, |h| !h.app().palette.state.is_open()));
    idle(h);
}
fn type_q(h: &mut Offscreen, text: &str) {
    for ch in text.chars() {
        press(h, Key::Text(ch.to_string()), Mods::default());
    }
}
fn settle(h: &mut Offscreen, count: Option<usize>) {
    assert!(h.run_until(PATIENCE, |h| {
        let s = &h.app().palette.state;
        !s.busy() && count.is_none_or(|n| s.items().len() == n)
    }));
    idle(h);
}
fn searched(h: &mut Offscreen, q: &str, n: usize) {
    open_k(h);
    type_q(h, q);
    settle(h, Some(n));
}
fn query(h: &mut Offscreen, q: &str) {
    open_k(h);
    type_q(h, q);
    settle(h, None);
}
fn set_thumbs(h: &mut Offscreen, on: bool) {
    h.runtime().update(move |a, _| {
        shell::saved(a).change(|s| s.show_thumbnails = on);
        let _ = a.window.thumbnails_mut().set_enabled(on);
    });
    idle(h);
}
fn wait_ready(h: &mut Offscreen, k: strata_components::contract::ThumbKey) {
    assert!(h.run_until(PATIENCE, |h| matches!(
        shell::thumbnails(h.app()).state(k),
        State::Ready { .. }
    )));
}
fn focused(h: &mut Offscreen) -> Option<String> {
    let mut out = None;
    h.runtime()
        .update(|_: &mut App, tx: &mut Tx| out = tx.focused().map(str::to_owned));
    idle(h);
    out
}
fn holds(h: &mut Offscreen) -> Option<Holds> {
    let mut out = None;
    h.runtime()
        .update(|a: &mut App, tx: &mut Tx| out = Situation::of(a, tx).holds());
    out
}
fn middle(h: &Offscreen, key: &str) -> (f32, f32) {
    let [x, y, w, ht] = h
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .unwrap()
        .visible;
    (x + w / 2.0, y + ht / 2.0)
}
fn rclick(h: &mut Offscreen, key: &str) {
    let (x, y) = middle(h, key);
    h.runtime().pointer_move(x, y);
    h.runtime().secondary_down(x, y);
    h.turn();
    h.runtime().secondary_up(x, y);
    idle(h);
}
fn test_png() -> Vec<u8> {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(32, 24, image::Rgba([210, 120, 40, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    png
}
fn seed_thumb(path: &std::path::Path, png: &[u8]) {
    use std::os::unix::fs::MetadataExt;
    let mtime = std::fs::metadata(path).unwrap().mtime();
    let (p, b) = (path.to_path_buf(), png.to_vec());
    std::thread::spawn(move || strata_fs::adapters::thumbnail_cache::store(&p, mtime, &b))
        .join()
        .unwrap();
}
fn has_thumb(h: &Offscreen, idx: usize) -> bool {
    let needle = format!("/palette-option-{idx}/");
    h.elements().iter().any(|e| {
        !e.exiting
            && e.key.as_deref() == Some(strata_components::thumbnails::THUMB)
            && e.path.contains(&needle)
    })
}
fn has_label(h: &Offscreen, name: &str) -> bool {
    h.app()
        .palette
        .state
        .items()
        .iter()
        .any(|i| i.label == name)
}

#[test]
fn palette_lifecycle_focus_menus_reveal_and_jump() {
    hosted_in(
        MODULE,
        "columns",
        "palette_lifecycle_focus_menus_reveal_and_jump",
        |mut h| {
            let folder = ready(&mut h);

            // 1. Ctrl+K search, Enter hint, right-click menu guards, Alt+Enter reveal.
            searched(&mut h, "nav-", 3);
            let hints = &h.app().palette.state.mode().unwrap().hints;
            let enter = hints
                .iter()
                .find(|x| x.icon == Some(IconName::Enter))
                .cloned();
            assert_eq!(enter, Some(Hint::icon(IconName::Enter, tr("open"))));
            assert_eq!(holds(&mut h), Some(Holds::Modal { field: true }));
            assert_eq!(focused(&mut h).as_deref(), Some("palette-field"));

            let second = h.app().palette.state.items()[1].id.clone();
            rclick(&mut h, "palette-option-1");
            assert!(h.app().palette.menu.is_open());
            assert_eq!(holds(&mut h), Some(Holds::Modal { field: false }));
            press(&mut h, Key::Text("k".into()), ctrl());
            press(&mut h, Key::Command('k'), ctrl_shift());
            assert!(h.app().palette.menu.is_open());
            press(&mut h, Key::Escape, Mods::default());
            assert!(!h.app().palette.menu.is_open());
            assert_eq!(focused(&mut h).as_deref(), Some("palette-field"));

            let target = std::path::Path::new(&second)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let alt = Mods {
                alt: true,
                ..Default::default()
            };
            press(&mut h, Key::Enter, alt);
            let home = Location::local(crate::launch::home_directory());
            assert!(h.run_until(PATIENCE, |h| {
                !h.app().palette.state.is_open()
                    && h.app()
                        .browser()
                        .active_depth()
                        .and_then(|d| h.app().browser().location_at(d))
                        == Some(home.clone())
                    && view::browser_holds(h).0 == [target.as_str()]
            }));

            // 2. Focus restoration from Ctrl+L location edit and from persistent sidebar.
            press(&mut h, Key::Text("l".into()), ctrl());
            assert!(h.app().location.is_editing());
            open_k(&mut h);
            assert!(!h.app().location.state().editing());
            close_k(&mut h);
            assert_eq!(focused(&mut h).as_deref(), Some(crate::columns::VIEW));

            assert!(h.run_until(PATIENCE, |h| {
                h.elements()
                    .iter()
                    .any(|e| !e.exiting && e.key.as_deref() == Some("sidebar-place-home"))
            }));
            h.runtime()
                .update(|_, tx| tx.focus("sidebar-place-home", true));
            idle(&mut h);
            open_k(&mut h);
            close_k(&mut h);
            assert_eq!(focused(&mut h).as_deref(), Some("sidebar-place-home"));

            // 3. Context menu blocks Ctrl+Shift+K; closing restores it.
            h.app().open(Location::local(folder.path()));
            assert!(h.run_until(PATIENCE, |h| h.app().columns.listed(0)
                && h.app().browser().location_at(0) == Some(Location::local(folder.path()))));
            let readme = shell::id_of(h.app(), &Location::local(folder.path().join("readme.md")));
            rclick(
                &mut h,
                &strata_components::collection::element::row_key(readme),
            );
            assert_eq!(holds(&mut h), Some(Holds::Menu));
            press(&mut h, Key::Command('k'), ctrl_shift());
            assert!(!h.app().palette.state.is_open());
            press(&mut h, Key::Escape, Mods::default());

            // 4. Ctrl+Shift+K lists visited folders, toggles via Ctrl+K, and jumps on Enter.
            let docs = folder.path().join("documents");
            h.app().open(Location::local(&docs));
            assert!(h.run_until(PATIENCE, |h| h.app().columns.listed(0)
                && h.app().browser().location_at(0) == Some(Location::local(&docs))));
            idle(&mut h);
            press(&mut h, Key::Command('k'), ctrl_shift());
            assert!(super::jump::is_open(h.app()));
            let ids: Vec<_> = h
                .app()
                .palette
                .state
                .items()
                .iter()
                .map(|i| i.id.clone())
                .collect();
            assert!(ids.contains(&folder.path().to_string_lossy().into_owned()));
            assert!(ids.contains(&docs.to_string_lossy().into_owned()));
            press(&mut h, Key::Text("k".into()), ctrl());
            assert!(!h.app().palette.state.is_open());

            press(&mut h, Key::Command('k'), ctrl_shift());
            type_q(
                &mut h,
                &folder.path().file_name().unwrap().to_string_lossy(),
            );
            press(&mut h, Key::Enter, Mods::default());
            assert!(h.run_until(PATIENCE, |h| !h.app().palette.state.is_open()
                && h.app().browser().location_at(0) == Some(Location::local(folder.path()))));
        },
    );
}

#[test]
fn ctrl_k_snapshots_settings_and_customizations_refresh_live() {
    use strata_components::contract::OwnedGlyph;
    use strata_core::model::{FolderColor, FolderColorValue};

    hosted_in(
        MODULE,
        "columns",
        "ctrl_k_snapshots_settings_and_customizations_refresh_live",
        |mut h| {
            let _folder = ready(&mut h);
            let home = crate::launch::home_directory();
            let (excl, lim, probe) = (
                home.join("snap-excl"),
                home.join("snap-lim"),
                home.join("probe"),
            );
            let custom_dir = probe.join("cust-folder");
            for d in [&excl, &lim, &custom_dir] {
                std::fs::create_dir_all(d).unwrap();
            }
            for p in [
                excl.join("snap-excl-a.txt"),
                excl.join("snap-excl-ab.txt"),
                home.join("snap-excl-ab-keep.txt"),
                home.join(".snap-hid-a.txt"),
                home.join(".snap-hid-ab.txt"),
            ] {
                std::fs::write(p, "x").unwrap();
            }
            for i in 0..8 {
                std::fs::write(lim.join(format!("snap-lim-ab-{i:02}.txt")), "x").unwrap();
            }
            let img = probe.join("cust-photo.png");
            let png = test_png();
            std::fs::write(&img, &png).unwrap();
            seed_thumb(&img, &png);

            // 1. Exclusions, entry limits, and show_hidden snapshot on open.
            query(&mut h, "snap-excl-a");
            assert!(has_label(&h, "snap-excl-a.txt"));
            h.runtime().update(|a, _| {
                shell::saved(a).change(|s| s.search_exclusions.push("snap-excl".into()))
            });
            type_q(&mut h, "b");
            settle(&mut h, None);
            assert!(has_label(&h, "snap-excl-ab.txt"));
            close_k(&mut h);

            query(&mut h, "snap-excl-ab");
            assert!(has_label(&h, "snap-excl-ab-keep.txt") && !has_label(&h, "snap-excl-ab.txt"));
            close_k(&mut h);

            h.runtime()
                .update(|a, _| shell::saved(a).change(|s| s.search_entry_limit = 3));
            query(&mut h, "snap-lim-ab");
            assert!(
                h.app().palette.state.items().len() <= 3
                    && h.app().palette.state.partial().is_some()
            );
            h.runtime()
                .update(|a, _| shell::saved(a).change(|s| s.search_entry_limit = 0));
            press(&mut h, Key::Backspace, Mods::default());
            settle(&mut h, None);
            assert!(h.app().palette.state.items().len() <= 3);
            close_k(&mut h);

            query(&mut h, "snap-hid-a");
            assert!(!has_label(&h, ".snap-hid-a.txt"));
            h.runtime().update(|a, _| a.browser.toggle_hidden());
            type_q(&mut h, "b");
            settle(&mut h, None);
            assert!(!has_label(&h, ".snap-hid-ab.txt"));
            close_k(&mut h);
            query(&mut h, "snap-hid-ab");
            assert!(has_label(&h, ".snap-hid-ab.txt"));
            close_k(&mut h);

            // 2. Search & Jump palettes reflect saved & live customizations and icon/thumb toggle.
            let (red, blue) = (
                FolderColorValue::Preset(FolderColor::Red),
                FolderColorValue::Preset(FolderColor::Blue),
            );
            let (c_red, c_blue) = (crate::slots::color_of(&red), crate::slots::color_of(&blue));
            h.runtime().update(|a, _| {
                shell::change_customization(a, |s| {
                    s.set_item_colors(std::slice::from_ref(&custom_dir), Some(&red));
                    s.set_item_icon(&custom_dir, Some("strata-terminal"));
                    s.set_item_colors(std::slice::from_ref(&img), Some(&blue));
                    s.set_item_icon(&img, Some("strata-file-code"));
                });
            });
            idle(&mut h);
            searched(&mut h, "cust-", 2);
            let find = |h: &Offscreen, name: &str| {
                h.app()
                    .palette
                    .state
                    .items()
                    .iter()
                    .enumerate()
                    .find(|(_, i)| i.label == name)
                    .map(|(i, x)| (i, x.clone()))
                    .unwrap()
            };
            let (_, cf) = find(&h, "cust-folder");
            assert_eq!(cf.color, c_red);
            assert_eq!(cf.glyph, Some(OwnedGlyph::Icon("strata-terminal".into())));
            let (ii, im) = find(&h, "cust-photo.png");
            assert!(im.thumb.is_none() && !has_thumb(&h, ii));

            h.runtime().update(|a, _| {
                shell::change_customization(a, |s| {
                    s.set_item_colors(std::slice::from_ref(&custom_dir), Some(&blue));
                    s.set_item_icon(&custom_dir, Some("emoji:🔥"));
                    s.clear_item_customization(&img);
                });
            });
            idle(&mut h);
            let (_, cf) = find(&h, "cust-folder");
            assert_eq!(cf.color, c_blue);
            assert_eq!(cf.glyph, Some(OwnedGlyph::Emoji("🔥".into())));
            let (ii, ci) = find(&h, "cust-photo.png");
            let restored = ci.thumb.unwrap();
            assert!(h.run_until(PATIENCE, |h| matches!(
                shell::thumbnails(h.app()).state(restored),
                State::Ready { .. }
            )));
            assert!(has_thumb(&h, ii));
            close_k(&mut h);

            h.app().palette.history.record(&custom_dir);
            press(&mut h, Key::Command('k'), ctrl_shift());
            idle(&mut h);
            assert_eq!(
                find(&h, "cust-folder").1.glyph,
                Some(OwnedGlyph::Emoji("🔥".into()))
            );
            h.runtime().update(|a, _| {
                shell::change_customization(a, |s| s.clear_item_customization(&custom_dir))
            });
            idle(&mut h);
            assert_eq!(find(&h, "cust-folder").1.glyph, None);
        },
    );
}

#[test]
fn search_palette_thumbnails_preferences_scroll_cancellation_and_worn_race() {
    use strata_fs::services::SearchItem;

    hosted_in(
        MODULE,
        "columns",
        "search_palette_thumbnails_preferences_scroll_cancellation_and_worn_race",
        |mut h| {
            let _folder = ready(&mut h);
            let home = crate::launch::home_directory();
            let (dir, rep, sdir) = (home.join("zprobe"), home.join("qrep"), home.join("wscroll"));
            for d in [&dir, &rep, &sdir] {
                std::fs::create_dir_all(d).unwrap();
            }
            let png = test_png();
            let (sample, model, broken, alpha, beta) = (
                dir.join("zprobe-img.png"),
                dir.join("zprobe-mod.stl"),
                dir.join("zprobe-bad.png"),
                rep.join("qrep-a.png"),
                rep.join("qrep-b.png"),
            );
            for p in [&sample, &alpha, &beta] {
                std::fs::write(p, &png).unwrap();
                seed_thumb(p, &png);
            }
            std::fs::write(&model, "solid x\nendsolid x\n").unwrap();
            seed_thumb(&model, &png);
            std::os::unix::fs::symlink(dir.join("missing.png"), &broken).unwrap();
            for i in 0..24 {
                let p = sdir.join(format!("wscroll-{i:02}.png"));
                std::fs::write(&p, &png).unwrap();
                seed_thumb(&p, &png);
            }
            let item_thumb = |h: &Offscreen, name: &str| {
                let items = h.app().palette.state.items();
                let i = items.iter().position(|x| x.label == name).unwrap();
                (i, items[i].thumb)
            };

            // 1. show_thumbnails false->true, broken symlink fails, STL live toggle, worn race, close cleanup.
            set_thumbs(&mut h, false);
            searched(&mut h, "zprobe-", 3);
            let (pi, pk) = item_thumb(&h, "zprobe-img.png");
            let pk = pk.unwrap();
            assert!(!has_thumb(&h, pi) && shell::thumbnails(h.app()).state(pk) == State::Empty);

            set_thumbs(&mut h, true);
            let bk = item_thumb(&h, "zprobe-bad.png").1.unwrap();
            assert!(item_thumb(&h, "zprobe-mod.stl").1.is_none());
            wait_ready(&mut h, pk);
            assert!(h.run_until(PATIENCE, |h| matches!(
                shell::thumbnails(h.app()).state(bk),
                State::Failed { .. }
            )));
            assert!(h.app().palette.thumbs.has_viewer() && has_thumb(&h, pi));

            h.runtime().update(|a, _| {
                shell::saved(a).change(|s| s.stl_thumbnails = true);
                shell::refresh_worn(a);
            });
            idle(&mut h);
            let (si, sk) = item_thumb(&h, "zprobe-mod.stl");
            wait_ready(&mut h, sk.unwrap());
            assert!(has_thumb(&h, si));
            h.runtime().update(|a, _| {
                shell::saved(a).change(|s| s.stl_thumbnails = false);
                shell::refresh_worn(a);
            });
            idle(&mut h);
            assert!(item_thumb(&h, "zprobe-mod.stl").1.is_none());

            h.runtime().update(|a, tx| {
                let _ = a.palette.state.set_query("zprobe-other");
                a.palette.asked = a.palette.state.generation();
                shell::saved(a).change(|s| s.stl_thumbnails = true);
                shell::refresh_worn(a);
                let _ = <super::Palette as crate::slots::Part>::poll(a, tx.clock(), tx);
            });
            assert!(h.app().palette.state.busy() && item_thumb(&h, "zprobe-mod.stl").1.is_none());
            close_k(&mut h);
            assert!(!h.app().palette.thumbs.has_viewer());

            // 2. Replacing queued results cancels old thumb; scrolling decodes offscreen thumbs.
            h.runtime().update(|a, _| {
                let _ = a.window.thumbnails_mut().set_enabled(false);
            });
            searched(&mut h, "qrep-a", 1);
            let ak = item_thumb(&h, "qrep-a.png").1.unwrap();
            let b_item = SearchItem::for_test(beta, false);
            h.runtime().update(move |a, _| {
                let _ = a.window.thumbnails_mut().set_enabled(true);
                let g = a.palette.asked;
                super::thumbs::replace(a, &[b_item], g);
            });
            let bk2 = h.app().palette.thumbs.thumbnail_at(0).unwrap();
            wait_ready(&mut h, bk2);
            assert_eq!(shell::thumbnails(h.app()).state(ak), State::Empty);
            close_k(&mut h);

            searched(&mut h, "wscroll-", 24);
            let last_i = h.app().palette.state.items().len() - 1;
            let last_k = h.app().palette.state.items()[last_i].thumb.unwrap();
            assert_eq!(shell::thumbnails(h.app()).state(last_k), State::Empty);
            let (x, y) = middle(&h, "palette-results");
            h.runtime().wheel(x, y, -2000.0);
            h.runtime().frame(0.0);
            assert!(h.app().has_queued_changes());
            let deadline = std::time::Instant::now() + PATIENCE;
            while std::time::Instant::now() < deadline
                && !matches!(
                    shell::thumbnails(h.app()).state(last_k),
                    State::Ready { .. }
                )
            {
                if !h.turn_virtual_zero() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            assert!(matches!(
                shell::thumbnails(h.app()).state(last_k),
                State::Ready { .. }
            ));
            assert!(has_thumb(&h, last_i));
        },
    );
}

type Request = serde_json::Value;

/// A stand-in `media-index` on `socket`: each request, on its own thread, gets `answer`'s
/// reply (an `ok` one unless it says otherwise), or none when that is null.
struct FakeIndex {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    heard: std::sync::Arc<std::sync::Mutex<Vec<Request>>>,
}

impl FakeIndex {
    fn serve(
        socket: &std::path::Path,
        answer: impl Fn(&Request) -> serde_json::Value + Send + Sync + 'static,
    ) -> Self {
        use std::io::{BufRead, BufReader, Write};
        use std::sync::{Arc, Mutex, atomic::Ordering};

        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let heard = Arc::new(Mutex::new(Vec::new()));
        let (stopped, log, answer) = (stop.clone(), heard.clone(), Arc::new(answer));
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                };
                let (log, answer) = (log.clone(), answer.clone());
                std::thread::spawn(move || {
                    stream.set_nonblocking(false).unwrap();
                    let mut line = String::new();
                    BufReader::new(stream.try_clone().unwrap())
                        .read_line(&mut line)
                        .unwrap();
                    let request: Request = serde_json::from_str(&line).unwrap();
                    log.lock().unwrap().push(request.clone());
                    let mut reply = answer(&request);
                    if reply.is_null() {
                        return;
                    }
                    let fields = reply.as_object_mut().unwrap();
                    fields.insert("protocol_version".into(), 1.into());
                    fields.entry("ok").or_insert(true.into());
                    let _ = writeln!(stream, "{reply}");
                });
            }
        });
        Self {
            stop,
            thread: Some(thread),
            heard,
        }
    }

    /// The requests heard with command `cmd`, in order.
    fn heard(&self, cmd: &str) -> Vec<Request> {
        let heard = self.heard.lock().unwrap();
        heard.iter().filter(|r| r["cmd"] == cmd).cloned().collect()
    }
}

impl Drop for FakeIndex {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// An `estimate` reply as media-index gives it: the roots it counted, resolved, with `files` in
/// `bytes` left to index there.
fn estimated(request: &Request, files: u64, bytes: u64) -> serde_json::Value {
    let asked = request["roots"].as_array().cloned().unwrap_or_default();
    let roots: Vec<String> = asked
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(|root| {
            std::fs::canonicalize(root).map_or_else(
                |_| root.to_owned(),
                |path| path.to_string_lossy().into_owned(),
            )
        })
        .collect();
    serde_json::json!({"roots": roots, "total_files": files, "total_bytes": bytes,
        "pending_files": files, "pending_bytes": bytes})
}

/// Status says idle and the folder is indexed; an exact search finds one PDF page, and a hybrid
/// search adds another page of that PDF, another passage of the first page and an audio
/// passage, in the folder as anywhere. For `slow`, the exact search answers late and the hybrid
/// one fails; for `gone`, the daemon goes away (its socket with it) while it answers the exact
/// search anywhere.
fn quarterly(
    socket: std::path::PathBuf,
    pdf: std::path::PathBuf,
    audio: std::path::PathBuf,
) -> impl Fn(&Request) -> serde_json::Value + Send + Sync {
    use serde_json::json;

    move |request| {
        match request["cmd"].as_str() {
            Some("status") => return json!({"indexing": {"state": "idle", "indexed_files": 2}}),
            Some("estimate") => return estimated(request, 0, 0),
            _ => {}
        }
        let slow = request["query"] == "slow";
        if slow && request["mode"] == "hybrid" {
            return json!({"ok": false,
                "error": {"code": "backend_unavailable", "message": "no encoder"}});
        }
        let gone = request["query"] == "gone" && request.get("roots").is_none();
        if gone {
            let _ = std::fs::remove_file(&socket);
        }
        if slow || gone {
            std::thread::sleep(std::time::Duration::from_millis(700));
        }
        let page = json!({"path": pdf, "kind": "pdf", "score": 0.9,
        "page": 4, "snippet": "the <mark>quarterly</mark> figures"});
        let later = json!({"path": pdf, "kind": "pdf", "score": 0.8,
        "page": 9, "snippet": "<mark>quarterly</mark> outlook"});
        let again = json!({"path": pdf, "kind": "pdf", "score": 0.75,
        "page": 4, "snippet": "last <mark>quarterly</mark> report"});
        let passage = json!({"path": audio, "kind": "audio", "score": 0.7,
        "time_range": [85.0, 115.0], "snippet": "about the <mark>quarterly</mark> call"});
        let hits = match request["mode"].as_str() {
            Some("hybrid") => vec![page.clone(), later, again, passage],
            _ => vec![page],
        };
        json!({"indexing": {"state": "idle", "indexed_files": 2}, "hits": hits})
    }
}

fn contents_open(h: &Offscreen) -> bool {
    h.app().palette.contents_open
}

/// The result rows shown, without the headings and actions around them.
fn results(state: &strata_components::search_palette::PaletteState) -> Vec<PaletteItem> {
    let items = state
        .items()
        .iter()
        .filter(|item| item.kind == RowKind::Result);
    items.cloned().collect()
}

fn ids(h: &Offscreen) -> Vec<String> {
    let items = h.app().palette.state.items().iter();
    items.map(|item| item.id.clone()).collect()
}

#[test]
fn ctrl_k_contents_mode_switches_with_tab_and_opens_hits_at_their_place() {
    use strata_fs::services::content_search::ContentPlace;

    hosted_in(
        MODULE,
        "columns",
        "ctrl_k_contents_mode_switches_with_tab_and_opens_hits_at_their_place",
        |mut h| {
            let folder = ready(&mut h);
            let (pdf, audio) = (
                folder.path().join("report.pdf"),
                folder.path().join("call.mp3"),
            );
            for file in [&pdf, &audio] {
                std::fs::write(file, b"x").unwrap();
            }
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            let served = (socket.clone(), pdf.clone(), audio.clone());
            let _daemon = FakeIndex::serve(&socket, quarterly(served.0, served.1, served.2));
            let served = socket.clone();
            h.runtime()
                .update(move |a, _| a.palette.contents.use_socket(served));

            // 1. Without content search, Tab leaves Ctrl+K searching names.
            h.runtime()
                .update(|a, _| shell::saved(a).change(|s| s.content_search = false));
            open_k(&mut h);
            type_q(&mut h, "quarterly");
            press(&mut h, Key::Tab, Mods::default());
            assert!(!contents_open(&h));
            close_k(&mut h);

            // 2. With it, Tab switches the typed query to contents and remembers the choice;
            // exact hits show first, then the hybrid answer replaces them: one row for each
            // passage, each opening its own hit.
            h.runtime()
                .update(|a, _| shell::saved(a).change(|s| s.content_search = true));
            open_k(&mut h);
            type_q(&mut h, "quarterly");
            press(&mut h, Key::Tab, Mods::default());
            assert!(contents_open(&h) && shell::preferences(h.app()).search_contents);
            assert_eq!(focused(&mut h).as_deref(), Some("palette-field"));
            // The folder's results come under its heading; nothing lies elsewhere.
            settle(&mut h, Some(5));
            assert_eq!(h.app().palette.state.items()[0].id, ":here");
            let items = results(&h.app().palette.state);
            let badges: Vec<_> = items.iter().map(|i| i.badge.clone()).collect();
            assert_eq!(
                badges,
                [
                    Some(super::contents::badge(ContentPlace::Page(4))),
                    Some(super::contents::badge(ContentPlace::Page(9))),
                    Some(super::contents::badge(ContentPlace::Page(4))),
                    Some("1:25".to_owned())
                ]
            );
            let places: Vec<_> = items
                .iter()
                .map(|item| h.app().palette.contents.hits[&item.id].place)
                .collect();
            assert_eq!(
                places,
                [
                    Some(ContentPlace::Page(4)),
                    Some(ContentPlace::Page(9)),
                    Some(ContentPlace::Page(4)),
                    Some(ContentPlace::Time(std::time::Duration::from_secs(85)))
                ]
            );
            assert_eq!(h.app().palette.contents.hits.len(), 4);
            assert_eq!(items[2].detail, "last quarterly report");
            let first = &items[0];
            assert_eq!(first.label, "report.pdf");
            assert_eq!(&first.detail[first.detail_matched[0].clone()], "quarterly");
            close_k(&mut h);

            // 3. Ctrl+K opens in Contents again; Enter shows the hit and reveals its file.
            open_k(&mut h);
            assert!(contents_open(&h));
            type_q(&mut h, "quarterly");
            settle(&mut h, Some(5));
            press(&mut h, Key::Enter, Mods::default());
            assert!(h.run_until(PATIENCE, |h| !h.app().palette.state.is_open()
                && view::browser_holds(h).0 == ["report.pdf"]));

            // 4. A hybrid search failing before the exact one answers leaves the exact hits as
            // the final, partial results.
            open_k(&mut h);
            type_q(&mut h, "slow");
            assert!(h.run_until(PATIENCE, |h| {
                let state = &h.app().palette.state;
                !state.busy()
                    && results(state).len() == 1
                    && state
                        .partial()
                        .is_some_and(|why| why.contains("no encoder"))
            }));
            close_k(&mut h);

            // 5. Content search turned off in another window sends Contents back to names,
            // searching the same text.
            open_k(&mut h);
            type_q(&mut h, "report");
            settle(&mut h, None);
            h.runtime().update(|a, tx| {
                shell::saved(a).change(|s| s.content_search = false);
                super::sync_preferences(a, tx);
            });
            assert!(!contents_open(&h) && h.app().palette.state.is_open());
            settle(&mut h, None);
            let state = &h.app().palette.state;
            let names = state.mode().map(|mode| mode.title.clone());
            assert_ne!(names, Some(super::contents::mode().title));
            assert!(!matches!(
                state.phase(),
                Some(strata_components::search_palette::Phase::Idle(_))
            ));
            // The Tab hint shows only while Tab switches, turned on again in another window.
            let hinted = |h: &Offscreen| {
                let hint = super::contents::switch_hint(true);
                let mode = h.app().palette.state.mode();
                mode.is_some_and(|mode| mode.hints.contains(&hint))
            };
            assert!(!hinted(&h));
            let shown = |h: &Offscreen| {
                let state = &h.app().palette.state;
                (
                    state.generation(),
                    state.items().to_vec(),
                    state.highlighted(),
                )
            };
            let before = shown(&h);
            h.runtime().update(|a, tx| {
                shell::saved(a).change(|s| s.content_search = true);
                super::sync_preferences(a, tx);
            });
            assert!(hinted(&h) && !contents_open(&h));
            assert!(shown(&h) == before, "the hint changes in place");
            close_k(&mut h);

            // 6. The daemon going away while it answers the exact search leaves those hits as the
            // final, partial results.
            open_k(&mut h);
            assert!(contents_open(&h));
            type_q(&mut h, "gone");
            assert!(h.run_until(PATIENCE, |h| {
                let state = &h.app().palette.state;
                !state.busy()
                    && results(state).len() == 1
                    && state
                        .partial()
                        .is_some_and(|why| why.contains("not running"))
            }));
            close_k(&mut h);

            // 7. Tab back to names, which Ctrl+K then keeps.
            open_k(&mut h);
            press(&mut h, Key::Tab, Mods::default());
            assert!(!contents_open(&h) && !shell::preferences(h.app()).search_contents);
            close_k(&mut h);

            // 8. With no daemon, Contents mode says so.
            let absent = sockets.path().join("absent.sock");
            h.runtime()
                .update(move |a, _| a.palette.contents.use_socket(absent));
            open_k(&mut h);
            press(&mut h, Key::Tab, Mods::default());
            type_q(&mut h, "quarterly");
            let offline = tr("media-index is not running.\nStart it to search inside files.");
            assert!(h.run_until(PATIENCE, |h| {
                h.app().palette.state.phase()
                    == Some(strata_components::search_palette::Phase::Error(
                        offline.clone(),
                    ))
            }));
        },
    );
}

/// A daemon over `folder`: status reports a run while it indexes; the estimate leaves `left`
/// bytes in two files to index until indexing ends, or always for `still`; indexing ends once
/// `released`. A search finds `here` passages in the folder it is sent, and anywhere finds two
/// of the folder's and one in another folder.
struct Folder {
    folder: String,
    released: std::sync::Arc<std::sync::atomic::AtomicBool>,
    left: u64,
    still: bool,
    here: usize,
}

impl Folder {
    fn answer(self) -> impl Fn(&Request) -> serde_json::Value + Send + Sync {
        use serde_json::json;
        use std::sync::atomic::Ordering;

        let indexing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        move |request| {
            let released = self.released.load(Ordering::SeqCst);
            match request["cmd"].as_str() {
                Some("status") => {
                    let runs = match indexing.load(Ordering::SeqCst) && !released {
                        true => json!([{"roots": [self.folder],
                            "state": "running", "total_files": 2, "total_bytes": 900,
                            "done_files": 1, "done_bytes": 400}]),
                        false => json!([]),
                    };
                    json!({"indexing": {"state": "idle", "indexed_files": 2, "runs": runs}})
                }
                Some("estimate") => {
                    let left = if released && !self.still {
                        0
                    } else {
                        self.left
                    };
                    estimated(request, u64::from(left > 0) * 2, left)
                }
                Some("index_folders") => {
                    indexing.store(true, Ordering::SeqCst);
                    while !self.released.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    indexing.store(false, Ordering::SeqCst);
                    json!({"state": "idle", "indexed": 2, "remaining": 0})
                }
                Some("search") => {
                    let hit = |path: String| {
                        json!({"path": path, "kind": "text", "score": 0.5,
                            "snippet": "the <mark>quarterly</mark> figures"})
                    };
                    let hits: Vec<_> = match request["roots"][0].as_str() {
                        Some(folder) => (0..self.here)
                            .map(|n| hit(format!("{folder}/note{n}.md")))
                            .collect(),
                        None => {
                            let folder = &self.folder;
                            let mut hits: Vec<_> = (0..2)
                                .map(|n| hit(format!("{folder}/note{n}.md")))
                                .collect();
                            hits.push(hit("/elsewhere/notes.md".to_owned()));
                            hits
                        }
                    };
                    json!({"mode": "fts", "hits": hits})
                }
                _ => json!({}),
            }
        }
    }
}

/// Ctrl+K in `h` opens in Contents mode, asking the daemon on `socket`.
fn with_contents(h: &mut Offscreen, socket: std::path::PathBuf) {
    h.runtime().update(move |a, _| {
        a.palette.contents.use_socket(socket);
        shell::saved(a).change(|s| {
            s.content_search = true;
            s.search_contents = true;
        });
    });
}

fn item(h: &Offscreen, id: &str) -> Option<PaletteItem> {
    let items = h.app().palette.state.items();
    items.iter().find(|item| item.id == id).cloned()
}

/// Long enough for Contents mode to read the daemon's progress twice.
const POLLS: std::time::Duration = std::time::Duration::from_millis(1200);

/// `folder` as media-index stores it.
fn resolved(folder: &tempfile::TempDir) -> String {
    let path = std::fs::canonicalize(folder.path()).unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn ctrl_k_contents_indexes_its_folder_and_lists_the_folders_results_first() {
    use std::sync::{Arc, atomic::AtomicBool, atomic::Ordering};
    use strata_components::search_palette::Phase;
    use strata_fs::services::content_search::IndexRun;

    hosted_in(
        MODULE,
        "columns",
        "ctrl_k_contents_indexes_its_folder_and_lists_the_folders_results_first",
        |mut h| {
            let folder = ready(&mut h);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            let released = Arc::new(AtomicBool::new(false));
            let daemon = FakeIndex::serve(
                &socket,
                Folder {
                    folder: resolved(&folder),
                    released: released.clone(),
                    left: 900,
                    still: false,
                    here: 10,
                }
                .answer(),
            );
            with_contents(&mut h, socket);

            // 1. Ctrl+K indexes the folder the column lists, and its heading says how far it
            // has got in files and bytes.
            open_k(&mut h);
            assert!(contents_open(&h));
            let run = IndexRun {
                roots: vec![resolved(&folder).into()],
                total_files: 2,
                total_bytes: 900,
                done_files: 1,
                done_bytes: 400,
                ..IndexRun::default()
            };
            let shown = rust_i18n::t!(
                "Indexing %{progress}",
                progress = super::indexing::progress(&run)
            );
            assert!(
                h.run_until(PATIENCE, |h| item(h, ":here").is_some_and(|here| {
                    here.detail == shown
                        && matches!(here.kind,
                        RowKind::Heading { progress: Some(p) } if (p - 4.0 / 9.0).abs() < 1e-3)
                }))
            );
            // Until something is typed, a note under it says what to do.
            assert_eq!(ids(&h), [":here", ":type"]);
            let indexed = daemon.heard("index_folders");
            assert_eq!(indexed.len(), 1);
            assert_eq!(indexed[0]["roots"], serde_json::json!([resolved(&folder)]));

            // Closed, Ctrl+K searches nothing: the folder jump doesn't read the daemon.
            close_k(&mut h);
            assert!(!contents_open(&h));
            press(&mut h, Key::Command('k'), ctrl_shift());
            assert!(super::jump::is_open(h.app()));
            let reads = daemon.heard("status").len();
            assert!(!h.run_until(POLLS, |_| false));
            assert_eq!(daemon.heard("status").len(), reads);
            close_k(&mut h);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| ids(h) == [":here", ":type"]));

            // 2. The folder's first eight results come first, then the rest anywhere else,
            // each with its path for the passage pane.
            type_q(&mut h, "quarterly");
            // The final query's last answer, not one for a prefix of it.
            assert!(h.run_until(PATIENCE, |h| {
                item(h, ":elsewhere").is_some() && !h.app().palette.state.busy()
            }));
            let notes = |range: std::ops::Range<usize>| {
                range.map(|n| format!("{}/note{n}.md#", resolved(&folder)))
            };
            let mut expected = vec![":here".to_owned()];
            expected.extend(notes(0..8));
            expected.extend([":more", ":elsewhere", "/elsewhere/notes.md#"].map(str::to_owned));
            assert_eq!(ids(&h), expected);
            let first = &results(&h.app().palette.state)[0];
            assert_eq!(
                first.path.as_deref(),
                Some(&*format!("{}/note0.md", resolved(&folder)))
            );
            let mode = h.app().palette.state.mode().cloned().unwrap();
            assert_eq!(
                (mode.details, mode.info),
                (Some(tr("Passage")), Some(tr("Index details")))
            );
            let searched = daemon.heard("search");
            assert!(
                searched
                    .iter()
                    .any(|r| r["roots"] == serde_json::json!([resolved(&folder)]))
            );

            // 3. Enter on "Show 2 more" shows the folder's other results, and the palette stays.
            for _ in 0..8 {
                press(&mut h, Key::Down, Mods::default());
            }
            assert_eq!(
                h.app()
                    .palette
                    .state
                    .highlighted_item()
                    .map(|i| i.id.clone()),
                Some(":more".to_owned())
            );
            press(&mut h, Key::Enter, Mods::default());
            assert!(h.app().palette.state.is_open());
            assert!(h.run_until(PATIENCE, |h| results(&h.app().palette.state).len() == 11));

            // 4. Once the folder is indexed, its heading's progress goes and the query is
            // searched again.
            let before = daemon.heard("search").len();
            released.store(true, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| {
                item(h, ":here").is_some_and(|here| {
                    here.detail.is_empty() && here.kind == RowKind::Heading { progress: None }
                }) && daemon.heard("search").len() > before
            }));
            close_k(&mut h);

            // 5. Opened again over the indexed folder, an empty query says what to type. The
            // folder was estimated once more after indexing (nothing left), and again now.
            open_k(&mut h);
            let words = tr("Type to search inside files indexed by media-index");
            assert!(h.run_until(PATIENCE, |h| {
                h.app().palette.state.phase() == Some(Phase::NoResults(words.clone()))
                    && daemon.heard("estimate").len() == 3
            }));
            idle(&mut h);
            assert_eq!(daemon.heard("index_folders").len(), 1);
        },
    );
}

#[test]
fn a_large_folder_waits_until_the_user_agrees_once_a_session() {
    use std::sync::{Arc, atomic::AtomicBool, atomic::Ordering};

    hosted_in(
        MODULE,
        "columns",
        "a_large_folder_waits_until_the_user_agrees_once_a_session",
        |mut h| {
            let folder = ready(&mut h);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            let released = Arc::new(AtomicBool::new(true));
            let left = super::indexing::LARGE + 1;
            let daemon = FakeIndex::serve(
                &socket,
                Folder {
                    folder: resolved(&folder),
                    released: released.clone(),
                    left,
                    still: true,
                    here: 1,
                }
                .answer(),
            );
            with_contents(&mut h, socket);

            // 1. More than 30 GB to index waits, saying so, with the action to start.
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_some()));
            assert_eq!(item(&h, ":here").map(|i| i.detail), Some(tr("Not indexed")));
            let agree = item(&h, ":index").unwrap();
            assert_eq!(agree.kind, RowKind::Action);
            assert!(agree.label.contains(&strata_core::i18n::file_size(left)));
            idle(&mut h);
            assert!(daemon.heard("index_folders").is_empty());

            // 2. Enter on it starts indexing, and the palette stays.
            released.store(false, Ordering::SeqCst);
            press(&mut h, Key::Enter, Mods::default());
            assert!(h.app().palette.state.is_open());
            assert!(
                h.run_until(PATIENCE, |h| daemon.heard("index_folders").len() == 1
                    && item(h, ":index").is_none())
            );
            released.store(true, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| {
                folder_state(h) == Some(super::indexing::Folder::Indexed)
            }));
            close_k(&mut h);

            // 3. Agreed once, the folder indexes without asking again this session.
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| daemon.heard("index_folders").len() == 2));
            assert!(item(&h, ":index").is_none());
        },
    );
}

#[test]
fn index_details_show_in_place_of_results_and_go_back_to_the_search() {
    use serde_json::json;

    hosted_in(
        MODULE,
        "columns",
        "index_details_show_in_place_of_results_and_go_back_to_the_search",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            let paused = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let state = paused.clone();
            let covered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let running = covered.clone();
            let shared = root.clone();
            let daemon = FakeIndex::serve(&socket, move |request| {
                use std::sync::atomic::Ordering;
                match request["cmd"].as_str() {
                    Some("pause") => state.store(true, Ordering::SeqCst),
                    Some("estimate") => return estimated(request, 0, 0),
                    Some("search") => return json!({"mode": "fts", "hits": []}),
                    _ => {}
                }
                let word = if state.load(Ordering::SeqCst) {
                    "paused"
                } else {
                    "idle"
                };
                let runs = match running.load(Ordering::SeqCst) {
                    true => json!([{"roots": [format!("{shared}/sub")], "scanning": true}]),
                    false => json!([]),
                };
                json!({"indexing": {"state": word, "indexed_files": 7, "roots": [shared],
                        "counts_by_kind": {"pdf": 5, "audio": 2},
                        "failed_paths": {"/x/broken.pdf": "not a PDF"}, "runs": runs},
                    "gpu": {"gpu_resident": false}, "backend": {"model_id": "Model-2B"}})
            });
            with_contents(&mut h, socket);
            let details = |h: &Offscreen| {
                let mode = h.app().palette.state.mode();
                mode.is_some_and(|mode| mode.title == tr("Index details"))
            };
            let typed = |h: &Offscreen| h.app().palette.state.edit.text.clone();

            // 1. Ctrl+I shows the details, the field empty, and Ctrl+I again the search, with
            // its query.
            open_k(&mut h);
            type_q(&mut h, "quar");
            press(&mut h, Key::Text("i".into()), ctrl());
            assert!(details(&h) && typed(&h).is_empty());
            let folder_row = format!(":folder:{root}");
            assert!(h.run_until(PATIENCE, |h| item(h, &folder_row).is_some()));
            let state = item(&h, ":state").unwrap();
            assert_eq!(
                state.detail,
                [tr("Idle"), "Model-2B".to_owned(), tr("Model not loaded")].join(" · ")
            );
            let kinds = ids(&h).into_iter().filter(|id| id.starts_with(":kind:"));
            assert_eq!(kinds.collect::<Vec<_>>(), [":kind:pdf", ":kind:audio"]);
            assert!(item(&h, ":failed:/x/broken.pdf").is_some_and(|i| i.detail == "not a PDF"));
            press(&mut h, Key::Text("i".into()), ctrl());
            assert!(!details(&h) && contents_open(&h));
            assert_eq!(typed(&h), "quar");

            // 2. Enter pauses indexing, and the details say so.
            press(&mut h, Key::Text("i".into()), ctrl());
            assert!(h.run_until(PATIENCE, |h| item(h, ":pause").is_some()));
            assert_eq!(
                h.app()
                    .palette
                    .state
                    .highlighted_item()
                    .map(|i| i.id.clone()),
                Some(":pause".to_owned())
            );
            press(&mut h, Key::Enter, Mods::default());
            assert!(h.run_until(PATIENCE, |h| item(h, ":resume").is_some()));
            assert_eq!(daemon.heard("pause").len(), 1);

            // 3. A folder a request covers, or lies in, stays until it ends: the daemon would
            // refuse. Then its menu removes it from the index.
            covered.store(true, std::sync::atomic::Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| item(h, ":run:0").is_some()));
            let at = ids(&h).iter().position(|id| *id == folder_row).unwrap();
            rclick(&mut h, &format!("palette-option-{at}"));
            let menu = &h.app().palette.menu;
            let remove = &menu.model().unwrap().sections[0].items[0];
            assert!(!remove.enabled);
            press(&mut h, Key::Escape, Mods::default());
            assert!(!h.app().palette.menu.is_open());
            covered.store(false, std::sync::atomic::Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| item(h, ":run:0").is_none()));
            let at = ids(&h).iter().position(|id| *id == folder_row).unwrap();
            rclick(&mut h, &format!("palette-option-{at}"));
            assert!(h.app().palette.menu.is_open());
            let (x, y) = middle(&h, "palette-menu-item-remove-from-index");
            h.runtime().pointer_move(x, y);
            h.runtime().pointer_down(x, y);
            h.runtime().pointer_up(x, y);
            assert!(h.run_until(PATIENCE, |_| !daemon.heard("remove_root").is_empty()));
            assert_eq!(daemon.heard("remove_root")[0]["root"], json!(root));

            // 4. Typing goes back to the search, for what was typed; so does Tab.
            type_q(&mut h, "x");
            assert!(!details(&h) && contents_open(&h));
            assert_eq!(typed(&h), "x");
            press(&mut h, Key::Text("i".into()), ctrl());
            press(&mut h, Key::Tab, Mods::default());
            assert!(!details(&h) && contents_open(&h));
            assert_eq!(typed(&h), "x");
        },
    );
}

/// The result rows in `folder`.
fn found_in(h: &Offscreen, folder: &str) -> usize {
    let results = results(&h.app().palette.state);
    let here = results.iter().filter_map(|result| result.path.as_deref());
    here.filter(|path| path.starts_with(folder)).count()
}

/// A daemon over `folder`, idle until asked to index it, which ends once `released`; status
/// lists that run while `running` (and not yet released). A search in the folder finds a
/// passage once released, none before, as things stood when it was sent; with `slow` set, the
/// next hybrid one answers late, setting `late` as it does. Anywhere finds one passage
/// elsewhere.
#[derive(Clone, Default)]
struct Gates {
    released: std::sync::Arc<std::sync::atomic::AtomicBool>,
    running: std::sync::Arc<std::sync::atomic::AtomicBool>,
    slow: std::sync::Arc<std::sync::atomic::AtomicBool>,
    late: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Gates {
    fn answer(self, folder: String) -> impl Fn(&Request) -> serde_json::Value + Send + Sync {
        use serde_json::json;
        use std::sync::atomic::Ordering;

        move |request| {
            let released = self.released.load(Ordering::SeqCst);
            match request["cmd"].as_str() {
                Some("status") => {
                    let runs = match self.running.load(Ordering::SeqCst) && !released {
                        true => json!([{"roots": [folder], "total_files": 2,
                            "total_bytes": 900, "done_files": 1, "done_bytes": 400}]),
                        false => json!([]),
                    };
                    json!({"indexing": {"state": "idle", "indexed_files": 0, "runs": runs}})
                }
                Some("estimate") => estimated(request, 2, 900),
                Some("index_folders") => {
                    while !self.released.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    json!({"state": "idle", "indexed": 2, "remaining": 0})
                }
                Some("search") => {
                    let hit = |path: String| {
                        json!({"path": path, "kind": "text", "score": 0.5,
                            "snippet": "the <mark>quarterly</mark> figures"})
                    };
                    let here = request.get("roots").is_some();
                    let slow = here
                        && request["mode"] == "hybrid"
                        && self.slow.swap(false, Ordering::SeqCst);
                    let hits: Vec<_> = match here {
                        true if released => vec![hit(format!("{folder}/note.md"))],
                        true => Vec::new(),
                        false => vec![hit("/elsewhere/notes.md".to_owned())],
                    };
                    if slow {
                        std::thread::sleep(std::time::Duration::from_millis(800));
                        self.late.store(true, Ordering::SeqCst);
                    }
                    json!({"mode": "hybrid", "hits": hits})
                }
                _ => json!({}),
            }
        }
    }
}

#[test]
fn a_folder_indexed_while_its_search_is_on_its_way_is_searched_again_after() {
    use std::sync::atomic::Ordering;

    hosted_in(
        MODULE,
        "columns",
        "a_folder_indexed_while_its_search_is_on_its_way_is_searched_again_after",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            let gates = Gates::default();
            gates.slow.store(true, Ordering::SeqCst);
            let daemon = FakeIndex::serve(&socket, gates.clone().answer(root.clone()));
            with_contents(&mut h, socket);

            // The folder indexes while the query's hybrid search, sent before, is on its way.
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| daemon.heard("index_folders").len() == 1));
            type_q(&mut h, "quarterly");
            assert!(h.run_until(PATIENCE, |_| !gates.slow.load(Ordering::SeqCst)));
            gates.released.store(true, Ordering::SeqCst);
            // Once it lands, the query is searched again and finds what was indexed.
            assert!(h.run_until(PATIENCE, |h| found_in(h, &root) == 1));
            assert!(gates.late.load(Ordering::SeqCst));
        },
    );
}

#[test]
fn a_late_refresh_never_replaces_a_later_one() {
    use std::sync::atomic::Ordering;

    hosted_in(
        MODULE,
        "columns",
        "a_late_refresh_never_replaces_a_later_one",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            let gates = Gates::default();
            let daemon = FakeIndex::serve(&socket, gates.clone().answer(root.clone()));
            with_contents(&mut h, socket);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| daemon.heard("index_folders").len() == 1));
            type_q(&mut h, "quarterly");
            assert!(h.run_until(PATIENCE, |h| {
                item(h, ":elsewhere").is_some() && !h.app().palette.state.busy()
            }));

            // The run's first progress searches the query again, slowly; the folder finishes
            // indexing meanwhile, which searches it again too.
            gates.slow.store(true, Ordering::SeqCst);
            gates.running.store(true, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |_| !gates.slow.load(Ordering::SeqCst)));
            gates.released.store(true, Ordering::SeqCst);

            // The late answer lands first, and what shows last is the latest.
            assert!(h.run_until(PATIENCE, |h| {
                gates.late.load(Ordering::SeqCst) && found_in(h, &root) == 1
            }));
            idle(&mut h);
            assert_eq!(found_in(&h, &root), 1);
        },
    );
}

#[test]
fn contents_reopened_while_its_folder_is_checked_checks_and_indexes_it_once() {
    use serde_json::json;
    use std::sync::{Arc, atomic::AtomicBool, atomic::Ordering};

    hosted_in(
        MODULE,
        "columns",
        "contents_reopened_while_its_folder_is_checked_checks_and_indexes_it_once",
        |mut h| {
            let _folder = ready(&mut h);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            let released = Arc::new(AtomicBool::new(false));
            let gate = released.clone();
            let daemon = FakeIndex::serve(&socket, move |request| match request["cmd"].as_str() {
                Some("status") => json!({"indexing": {"state": "idle", "indexed_files": 0}}),
                Some("estimate") => {
                    while !gate.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    estimated(request, 2, 900)
                }
                Some("index_folders") => json!({"state": "idle", "indexed": 2, "remaining": 0}),
                _ => json!({"mode": "fts", "hits": []}),
            });
            with_contents(&mut h, socket);

            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| daemon.heard("estimate").len() == 1));
            close_k(&mut h);
            open_k(&mut h);
            assert!(!h.run_until(POLLS, |_| daemon.heard("estimate").len() > 1));
            released.store(true, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |_| daemon.heard("index_folders").len() == 1));
            assert!(!h.run_until(POLLS, |_| daemon.heard("index_folders").len() > 1));
            // Estimated once more after indexing, which says nothing is left.
            assert_eq!(
                (
                    daemon.heard("estimate").len(),
                    daemon.heard("index_folders").len()
                ),
                (2, 1)
            );
        },
    );
}

#[test]
fn a_paused_request_shows_its_folder_paused_until_indexing_resumes_and_ends() {
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    hosted_in(
        MODULE,
        "columns",
        "a_paused_request_shows_its_folder_paused_until_indexing_resumes_and_ends",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            // Not asked yet, then paused (its request kept), walking the folder, indexing,
            // and done.
            let (asked, scanning, indexing, done) = (1, 2, 3, 4);
            let stage = Arc::new(AtomicUsize::new(0));
            let at = stage.clone();
            let shared = root.clone();
            let daemon = FakeIndex::serve(&socket, move |request| {
                let now = at.load(Ordering::SeqCst);
                match request["cmd"].as_str() {
                    Some("status") => {
                        let queued = match now == asked {
                            true => json!([[shared]]),
                            false => json!([]),
                        };
                        let runs = match now {
                            _ if now == scanning => json!([{"roots": [shared], "scanning": true}]),
                            _ if now == indexing => json!([{"roots": [shared],
                                "total_files": 2, "total_bytes": 900,
                                "done_files": 1, "done_bytes": 400}]),
                            _ => json!([]),
                        };
                        json!({"indexing": {"state": "running", "indexed_files": 0,
                            "runs": runs, "queued": queued}})
                    }
                    Some("estimate") => {
                        let left = u64::from(now != done);
                        estimated(request, 2 * left, 900 * left)
                    }
                    Some("index_folders") => {
                        at.store(asked, Ordering::SeqCst);
                        json!({"state": "paused"})
                    }
                    _ => json!({"mode": "fts", "hits": []}),
                }
            });
            with_contents(&mut h, socket);
            let heading = |h: &Offscreen, detail: &str, progress: Option<f32>| {
                item(h, ":here").is_some_and(|here| {
                    here.detail == detail && here.kind == RowKind::Heading { progress }
                })
            };

            // 1. Asked while indexing is paused, the folder shows as paused, not indexed.
            open_k(&mut h);
            let paused = tr("Paused");
            assert!(h.run_until(PATIENCE, |h| heading(h, &paused, None)));
            type_q(&mut h, "quarterly");
            assert!(!h.run_until(POLLS, |h| !heading(h, &paused, None)));

            // 2. Resumed, it indexes: first walking the folder, then with its progress.
            stage.store(scanning, Ordering::SeqCst);
            let walking = tr("Indexing…");
            assert!(h.run_until(PATIENCE, |h| heading(h, &walking, Some(0.0))));
            stage.store(indexing, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| {
                item(h, ":here").is_some_and(|here| here.detail.contains("900"))
            }));

            // 3. Once its run ends, it is indexed and the query is searched again.
            let before = daemon.heard("search").len();
            stage.store(done, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| {
                heading(h, "", None) && daemon.heard("search").len() > before
            }));
            assert_eq!(daemon.heard("index_folders").len(), 1);
        },
    );
}

/// Where Contents mode in `h` has its folder.
fn folder_state(h: &Offscreen) -> Option<super::indexing::Folder> {
    h.app().palette.contents.indexing.state().cloned()
}

fn following(h: &Offscreen) -> bool {
    matches!(
        folder_state(h),
        Some(super::indexing::Folder::Indexing(Some(_)))
    )
}

/// The searches `daemon` heard within a folder.
fn folder_searches(daemon: &FakeIndex) -> usize {
    let searches = daemon.heard("search");
    searches.iter().filter(|r| r.get("roots").is_some()).count()
}

/// Another window beside `h`'s, sharing its settings, listing `folder`.
fn beside(h: &Offscreen, folder: &std::path::Path) -> Offscreen {
    let mut other = Offscreen::new(h.ui(), shell::share_settings(h.app()));
    other.app().open(Location::local(folder));
    assert!(other.run_until(PATIENCE, |other| other.app().columns.listed(0)));
    idle(&mut other);
    other
}

/// Turns both windows until `done`; false on a timeout.
fn both_until(
    (a, b): (&mut Offscreen, &mut Offscreen),
    timeout: std::time::Duration,
    done: impl Fn(&Offscreen, &Offscreen) -> bool,
) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let worked = a.turn() | b.turn();
        if done(a, b) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        if !worked {
            a.wait(std::time::Duration::from_millis(20));
        }
    }
}

#[test]
fn a_request_the_daemon_forgets_is_estimated_again_and_restarted() {
    use super::indexing::Folder as State;
    use serde_json::{Value, json};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    hosted_in(
        MODULE,
        "columns",
        "a_request_the_daemon_forgets_is_estimated_again_and_restarted",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            // What the daemon holds of the folder: nothing, a paused request, a running one, or
            // the folder indexed. Its first request pauses, its second runs until the daemon
            // goes away without answering, and its third indexes the folder.
            let (nothing, queued, running, indexed) = (0, 1, 2, 3);
            let held = Arc::new(AtomicUsize::new(nothing));
            let cut = Arc::new(AtomicBool::new(false));
            let calls = AtomicUsize::new(0);
            let (state, gone, shared) = (held.clone(), cut.clone(), root.clone());
            let daemon = FakeIndex::serve(&socket, move |request| {
                let now = state.load(Ordering::SeqCst);
                match request["cmd"].as_str() {
                    Some("status") => {
                        let runs = match now == running {
                            true => json!([{"roots": [shared], "total_files": 2,
                                "total_bytes": 900, "done_files": 1, "done_bytes": 400}]),
                            false => json!([]),
                        };
                        let queued = match now == queued {
                            true => json!([[shared]]),
                            false => json!([]),
                        };
                        json!({"indexing": {"state": "idle", "indexed_files": 0,
                            "runs": runs, "queued": queued}})
                    }
                    Some("estimate") => {
                        let left = u64::from(now != indexed);
                        estimated(request, 2 * left, 900 * left)
                    }
                    Some("index_folders") => match calls.fetch_add(1, Ordering::SeqCst) {
                        0 => {
                            state.store(queued, Ordering::SeqCst);
                            json!({"state": "paused"})
                        }
                        1 => {
                            state.store(running, Ordering::SeqCst);
                            while !gone.load(Ordering::SeqCst) {
                                std::thread::sleep(std::time::Duration::from_millis(10));
                            }
                            state.store(nothing, Ordering::SeqCst);
                            Value::Null
                        }
                        _ => {
                            state.store(indexed, Ordering::SeqCst);
                            json!({"state": "idle", "indexed": 2, "remaining": 0})
                        }
                    },
                    _ => json!({"mode": "fts", "hits": []}),
                }
            });
            with_contents(&mut h, socket);
            let shown_indexed = std::cell::Cell::new(false);
            let watch = |h: &Offscreen| {
                let done = folder_state(h) == Some(State::Indexed);
                shown_indexed.set(shown_indexed.get() || done);
            };

            // 1. Asked while indexing is paused, the folder shows paused.
            open_k(&mut h);
            type_q(&mut h, "quarterly");
            assert!(h.run_until(PATIENCE, |h| folder_state(h) == Some(State::Paused)));

            // 2. The daemon restarts and forgets the paused request: the folder is estimated
            // again and indexes again, never shown indexed meanwhile.
            held.store(nothing, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| {
                watch(h);
                daemon.heard("index_folders").len() == 2 && following(h)
            }));

            // 3. It goes away again in the middle of the run, answering nothing: the same.
            cut.store(true, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| {
                watch(h);
                daemon.heard("index_folders").len() == 3
            }));
            assert!(!shown_indexed.get());

            // 4. Then the folder is indexed.
            assert!(h.run_until(PATIENCE, |h| folder_state(h) == Some(State::Indexed)));
            assert_eq!(daemon.heard("index_folders").len(), 3);
        },
    );
}

#[test]
fn two_windows_over_one_folder_index_it_once() {
    use super::indexing::Folder as State;
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    hosted_in(
        MODULE,
        "columns",
        "two_windows_over_one_folder_index_it_once",
        |mut h| {
            let folder = ready(&mut h);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            // Indexing the folder takes no time. Estimates say what is left as things stood
            // when asked; the first answers only once let go.
            let indexed = Arc::new(AtomicBool::new(false));
            let held = Arc::new(AtomicBool::new(true));
            let estimates = AtomicUsize::new(0);
            let (done, hold) = (indexed.clone(), held.clone());
            let daemon = FakeIndex::serve(&socket, move |request| match request["cmd"].as_str() {
                Some("status") => json!({"indexing": {"state": "idle", "indexed_files": 0}}),
                Some("estimate") => {
                    let left = u64::from(!done.load(Ordering::SeqCst));
                    if estimates.fetch_add(1, Ordering::SeqCst) == 0 {
                        while hold.load(Ordering::SeqCst) {
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                    }
                    estimated(request, 2 * left, 900 * left)
                }
                Some("index_folders") => {
                    done.store(true, Ordering::SeqCst);
                    json!({"state": "idle", "indexed": 2, "remaining": 0})
                }
                _ => json!({"mode": "fts", "hits": []}),
            });
            with_contents(&mut h, socket.clone());
            let mut other = beside(&h, folder.path());
            with_contents(&mut other, socket);

            // 1. The other window checks the folder: its estimate is on its way.
            open_k(&mut other);
            assert!(other.run_until(PATIENCE, |_| daemon.heard("estimate").len() == 1));

            // 2. This window checks it too, and indexes it.
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| folder_state(h) == Some(State::Indexed)));
            assert_eq!(daemon.heard("index_folders").len(), 1);

            // 3. The other window's estimate, from before, lands: the folder is indexed there
            // too, and nothing asks to index it again.
            held.store(false, Ordering::SeqCst);
            assert!(both_until((&mut h, &mut other), PATIENCE, |_, other| {
                folder_state(other) == Some(State::Indexed)
            }));
            assert!(!both_until((&mut h, &mut other), POLLS, |_, _| {
                daemon.heard("index_folders").len() > 1
            }));
        },
    );
}

#[test]
fn agreeing_in_one_window_moves_the_other_on() {
    use std::sync::{Arc, atomic::AtomicBool, atomic::Ordering};

    hosted_in(
        MODULE,
        "columns",
        "agreeing_in_one_window_moves_the_other_on",
        |mut h| {
            let folder = ready(&mut h);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            let released = Arc::new(AtomicBool::new(false));
            let daemon = FakeIndex::serve(
                &socket,
                Folder {
                    folder: resolved(&folder),
                    released: released.clone(),
                    left: super::indexing::LARGE + 1,
                    still: false,
                    here: 0,
                }
                .answer(),
            );
            with_contents(&mut h, socket.clone());
            let mut other = beside(&h, folder.path());
            with_contents(&mut other, socket);

            // 1. Both windows wait until the user agrees.
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_some()));
            open_k(&mut other);
            assert!(other.run_until(PATIENCE, |other| item(other, ":index").is_some()));

            // 2. Agreed in one, the folder indexes, and the other window's row goes too.
            press(&mut h, Key::Enter, Mods::default());
            assert!(both_until((&mut h, &mut other), PATIENCE, |h, other| {
                item(h, ":index").is_none()
                    && item(other, ":index").is_none()
                    && matches!(
                        folder_state(other),
                        Some(super::indexing::Folder::Indexing(_))
                    )
            }));
            assert!(!both_until((&mut h, &mut other), POLLS, |_, _| {
                daemon.heard("index_folders").len() > 1
            }));
            released.store(true, Ordering::SeqCst);
        },
    );
}

#[test]
fn a_resumed_run_counting_from_zero_still_refreshes_the_results() {
    use super::indexing::Folder as State;
    use serde_json::json;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    hosted_in(
        MODULE,
        "columns",
        "a_resumed_run_counting_from_zero_still_refreshes_the_results",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            // A run at 8 of 12 files, then paused, then resumed: counting from the start again,
            // a file a second, up to 4.
            let (running, paused) = (0, 1);
            let stage = Arc::new(AtomicUsize::new(running));
            let resumed = Arc::new(Mutex::new(std::time::Instant::now()));
            let (at, since, shared) = (stage.clone(), resumed.clone(), root.clone());
            let daemon = FakeIndex::serve(&socket, move |request| match request["cmd"].as_str() {
                Some("status") => {
                    let run = |done: u64| {
                        json!([{"roots": [shared], "total_files": 12, "total_bytes": 1200,
                            "done_files": done, "done_bytes": done * 100}])
                    };
                    let (runs, queued) = match at.load(Ordering::SeqCst) {
                        now if now == running => (run(8), json!([])),
                        now if now == paused => (json!([]), json!([[shared]])),
                        _ => {
                            let seconds = since.lock().unwrap().elapsed().as_secs();
                            (run((1 + seconds).min(4)), json!([]))
                        }
                    };
                    json!({"indexing": {"state": "running", "indexed_files": 0,
                        "runs": runs, "queued": queued}})
                }
                Some("estimate") => estimated(request, 4, 400),
                _ => json!({"mode": "fts", "hits": []}),
            });
            with_contents(&mut h, socket);
            open_k(&mut h);
            type_q(&mut h, "quarterly");
            settle(&mut h, None);
            assert!(h.run_until(PATIENCE, |h| matches!(
                folder_state(h),
                Some(State::Indexing(Some(run))) if run.done_files == 8
            )));
            stage.store(paused, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| folder_state(h) == Some(State::Paused)));
            idle(&mut h);

            // Resumed, the run counts its files from 0: the query is still searched again as
            // they finish.
            let before = folder_searches(&daemon);
            *resumed.lock().unwrap() = std::time::Instant::now();
            stage.store(2, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |_| folder_searches(&daemon) >= before + 2));
        },
    );
}

#[test]
fn an_alias_on_a_share_follows_the_run_of_the_folder_it_names() {
    use super::indexing::Folder as State;
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use strata_fs::adapters::{MountTable, mount_watch};

    hosted_in(
        MODULE,
        "columns",
        "an_alias_on_a_share_follows_the_run_of_the_folder_it_names",
        |mut h| {
            let folder = ready(&mut h);
            let base = std::path::PathBuf::from(resolved(&folder));
            let (real, share) = (base.join("real"), base.join("share"));
            std::fs::create_dir_all(&real).unwrap();
            std::fs::create_dir_all(&share).unwrap();
            let alias = share.join("alias");
            std::os::unix::fs::symlink(&real, &alias).unwrap();
            // The alias lies on a network share; the folder it names doesn't.
            mount_watch::publish_for_isolated_test(Some(MountTable::parse(format!(
                "1 0 8:1 / / rw - ext4 /dev/root rw\n900 1 0:90 / {} rw - nfs4 s:/e rw\n",
                share.display()
            ))));
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            // Another client's request for the folder, as the daemon resolves it: running,
            // then paused, then over.
            let (running, paused, over) = (0, 1, 2);
            let stage = Arc::new(AtomicUsize::new(running));
            let (at, named) = (stage.clone(), real.to_string_lossy().into_owned());
            let daemon = FakeIndex::serve(&socket, move |request| {
                let now = at.load(Ordering::SeqCst);
                match request["cmd"].as_str() {
                    Some("status") => {
                        let runs = match now == running {
                            true => json!([{"roots": [named], "total_files": 2,
                                "total_bytes": 900, "done_files": 1, "done_bytes": 400}]),
                            false => json!([]),
                        };
                        let queued = match now == paused {
                            true => json!([[named]]),
                            false => json!([]),
                        };
                        json!({"indexing": {"state": "running", "indexed_files": 0,
                            "runs": runs, "queued": queued}})
                    }
                    Some("estimate") => {
                        let left = u64::from(now != over);
                        estimated(request, 2 * left, 900 * left)
                    }
                    Some("index_folders") => json!({"state": "idle", "indexed": 2}),
                    _ => json!({"mode": "fts", "hits": []}),
                }
            });
            with_contents(&mut h, socket);
            h.app().open(Location::local(&alias));
            let listed = Location::local(&alias);
            assert!(h.run_until(PATIENCE, |h| {
                h.app().browser().location_at(0) == Some(listed.clone())
                    && h.app().columns.listed(0)
            }));
            idle(&mut h);

            // Ctrl+K over the alias follows the request for the folder it names: running,
            // paused, then over.
            open_k(&mut h);
            type_q(&mut h, "quarterly");
            assert!(h.run_until(PATIENCE, following));
            stage.store(paused, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| folder_state(h) == Some(State::Paused)));
            stage.store(over, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| folder_state(h) == Some(State::Indexed)));
            assert!(daemon.heard("index_folders").is_empty());
            // The daemon is asked about the folder as the column lists it.
            let asked = daemon.heard("estimate");
            assert_eq!(asked[0]["roots"], json!([alias.to_string_lossy()]));
        },
    );
}

#[test]
fn a_read_sent_before_the_folder_changed_is_dropped() {
    use super::indexing::Folder as State;
    use serde_json::json;
    use std::sync::{Arc, atomic::AtomicBool, atomic::Ordering};

    hosted_in(
        MODULE,
        "columns",
        "a_read_sent_before_the_folder_changed_is_dropped",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let away = tempfile::tempdir().unwrap();
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            // A run indexes the folder. Once `stale` is set, the next status read answers late,
            // still in time, and idle.
            let stale = Arc::new(AtomicBool::new(false));
            let answered = Arc::new(AtomicBool::new(false));
            let (slow, late, shared) = (stale.clone(), answered.clone(), root.clone());
            let daemon = FakeIndex::serve(&socket, move |request| match request["cmd"].as_str() {
                Some("status") if slow.swap(false, Ordering::SeqCst) => {
                    std::thread::sleep(std::time::Duration::from_millis(650));
                    late.store(true, Ordering::SeqCst);
                    json!({"indexing": {"state": "idle", "indexed_files": 0}})
                }
                Some("status") => json!({"indexing": {"state": "running", "indexed_files": 0,
                    "runs": [{"roots": [shared], "total_files": 2, "total_bytes": 900,
                        "done_files": 1, "done_bytes": 400}]}}),
                Some("estimate") => estimated(request, 0, 0),
                _ => json!({"mode": "fts", "hits": []}),
            });
            with_contents(&mut h, socket);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, following));

            // A progress read is on its way, slowly. (Waiting on GLib would wait for its answer.)
            stale.store(true, Ordering::SeqCst);
            let deadline = std::time::Instant::now() + PATIENCE;
            while stale.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
                h.turn();
                h.wait(std::time::Duration::from_millis(5));
            }
            // Meanwhile the column lists another folder, which Contents opens over (as Tab back
            // to it does), then this one again, where a fresh read finds the run.
            let sent = std::time::Instant::now();
            let places = [away.path(), folder.path()].map(Location::local);
            h.runtime().update(move |a, _| {
                for place in places {
                    a.open(place.clone());
                    assert_eq!(a.browser().location_at(0), Some(place));
                    super::contents::opened(a);
                }
            });
            assert!(
                h.run_until(PATIENCE, following),
                "{:?} in {:?}",
                folder_state(&h),
                h.app().palette.contents.indexing.folder()
            );
            assert!(
                !answered.load(Ordering::SeqCst),
                "the folder came back {:?} after the old read was sent: after it answered",
                sent.elapsed()
            );

            // The old read answers that nothing runs: the folder still indexes, read on.
            assert!(h.run_until(PATIENCE, |_| answered.load(Ordering::SeqCst)));
            let reads = daemon.heard("status").len();
            assert!(!h.run_until(POLLS, |h| folder_state(h) == Some(State::Indexed)));
            assert!(following(&h) && daemon.heard("status").len() > reads);
        },
    );
}

#[test]
fn an_exact_search_cut_off_while_the_daemon_was_away_settles_on_a_refresh() {
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };
    use strata_components::search_palette::Phase;

    hosted_in(
        MODULE,
        "columns",
        "an_exact_search_cut_off_while_the_daemon_was_away_settles_on_a_refresh",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            // A run indexes the folder, a file more each read; a search finds a passage there.
            let reads = Arc::new(AtomicU64::new(0));
            let answer = Arc::new(move |request: &Request| match request["cmd"].as_str() {
                Some("status") => {
                    let done = reads.fetch_add(1, Ordering::SeqCst) % 90 + 1;
                    json!({"indexing": {"state": "running", "indexed_files": 0,
                        "runs": [{"roots": [root], "total_files": 100, "total_bytes": 10_000,
                            "done_files": done, "done_bytes": done * 100}]}})
                }
                Some("estimate") => estimated(request, 100, 10_000),
                Some("search") => {
                    json!({"mode": "fts", "hits": [{"path": format!("{root}/note.md"),
                    "kind": "text", "score": 0.5, "snippet": "the <mark>quarterly</mark> figures"}]})
                }
                _ => json!({}),
            });
            let serve = |socket: &std::path::Path| {
                let answer = answer.clone();
                FakeIndex::serve(socket, move |request| answer(request))
            };
            let daemon = serve(&socket);
            with_contents(&mut h, socket.clone());
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, following));

            // The daemon goes away: the query's exact search finds it gone, before its hybrid
            // search runs.
            drop(daemon);
            std::fs::remove_file(&socket).unwrap();
            type_q(&mut h, "quarterly");
            let offline = tr("media-index is not running.\nStart it to search inside files.");
            assert!(h.run_until(PATIENCE, |h| {
                h.app().palette.state.phase() == Some(Phase::Error(offline.clone()))
            }));

            // Back, the run's progress searches the query again, and that answer is its last.
            let _daemon = serve(&socket);
            assert!(
                h.run_until(PATIENCE, |h| {
                    let state = &h.app().palette.state;
                    !state.busy() && !results(state).is_empty()
                }),
                "busy {}, {} results",
                h.app().palette.state.busy(),
                results(&h.app().palette.state).len()
            );
        },
    );
}

#[test]
fn an_open_folder_menu_follows_its_requests_and_a_refused_removal_says_so() {
    use serde_json::json;
    use std::sync::{Arc, atomic::AtomicBool, atomic::Ordering};

    hosted_in(
        MODULE,
        "columns",
        "an_open_folder_menu_follows_its_requests_and_a_refused_removal_says_so",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            // A request covers the folder while `covered`; the daemon refuses to remove it while
            // `refusing`.
            let covered = Arc::new(AtomicBool::new(false));
            let refusing = Arc::new(AtomicBool::new(false));
            let (running, refuse, shared) = (covered.clone(), refusing.clone(), root.clone());
            let daemon = FakeIndex::serve(&socket, move |request| match request["cmd"].as_str() {
                Some("estimate") => estimated(request, 0, 0),
                Some("search") => json!({"mode": "fts", "hits": []}),
                Some("remove_root") if refuse.load(Ordering::SeqCst) => json!({"ok": false,
                    "error": {"code": "busy", "message": "a request covers the folder"}}),
                Some("remove_root") => json!({"root_path": shared}),
                _ => {
                    let runs = match running.load(Ordering::SeqCst) {
                        true => json!([{"roots": [shared], "scanning": true}]),
                        false => json!([]),
                    };
                    json!({"indexing": {"state": "idle", "indexed_files": 1, "roots": [shared],
                        "runs": runs}})
                }
            });
            with_contents(&mut h, socket);
            let remove = |h: &Offscreen| {
                let model = h.app().palette.menu.model();
                model.map(|model| model.sections[0].items[0].enabled)
            };
            let folder_row = format!(":folder:{root}");
            let open_menu = |h: &mut Offscreen| {
                let at = ids(h).iter().position(|id| *id == folder_row).unwrap();
                rclick(h, &format!("palette-option-{at}"));
            };
            open_k(&mut h);
            press(&mut h, Key::Text("i".into()), ctrl());
            assert!(h.run_until(PATIENCE, |h| item(h, &folder_row).is_some()));

            // 1. A request comes to cover the folder while its menu is open: the menu no longer
            // offers to remove it.
            open_menu(&mut h);
            assert_eq!(remove(&h), Some(true));
            covered.store(true, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| remove(h) == Some(false)));
            press(&mut h, Key::Escape, Mods::default());
            covered.store(false, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| item(h, ":run:0").is_none()));

            // 2. The daemon refuses a removal the details saw no request for yet: they say so.
            refusing.store(true, Ordering::SeqCst);
            open_menu(&mut h);
            assert_eq!(remove(&h), Some(true));
            let (x, y) = middle(&h, "palette-menu-item-remove-from-index");
            h.runtime().pointer_move(x, y);
            h.runtime().pointer_down(x, y);
            h.runtime().pointer_up(x, y);
            let note = tr("Not removed: media-index was indexing this folder");
            assert!(h.run_until(PATIENCE, |h| {
                item(h, ":refused").is_some_and(|refused| refused.label == note)
            }));
            assert_eq!(daemon.heard("remove_root").len(), 1);
        },
    );
}
