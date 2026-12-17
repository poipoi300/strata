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

mod column_contents;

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
                super::thumbs::replace(a, &[b_item], g, 0..0);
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

/// A request a stand-in media-index holds.
#[derive(Clone, Debug)]
struct Job {
    id: u64,
    roots: Vec<String>,
    state: &'static str,
    scanning: bool,
    total: (u64, u64),
    done: (u64, u64),
    error: Option<String>,
    /// Asked with the fields Strata asks with: an ask from Strata may join it.
    joinable: bool,
}

impl Job {
    fn unfinished(&self) -> bool {
        matches!(self.state, "waiting" | "running" | "paused")
    }

    fn wire(&self) -> serde_json::Value {
        serde_json::json!({"request": self.id, "roots": self.roots, "state": self.state,
            "scanning": self.scanning, "total_files": self.total.0, "total_bytes": self.total.1,
            "done_files": self.done.0, "done_bytes": self.done.1, "error": self.error})
    }
}

/// What a stand-in media-index holds, as its index-requests protocol has it: requests run one at
/// a time in the order they came in, a new one asks for consent or joins an unfinished one for
/// the same folders, a pause queues them and a restart forgets them. It still answers what
/// older clients ask (`estimate`, an `index_folders` that waits). Tests move requests on.
struct Daemon {
    instance: u64,
    last: u64,
    jobs: Vec<Job>,
    paused: bool,
    /// What is left to index in each resolved folder; `everywhere` in the others.
    left: std::collections::HashMap<String, (u64, u64)>,
    everywhere: (u64, u64),
    /// The daemon user's home.
    home: Option<std::path::PathBuf>,
    /// A folder the daemon treats as a network share.
    network: Option<std::path::PathBuf>,
    /// The folders it indexes (`status.roots`).
    roots: Vec<String>,
    /// While set, asks to index wait.
    hold_asks: bool,
    /// While set, status reads wait.
    hold_reads: bool,
    /// How long each status read takes.
    read_delay: std::time::Duration,
    /// Status reads left to answer nothing.
    unanswered: u32,
    /// Asks to index, or estimates, left to answer nothing.
    dropped: u32,
    /// The next status read answers late, from before any request; then `stale_answered`.
    stale: bool,
    stale_answered: bool,
    /// The daemon restarts after each ask to index.
    crashy: bool,
    /// Asks to index left to refuse as the daemon shuts down; after the last, it is back,
    /// restarted.
    shutting_down: u32,
    /// Socket path to unlink synchronously as the last `shutting_down` or cut-off ask stops the
    /// daemon, so the next ask is guaranteed to find it offline.
    unlink_on_stop: Option<std::path::PathBuf>,
    /// Asks to index left to refuse with an error.
    refusing: u32,
    /// An alias each ask to index finds naming the other of two folders.
    moving: Option<(std::path::PathBuf, [std::path::PathBuf; 2])>,
    /// The request that finishes one more file at each status read.
    ticking: Option<u64>,
    /// An identical request starts while the next ask with `confirm` is estimated, finding this
    /// left to index: the ask joins it.
    racing: Option<(u64, u64)>,
}

/// A folder as media-index resolves it.
fn canonical(path: &str) -> String {
    std::fs::canonicalize(path).map_or_else(
        |_| path.to_owned(),
        |path| path.to_string_lossy().into_owned(),
    )
}

fn root_set(roots: &[String]) -> std::collections::BTreeSet<String> {
    roots.iter().cloned().collect()
}

fn refused(code: &str, message: &str) -> serde_json::Value {
    serde_json::json!({"ok": false, "error": {"code": code, "message": message}})
}

impl Daemon {
    fn left_in(&self, roots: &[String]) -> (u64, u64) {
        let left = roots
            .iter()
            .map(|root| *self.left.get(root).unwrap_or(&self.everywhere));
        left.fold((0, 0), |(files, bytes), (f, b)| (files + f, bytes + b))
    }

    fn job(&mut self, id: u64) -> &mut Job {
        self.jobs.iter_mut().find(|job| job.id == id).unwrap()
    }

    /// The next waiting request takes its turn, unless one runs or indexing is paused.
    fn start_next(&mut self) {
        if self.paused || self.jobs.iter().any(|job| job.state == "running") {
            return;
        }
        if let Some(job) = self.jobs.iter_mut().find(|job| job.state == "waiting") {
            job.state = "running";
        }
    }

    /// Another client's request for `roots`, as it would be made now.
    fn add(&mut self, roots: &[&str]) -> u64 {
        self.last += 1;
        let state = if self.paused { "paused" } else { "waiting" };
        self.jobs.push(Job {
            id: self.last,
            roots: roots.iter().map(|root| (*root).to_owned()).collect(),
            state,
            scanning: !self.paused,
            total: (0, 0),
            done: (0, 0),
            error: None,
            joinable: true,
        });
        self.start_next();
        self.last
    }

    /// Request `id` found `total` files and bytes to index, and has done `done` of them.
    fn progress(&mut self, id: u64, done: (u64, u64), total: (u64, u64)) {
        let job = self.job(id);
        (job.state, job.scanning, job.done, job.total) = ("running", false, done, total);
    }

    fn end(&mut self, id: u64) {
        let job = self.job(id);
        (job.state, job.scanning, job.done) = ("done", false, job.total);
        let roots = job.roots.clone();
        for root in roots {
            self.left.insert(root.clone(), (0, 0));
            if !self.roots.contains(&root) {
                self.roots.push(root);
            }
        }
        self.start_next();
    }

    fn fail(&mut self, id: u64, error: &str) {
        let job = self.job(id);
        (job.state, job.scanning, job.error) = ("failed", false, Some(error.to_owned()));
        self.start_next();
    }

    fn pause(&mut self) {
        self.paused = true;
        for job in self.jobs.iter_mut().filter(|job| job.unfinished()) {
            (job.state, job.scanning) = ("paused", false);
        }
    }

    /// Paused requests run again in order, walking anew.
    fn resume(&mut self) {
        self.paused = false;
        for job in self.jobs.iter_mut().filter(|job| job.state == "paused") {
            (job.state, job.scanning, job.total, job.done) = ("waiting", true, (0, 0), (0, 0));
        }
        self.start_next();
    }

    /// The moving alias names the other folder.
    fn flip(&mut self) {
        let Some((alias, folders)) = &self.moving else {
            return;
        };
        let to = match std::fs::read_link(alias) {
            Ok(now) if now == folders[0] => &folders[1],
            _ => &folders[0],
        };
        let _ = std::fs::remove_file(alias);
        std::os::unix::fs::symlink(to, alias).unwrap();
    }

    fn restart(&mut self) {
        (self.instance, self.last, self.paused) = (self.instance + 1, 0, false);
        self.jobs.clear();
    }

    fn status(&mut self) -> serde_json::Value {
        use serde_json::json;

        // A request whose walk finds nothing to index ends.
        let empty = self.jobs.iter().filter(|job| {
            job.state == "running" && job.scanning && self.left_in(&job.roots) == (0, 0)
        });
        let empty: Vec<u64> = empty.map(|job| job.id).collect();
        empty.into_iter().for_each(|id| self.end(id));
        if let Some(id) = self.ticking {
            let job = self.job(id);
            job.done.0 = job.done.0 % 90 + 1;
            job.done.1 = job.done.0 * 100;
        }
        let runs: Vec<_> = self
            .jobs
            .iter()
            .filter(|job| matches!(job.state, "waiting" | "running"))
            .map(|job| {
                let mut run = job.wire();
                run["state"] = "running".into();
                run
            })
            .collect();
        let paused = self.jobs.iter().filter(|job| job.state == "paused");
        let queued: Vec<_> = paused.map(|job| job.roots.clone()).collect();
        let state = match (self.paused, runs.is_empty()) {
            (true, _) => "paused",
            (false, false) => "running",
            (false, true) => "idle",
        };
        let requests: Vec<_> = self.jobs.iter().map(Job::wire).collect();
        json!({"indexing": {"state": state, "indexed_files": 0, "roots": self.roots,
            "runs": runs, "queued": queued, "requests": requests,
            "instance": format!("instance-{}", self.instance)}})
    }

    fn cautions(&self, roots: &[String], bytes: u64, above: u64) -> Vec<&'static str> {
        let home = self
            .home
            .as_ref()
            .map(|home| canonical(&home.to_string_lossy()));
        let network = self
            .network
            .as_ref()
            .map(|network| canonical(&network.to_string_lossy()));
        let checks = [
            ("root", roots.iter().any(|root| root == "/")),
            ("home", home.is_some_and(|home| roots.contains(&home))),
            (
                "network",
                network.is_some_and(|network| roots.contains(&network)),
            ),
            ("size", bytes > above),
        ];
        checks
            .iter()
            .filter(|check| check.1)
            .map(|check| check.0)
            .collect()
    }

    /// An ask to index `roots`, resolved: the reply, and the request it names.
    fn ask(&mut self, roots: Vec<String>, request: &Request) -> (serde_json::Value, Option<u64>) {
        use serde_json::json;

        let wanted = root_set(&roots);
        let joined = self
            .jobs
            .iter()
            .find(|job| job.joinable && job.unfinished() && root_set(&job.roots) == wanted);
        if let Some(job) = joined {
            let reply = json!({"request": job.id, "state": job.state, "roots": job.roots,
                "joined": true});
            return (reply, Some(job.id));
        }
        let (files, bytes) = self.left_in(&roots);
        let confirm = request.get("confirm");
        if let Some(confirm) = confirm {
            let Some(above) = confirm["above_bytes"].as_u64() else {
                return (refused("invalid_request", "above_bytes"), None);
            };
            if let Some(found) = self.racing.take() {
                for root in &roots {
                    self.left.insert(root.clone(), found);
                }
                let refs: Vec<&str> = roots.iter().map(String::as_str).collect();
                let id = self.add(&refs);
                let reply = json!({"request": id, "state": "waiting", "roots": roots,
                    "joined": true, "pending_files": files, "pending_bytes": bytes});
                return (reply, Some(id));
            }
            let confirmed = request["confirmed_roots"].as_array().map(|confirmed| {
                let roots = confirmed.iter().filter_map(serde_json::Value::as_str);
                roots
                    .map(str::to_owned)
                    .collect::<std::collections::BTreeSet<_>>()
            });
            let why = self.cautions(&roots, bytes, above);
            if confirmed != Some(wanted) && !why.is_empty() {
                let reply = json!({"state": "needs_consent", "why": why, "roots": roots,
                    "pending_files": files, "pending_bytes": bytes});
                return (reply, None);
            }
        }
        let refs: Vec<&str> = roots.iter().map(String::as_str).collect();
        let id = self.add(&refs);
        let mut reply = json!({"request": id, "state": "waiting", "roots": roots,
            "joined": false});
        if confirm.is_some() {
            reply["pending_files"] = files.into();
            reply["pending_bytes"] = bytes.into();
        }
        (reply, Some(id))
    }
}

#[derive(Clone)]
struct Spec(std::sync::Arc<std::sync::Mutex<Daemon>>);

impl Spec {
    /// A daemon with two files of 900 bytes left to index in every folder.
    fn new() -> Self {
        Self(std::sync::Arc::new(std::sync::Mutex::new(Daemon {
            instance: 1,
            last: 0,
            jobs: Vec::new(),
            paused: false,
            left: std::collections::HashMap::new(),
            everywhere: (2, 900),
            home: None,
            network: None,
            roots: Vec::new(),
            hold_asks: false,
            hold_reads: false,
            read_delay: std::time::Duration::ZERO,
            unanswered: 0,
            dropped: 0,
            stale: false,
            stale_answered: false,
            crashy: false,
            shutting_down: 0,
            unlink_on_stop: None,
            refusing: 0,
            moving: None,
            ticking: None,
            racing: None,
        })))
    }

    fn with<T>(&self, change: impl FnOnce(&mut Daemon) -> T) -> T {
        change(&mut self.0.lock().unwrap())
    }

    fn wait_while(&self, held: impl Fn(&Daemon) -> bool) {
        while self.with(|daemon| held(daemon)) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// The daemon on `socket`, its searches answered by `search`.
    fn serve(
        &self,
        socket: &std::path::Path,
        search: impl Fn(&Request) -> serde_json::Value + Send + Sync + 'static,
    ) -> FakeIndex {
        let spec = self.clone();
        FakeIndex::serve(socket, move |request| match request["cmd"].as_str() {
            Some("search") => search(request),
            _ => spec.answer(request),
        })
    }

    fn answer(&self, request: &Request) -> serde_json::Value {
        use serde_json::json;

        if request["cmd"] == "index_folders" {
            self.with(Daemon::flip);
        }
        let roots: Vec<String> = request["roots"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .map(canonical)
            .collect();
        let asking = matches!(request["cmd"].as_str(), Some("estimate" | "index_folders"));
        let (dropped, unlink) = if asking {
            self.with(|daemon| {
                if daemon.dropped == 0 {
                    return (false, None);
                }
                daemon.dropped -= 1;
                let unlink = (daemon.dropped == 0)
                    .then(|| daemon.unlink_on_stop.take())
                    .flatten();
                (true, unlink)
            })
        } else {
            (false, None)
        };
        if let Some(socket) = unlink {
            let _ = std::fs::remove_file(socket);
        }
        if dropped {
            return serde_json::Value::Null;
        }
        match request["cmd"].as_str() {
            Some("status") => self.status(),
            Some("estimate") => {
                let (files, bytes) = self.with(|daemon| daemon.left_in(&roots));
                json!({"roots": roots, "total_files": files, "total_bytes": bytes,
                    "pending_files": files, "pending_bytes": bytes})
            }
            Some("index_folders") => self.index_folders(roots, request),
            Some("pause") => {
                self.with(Daemon::pause);
                json!({})
            }
            Some("resume") => {
                self.with(Daemon::resume);
                json!({})
            }
            _ => json!({}),
        }
    }

    fn status(&self) -> serde_json::Value {
        let (skip, delay, stale) = self.with(|daemon| {
            let skip = daemon.unanswered > 0;
            daemon.unanswered = daemon.unanswered.saturating_sub(1);
            (skip, daemon.read_delay, std::mem::take(&mut daemon.stale))
        });
        if skip {
            return serde_json::Value::Null;
        }
        if stale {
            let before = serde_json::json!({"indexing": {"state": "idle", "indexed_files": 0,
                "requests": [], "instance": self.with(|daemon| format!("instance-{}", daemon.instance))}});
            std::thread::sleep(std::time::Duration::from_millis(650));
            self.with(|daemon| daemon.stale_answered = true);
            return before;
        }
        self.wait_while(|daemon| daemon.hold_reads);
        std::thread::sleep(delay);
        self.with(Daemon::status)
    }

    fn index_folders(&self, roots: Vec<String>, request: &Request) -> serde_json::Value {
        use serde_json::{Value, json};

        let wait = request.get("wait").and_then(Value::as_bool).unwrap_or(true);
        let confirming =
            request.get("confirm").is_some() || request.get("confirmed_roots").is_some();
        if wait && confirming {
            return refused("invalid_request", "confirm asks for wait false");
        }
        let (shutting, unlink) = self.with(|daemon| {
            if daemon.shutting_down == 0 {
                return (false, None);
            }
            daemon.shutting_down -= 1;
            let unlink = if daemon.shutting_down == 0 {
                daemon.restart();
                daemon.unlink_on_stop.take()
            } else {
                None
            };
            (true, unlink)
        });
        if let Some(socket) = unlink {
            let _ = std::fs::remove_file(socket);
        }
        if shutting {
            return refused("shutting_down", "media-index is stopping");
        }
        let refusing = self.with(|daemon| {
            let refusing = daemon.refusing > 0;
            daemon.refusing = daemon.refusing.saturating_sub(1);
            refusing
        });
        if refusing {
            return refused("invalid_request", "not a folder");
        }
        self.wait_while(|daemon| daemon.hold_asks);
        let (reply, id, instance, crashy) = self.with(|daemon| {
            let (reply, id) = daemon.ask(roots, request);
            (reply, id, daemon.instance, daemon.crashy)
        });
        if crashy {
            if wait {
                std::thread::sleep(std::time::Duration::from_millis(700));
                self.with(Daemon::restart);
                return Value::Null;
            }
            self.with(Daemon::restart);
            return reply;
        }
        let Some(id) = id.filter(|_| wait) else {
            return reply;
        };
        loop {
            let ended = self.with(|daemon| {
                if daemon.instance != instance {
                    return Some(Value::Null);
                }
                let job = daemon.job(id);
                match job.state {
                    "done" => Some(json!({"state": "idle"})),
                    "paused" => Some(json!({"state": "paused"})),
                    "failed" => Some(refused("failed", job.error.as_deref().unwrap_or_default())),
                    _ => None,
                }
            });
            if let Some(ended) = ended {
                return ended;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

/// Searches that find nothing.
fn nothing(_: &Request) -> serde_json::Value {
    serde_json::json!({"mode": "fts", "hits": []})
}

/// A passage in `path`.
fn passage(path: String) -> serde_json::Value {
    serde_json::json!({"path": path, "kind": "text", "score": 0.5,
        "snippet": "the <mark>quarterly</mark> figures"})
}

/// The asks to index `daemon` heard.
fn asks(daemon: &FakeIndex) -> Vec<Request> {
    daemon.heard("index_folders")
}

/// The requests `spec` holds, as `(id, state)`.
fn jobs(spec: &Spec) -> Vec<(u64, &'static str)> {
    spec.with(|daemon| daemon.jobs.iter().map(|job| (job.id, job.state)).collect())
}

/// An ask to index `listed` as the protocol has it, confirming `confirmed` if any.
fn ask_for(listed: &std::path::Path, confirmed: Option<&str>) -> Request {
    let mut ask = serde_json::json!({"cmd": "index_folders", "roots": [listed], "wait": false,
        "confirm": {"above_bytes": super::indexing::LARGE}});
    if let Some(confirmed) = confirmed {
        ask["confirmed_roots"] = serde_json::json!([confirmed]);
    }
    ask
}

/// Searches: an exact one finds one PDF page, and a hybrid one adds another page of that PDF, another passage of the first page and an audio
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
            // The folder is indexed.
            let spec = Spec::new();
            spec.with(|d| d.everywhere = (0, 0));
            let _daemon = spec.serve(&socket, quarterly(served.0, served.1, served.2));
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

/// Searches in the folder they are sent find `here` passages there; anywhere finds two of
/// `folder`'s and one in another folder.
fn notes(folder: String, here: usize) -> impl Fn(&Request) -> serde_json::Value + Send + Sync {
    move |request| {
        let hits: Vec<_> = match request["roots"][0].as_str() {
            Some(within) => (0..here)
                .map(|n| passage(format!("{within}/note{n}.md")))
                .collect(),
            None => {
                let mut hits: Vec<_> = (0..2)
                    .map(|n| passage(format!("{folder}/note{n}.md")))
                    .collect();
                hits.push(passage("/elsewhere/notes.md".to_owned()));
                hits
            }
        };
        serde_json::json!({"mode": "fts", "hits": hits})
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

/// `spec` serving Contents mode in `h`, searches answered by `search`: the daemon, and the
/// folder holding its socket.
fn serving(
    h: &mut Offscreen,
    spec: &Spec,
    search: impl Fn(&Request) -> serde_json::Value + Send + Sync + 'static,
) -> (FakeIndex, tempfile::TempDir) {
    let sockets = tempfile::tempdir().unwrap();
    let socket = sockets.path().join("index.sock");
    let daemon = spec.serve(&socket, search);
    with_contents(h, socket);
    (daemon, sockets)
}

fn socket_in(sockets: &tempfile::TempDir) -> std::path::PathBuf {
    sockets.path().join("index.sock")
}

fn item(h: &Offscreen, id: &str) -> Option<PaletteItem> {
    let items = h.app().palette.state.items();
    items.iter().find(|item| item.id == id).cloned()
}

/// Whether the folder's heading says `detail`, with `progress` on its track.
fn heading(h: &Offscreen, detail: &str, progress: Option<f32>) -> bool {
    item(h, ":here")
        .is_some_and(|here| here.detail == detail && here.kind == RowKind::Heading { progress })
}

/// Long enough for Contents mode to read the daemon's progress twice.
const POLLS: std::time::Duration = std::time::Duration::from_millis(1200);

/// `folder` as media-index stores it.
fn resolved(folder: &tempfile::TempDir) -> String {
    let path = std::fs::canonicalize(folder.path()).unwrap();
    path.to_string_lossy().into_owned()
}

/// `h`'s column lists `folder`.
fn list(h: &mut Offscreen, folder: &std::path::Path) {
    let listed = Location::local(folder);
    h.app().open(listed.clone());
    assert!(h.run_until(PATIENCE, |h| {
        h.app().browser().location_at(0) == Some(listed.clone()) && h.app().columns.listed(0)
    }));
    idle(h);
}

#[test]
fn ctrl_k_contents_indexes_its_folder_and_lists_the_folders_results_first() {
    use strata_components::search_palette::Phase;
    use strata_fs::services::content_search::IndexRun;

    hosted_in(
        MODULE,
        "columns",
        "ctrl_k_contents_indexes_its_folder_and_lists_the_folders_results_first",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let spec = Spec::new();
            let (daemon, _sockets) = serving(&mut h, &spec, notes(root.clone(), 10));

            // 1. Ctrl+K asks media-index to index the folder the column lists, without waiting,
            // and follows the request it names: the heading says how far it has got in files
            // and bytes.
            open_k(&mut h);
            assert!(contents_open(&h));
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            assert_eq!(asks(&daemon), [ask_for(folder.path(), None)]);
            spec.with(|d| d.progress(1, (1, 400), (2, 900)));
            let run = IndexRun {
                roots: vec![root.clone().into()],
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

            // Closed, Ctrl+K searches nothing: the folder jump doesn't read the daemon.
            close_k(&mut h);
            assert!(!contents_open(&h));
            press(&mut h, Key::Command('k'), ctrl_shift());
            assert!(super::jump::is_open(h.app()));
            let reads = daemon.heard("status").len();
            assert!(!h.run_until(POLLS, |_| false));
            assert_eq!(daemon.heard("status").len(), reads);
            close_k(&mut h);
            // Opened again, it joins the same request.
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| ids(h) == [":here", ":type"]
                && asks(&daemon).len() == 2));
            assert_eq!(jobs(&spec), [(1, "running")]);

            // 2. The folder's first eight results come first, then the rest anywhere else,
            // each with its path for the passage pane.
            type_q(&mut h, "quarterly");
            // The final query's last answer, not one for a prefix of it.
            assert!(h.run_until(PATIENCE, |h| {
                item(h, ":elsewhere").is_some() && !h.app().palette.state.busy()
            }));
            let notes =
                |range: std::ops::Range<usize>| range.map(|n| format!("{root}/note{n}.md#"));
            let mut expected = vec![":here".to_owned()];
            expected.extend(notes(0..8));
            expected.extend([":more", ":elsewhere", "/elsewhere/notes.md#"].map(str::to_owned));
            assert_eq!(ids(&h), expected);
            let first = &results(&h.app().palette.state)[0];
            assert_eq!(first.path.as_deref(), Some(&*format!("{root}/note0.md")));
            let mode = h.app().palette.state.mode().cloned().unwrap();
            assert_eq!(
                (mode.details, mode.info),
                (Some(tr("Passage")), Some(tr("Index details")))
            );
            let searched = daemon.heard("search");
            assert!(
                searched
                    .iter()
                    .any(|r| r["roots"] == serde_json::json!([root]))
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

            // 4. Once its request is done, the heading's progress goes and the query is searched
            // again.
            let before = daemon.heard("search").len();
            spec.with(|d| d.end(1));
            assert!(h.run_until(PATIENCE, |h| {
                heading(h, "", None) && daemon.heard("search").len() > before
            }));
            close_k(&mut h);

            // 5. Opened again over the indexed folder, the daemon walks it anew and finds nothing
            // to index: the folder shows indexed meanwhile, and an empty query says what to type.
            // Nothing is estimated.
            open_k(&mut h);
            let words = tr("Type to search inside files indexed by media-index");
            assert!(h.run_until(PATIENCE, |h| {
                h.app().palette.state.phase() == Some(Phase::NoResults(words.clone()))
                    && jobs(&spec) == [(1, "done"), (2, "done")]
            }));
            idle(&mut h);
            assert_eq!(asks(&daemon).len(), 3);
            assert!(daemon.heard("estimate").is_empty());
        },
    );
}

#[test]
fn a_large_folder_waits_until_the_user_agrees_once_a_session() {
    use strata_core::i18n::{count_u64, file_size};

    hosted_in(
        MODULE,
        "columns",
        "a_large_folder_waits_until_the_user_agrees_once_a_session",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let spec = Spec::new();
            let large = super::indexing::LARGE + 1;
            spec.with(|d| d.left.insert(root.clone(), (2, large)));
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);

            // 1. More than 30 GB to index: the daemon asks first, and the folder waits, saying
            // so, with the action to start.
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_some()));
            assert_eq!(item(&h, ":here").map(|i| i.detail), Some(tr("Not indexed")));
            let agree = item(&h, ":index").unwrap();
            let name = folder
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            assert_eq!(agree.kind, RowKind::Action);
            assert_eq!(
                agree.label,
                rust_i18n::t!(
                    "Index %{files} (%{size}) in %{folder}",
                    files = count_u64("files", 2),
                    size = file_size(large),
                    folder = name
                )
            );
            assert_eq!(
                agree.detail,
                tr("A large folder: indexing may take a long time")
            );

            // 2. Meanwhile nothing starts.
            assert!(jobs(&spec).is_empty());
            assert_eq!(asks(&daemon), [ask_for(folder.path(), None)]);

            // 3. Enter on it asks again, confirming the folder as the daemon named it: the
            // request starts, and the palette stays.
            press(&mut h, Key::Enter, Mods::default());
            assert!(h.app().palette.state.is_open());
            assert!(h.run_until(PATIENCE, |h| {
                jobs(&spec) == [(1, "running")] && item(h, ":index").is_none()
            }));
            assert_eq!(
                asks(&daemon).last(),
                Some(&ask_for(folder.path(), Some(&root)))
            );
            spec.with(|d| d.end(1));
            assert!(h.run_until(PATIENCE, |h| {
                folder_state(h) == Some(super::indexing::Folder::Indexed)
            }));
            close_k(&mut h);

            // 4. Agreed once, the folder indexes without asking the user again this session: the
            // daemon names the folders the user agreed to, and they are confirmed at once.
            spec.with(|d| d.left.insert(root.clone(), (2, large)));
            let before = asks(&daemon).len();
            let asked_user = std::cell::Cell::new(false);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| {
                asked_user.set(asked_user.get() || item(h, ":index").is_some());
                jobs(&spec).len() == 2
            }));
            assert_eq!(
                asks(&daemon)[before..],
                [
                    ask_for(folder.path(), None),
                    ask_for(folder.path(), Some(&root))
                ]
            );
            assert!(!asked_user.get());
        },
    );
}

#[test]
fn a_waiting_folder_reads_on_without_asking_again() {
    hosted_in(
        MODULE,
        "columns",
        "a_waiting_folder_reads_on_without_asking_again",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let spec = Spec::new();
            spec.with(|d| d.left.insert(root.clone(), (2, super::indexing::LARGE + 1)));
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_some()));

            // 1. While the row shows and nothing changes, the daemon is read on, never asked
            // again: each ask would walk the whole folder.
            let reads = daemon.heard("status").len();
            assert!(!h.run_until(std::time::Duration::from_secs(5), |_| {
                asks(&daemon).len() > 1
            }));
            assert!(daemon.heard("status").len() >= reads + 2);
            assert_eq!(asks(&daemon), [ask_for(folder.path(), None)]);

            // 2. Another client starts indexing the folder: seen, it has the folder asked once
            // more, which joins it. The row goes, and the request is followed.
            spec.with(|d| {
                let id = d.add(&[&root]);
                d.progress(id, (1, 400), (2, 900));
            });
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_none() && following(h)));
            assert_eq!(asks(&daemon).len(), 2);
        },
    );
}

/// Searches in `folder` find a passage once `spec` indexed it, none before, as things stood when
/// sent; with `slow` set, the next hybrid one there answers late, setting `late` as it does.
/// Anywhere finds one passage elsewhere.
#[derive(Clone, Default)]
struct Late {
    slow: std::sync::Arc<std::sync::atomic::AtomicBool>,
    late: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Late {
    fn search(
        self,
        spec: Spec,
        folder: String,
    ) -> impl Fn(&Request) -> serde_json::Value + Send + Sync {
        use std::sync::atomic::Ordering;

        move |request| {
            let here = request.get("roots").is_some();
            let indexed = spec.with(|d| d.roots.contains(&folder));
            let slow =
                here && request["mode"] == "hybrid" && self.slow.swap(false, Ordering::SeqCst);
            let hits: Vec<_> = match here {
                true if indexed => vec![passage(format!("{folder}/note.md"))],
                true => Vec::new(),
                false => vec![passage("/elsewhere/notes.md".to_owned())],
            };
            if slow {
                std::thread::sleep(std::time::Duration::from_millis(800));
                self.late.store(true, Ordering::SeqCst);
            }
            serde_json::json!({"mode": "hybrid", "hits": hits})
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
            let spec = Spec::new();
            let late = Late::default();
            late.slow.store(true, Ordering::SeqCst);
            let search = late.clone().search(spec.clone(), root.clone());
            let (_daemon, _sockets) = serving(&mut h, &spec, search);

            // The folder indexes while the query's hybrid search, sent before, is on its way.
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            type_q(&mut h, "quarterly");
            assert!(h.run_until(PATIENCE, |_| !late.slow.load(Ordering::SeqCst)));
            spec.with(|d| d.end(1));
            // Once it lands, the query is searched again and finds what was indexed.
            assert!(h.run_until(PATIENCE, |h| found_in(h, &root) == 1));
            assert!(late.late.load(Ordering::SeqCst));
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
            let spec = Spec::new();
            let late = Late::default();
            let search = late.clone().search(spec.clone(), root.clone());
            let (_daemon, _sockets) = serving(&mut h, &spec, search);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            type_q(&mut h, "quarterly");
            assert!(h.run_until(PATIENCE, |h| {
                item(h, ":elsewhere").is_some() && !h.app().palette.state.busy()
            }));

            // The request's first progress searches the query again, slowly; the folder finishes
            // indexing meanwhile, which searches it again too.
            late.slow.store(true, Ordering::SeqCst);
            spec.with(|d| d.progress(1, (1, 400), (2, 900)));
            assert!(h.run_until(PATIENCE, |_| !late.slow.load(Ordering::SeqCst)));
            spec.with(|d| d.end(1));

            // The late answer lands first, and what shows last is the latest.
            assert!(h.run_until(PATIENCE, |h| {
                late.late.load(Ordering::SeqCst) && found_in(h, &root) == 1
            }));
            idle(&mut h);
            assert_eq!(found_in(&h, &root), 1);
        },
    );
}

#[test]
fn contents_reopened_while_its_folder_is_asked_follows_one_request() {
    use super::indexing::Folder as State;

    hosted_in(
        MODULE,
        "columns",
        "contents_reopened_while_its_folder_is_asked_follows_one_request",
        |mut h| {
            let _folder = ready(&mut h);
            let spec = Spec::new();
            spec.with(|d| d.hold_asks = true);
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);

            // Each opening asks; the earlier one's answer is dropped, and the later one joins the
            // request the earlier one made.
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| asks(&daemon).len() == 1));
            close_k(&mut h);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| asks(&daemon).len() == 2));
            spec.with(|d| d.hold_asks = false);
            assert!(h.run_until(PATIENCE, |h| {
                jobs(&spec) == [(1, "running")]
                    && folder_state(h) == Some(State::Indexing(None))
                    && daemon.heard("status").len() > 1
            }));
            assert!(!h.run_until(POLLS, |_| asks(&daemon).len() > 2 || jobs(&spec).len() > 1));
        },
    );
}

#[test]
fn a_paused_request_shows_its_folder_paused_until_indexing_resumes_and_ends() {
    hosted_in(
        MODULE,
        "columns",
        "a_paused_request_shows_its_folder_paused_until_indexing_resumes_and_ends",
        |mut h| {
            let _folder = ready(&mut h);
            let spec = Spec::new();
            spec.with(|d| d.paused = true);
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);

            // 1. Asked while indexing is paused, the folder shows as paused, not indexed.
            open_k(&mut h);
            let paused = tr("Paused");
            assert!(h.run_until(PATIENCE, |h| heading(h, &paused, None)));
            type_q(&mut h, "quarterly");
            assert!(!h.run_until(POLLS, |h| !heading(h, &paused, None)));

            // 2. Resumed, it indexes: first walking the folder, then with its progress.
            spec.with(Daemon::resume);
            let walking = tr("Indexing…");
            assert!(h.run_until(PATIENCE, |h| heading(h, &walking, Some(0.0))));
            spec.with(|d| d.progress(1, (1, 400), (2, 900)));
            assert!(h.run_until(PATIENCE, |h| {
                item(h, ":here").is_some_and(|here| here.detail.contains("900"))
            }));

            // 3. Once its request ends, it is indexed and the query is searched again.
            let before = daemon.heard("search").len();
            spec.with(|d| d.end(1));
            assert!(h.run_until(PATIENCE, |h| {
                heading(h, "", None) && daemon.heard("search").len() > before
            }));
            assert_eq!(asks(&daemon).len(), 1);
        },
    );
}

#[test]
fn a_failed_request_says_why_and_is_neither_read_nor_asked_again() {
    hosted_in(
        MODULE,
        "columns",
        "a_failed_request_says_why_and_is_neither_read_nor_asked_again",
        |mut h| {
            let _folder = ready(&mut h);
            let spec = Spec::new();
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            spec.with(|d| d.fail(1, "No space left on device"));
            let words = format!("{} · No space left on device", tr("Could not index"));
            assert!(h.run_until(PATIENCE, |h| heading(h, &words, None)));
            let reads = daemon.heard("status").len();
            assert!(!h.run_until(POLLS, |_| {
                asks(&daemon).len() > 1 || daemon.heard("status").len() > reads
            }));
        },
    );
}

#[test]
fn a_folder_asked_while_the_daemon_shuts_down_is_indexed_once_it_is_back() {
    use super::indexing::Folder as State;

    hosted_in(
        MODULE,
        "columns",
        "a_folder_asked_while_the_daemon_shuts_down_is_indexed_once_it_is_back",
        |mut h| {
            let _folder = ready(&mut h);
            // The daemon refuses the first ask as it shuts down, stays offline for 3 s, then
            // comes back on the same socket.
            let spec = Spec::new();
            let (daemon, sockets) = serving(&mut h, &spec, nothing);
            let socket = socket_in(&sockets);
            spec.with(|d| {
                d.shutting_down = 1;
                d.unlink_on_stop = Some(socket.clone());
            });
            let checking = tr("Checking what to index…");
            let fell = std::cell::Cell::new(false);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| !socket.exists()));
            assert_eq!(asks(&daemon).len(), 1);
            drop(daemon);

            assert!(h.run_until(PATIENCE, |h| heading(h, &checking, None)));
            assert!(
                !h.run_until(std::time::Duration::from_secs(3), |h| {
                    fell.set(fell.get() || failed(h));
                    !heading(h, &checking, None)
                }),
                "left checking heading while offline: {:?}",
                folder_state(&h)
            );

            let daemon = spec.serve(&socket, nothing);
            assert!(h.run_until(PATIENCE, |h| {
                fell.set(fell.get() || failed(h));
                jobs(&spec) == [(1, "running")]
            }));
            assert_eq!(spec.with(|d| d.instance), 2);
            spec.with(|d| d.end(1));
            assert!(h.run_until(PATIENCE, |h| {
                fell.set(fell.get() || failed(h));
                folder_state(h) == Some(State::Indexed)
            }));
            assert_eq!(asks(&daemon).len(), 1);
            assert!(!fell.get());
        },
    );
}

#[test]
fn a_restarting_daemon_that_stays_offline_past_the_window_fails() {
    hosted_in(
        MODULE,
        "columns",
        "a_restarting_daemon_that_stays_offline_past_the_window_fails",
        |mut h| {
            let _folder = ready(&mut h);
            let spec = Spec::new();
            let (daemon, sockets) = serving(&mut h, &spec, nothing);
            let socket = socket_in(&sockets);
            spec.with(|d| {
                d.shutting_down = 1;
                d.unlink_on_stop = Some(socket.clone());
            });
            let checking = tr("Checking what to index…");
            let offline = tr("media-index is not running.");
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| !socket.exists()));
            assert_eq!(asks(&daemon).len(), 1);
            drop(daemon);

            assert!(h.run_until(PATIENCE, |h| heading(h, &checking, None)));
            assert!(
                !h.run_until(std::time::Duration::from_secs(2), |h| {
                    !heading(h, &checking, None)
                }),
                "gave up too early: {:?}",
                folder_state(&h)
            );
            assert!(
                h.run_until(PATIENCE, |h| heading(h, &offline, None)),
                "{:?}",
                folder_state(&h)
            );

            // Once failed, rebinding the daemon does not trigger another ask.
            let fresh = spec.serve(&socket, nothing);
            assert!(!h.run_until(POLLS * 2, |_| !asks(&fresh).is_empty()));
            assert!(jobs(&spec).is_empty());
        },
    );
}

#[test]
fn a_request_cancelled_as_the_daemon_shuts_down_is_asked_for_again_once_it_is_back() {
    hosted_in(
        MODULE,
        "columns",
        "a_request_cancelled_as_the_daemon_shuts_down_is_asked_for_again_once_it_is_back",
        |mut h| {
            let _folder = ready(&mut h);
            let spec = Spec::new();
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            spec.with(|d| d.progress(1, (1, 400), (2, 900)));
            assert!(h.run_until(PATIENCE, following));

            // The daemon, shutting down, cancels the request: that shows, and the folder is
            // read on without asking again.
            spec.with(|d| d.fail(1, "cancelled"));
            let words = format!("{} · cancelled", tr("Could not index"));
            assert!(h.run_until(PATIENCE, |h| heading(h, &words, None)));
            let reads = daemon.heard("status").len();
            assert!(h.run_until(PATIENCE, |_| daemon.heard("status").len() > reads + 1));
            assert_eq!(asks(&daemon).len(), 1);

            // It is back, restarted: the folder is asked again and indexes.
            spec.with(Daemon::restart);
            assert!(h.run_until(PATIENCE, |_| {
                asks(&daemon).len() == 2 && jobs(&spec) == [(1, "running")]
            }));
            spec.with(|d| d.progress(1, (1, 400), (2, 900)));
            assert!(h.run_until(PATIENCE, following));
        },
    );
}

#[test]
fn an_absent_daemon_says_so_on_the_folders_heading() {
    hosted_in(
        MODULE,
        "columns",
        "an_absent_daemon_says_so_on_the_folders_heading",
        |mut h| {
            let _folder = ready(&mut h);
            let sockets = tempfile::tempdir().unwrap();
            with_contents(&mut h, sockets.path().join("absent.sock"));
            open_k(&mut h);
            let offline = tr("media-index is not running.");
            assert!(h.run_until(PATIENCE, |h| heading(h, &offline, None)));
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

fn failed(h: &Offscreen) -> bool {
    matches!(folder_state(h), Some(super::indexing::Folder::Failed(_)))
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
fn a_restarted_daemon_is_asked_again_and_given_up_on_after_three_times() {
    use super::indexing::Folder as State;

    hosted_in(
        MODULE,
        "columns",
        "a_restarted_daemon_is_asked_again_and_given_up_on_after_three_times",
        |mut h| {
            let _folder = ready(&mut h);
            let spec = Spec::new();
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            let shown_indexed = std::cell::Cell::new(false);
            let watch = |h: &Offscreen| {
                let done = folder_state(h) == Some(State::Indexed);
                shown_indexed.set(shown_indexed.get() || done);
            };
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            spec.with(|d| d.progress(1, (1, 400), (2, 900)));
            assert!(h.run_until(PATIENCE, following));

            // 1. The daemon restarts, forgetting the request: the folder is asked again and
            // follows the new one, never shown indexed meanwhile.
            spec.with(Daemon::restart);
            assert!(h.run_until(PATIENCE, |h| {
                watch(h);
                asks(&daemon).len() == 2 && jobs(&spec) == [(1, "running")]
            }));
            spec.with(|d| d.progress(1, (1, 400), (2, 900)));
            assert!(h.run_until(PATIENCE, |h| {
                watch(h);
                following(h)
            }));

            // 2. A daemon that restarts after each ask loses every request: the folder is asked
            // again three times in a row, then fails.
            spec.with(|d| {
                d.crashy = true;
                d.restart();
            });
            let lost = State::Failed(tr("Could not index"));
            assert!(h.run_until(PATIENCE, |h| {
                watch(h);
                folder_state(h) == Some(lost.clone())
            }));
            assert_eq!(asks(&daemon).len(), 5);
            assert!(!shown_indexed.get());
            assert!(!h.run_until(POLLS, |_| asks(&daemon).len() > 5));
        },
    );
}

#[test]
fn a_second_window_joins_the_folders_request() {
    use super::indexing::Folder as State;

    hosted_in(
        MODULE,
        "columns",
        "a_second_window_joins_the_folders_request",
        |mut h| {
            let folder = ready(&mut h);
            let spec = Spec::new();
            let (daemon, sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            spec.with(|d| d.progress(1, (1, 400), (2, 900)));
            assert!(h.run_until(PATIENCE, following));

            // Another window over the folder joins the same request: one request, followed in
            // both.
            let mut other = beside(&h, folder.path());
            with_contents(&mut other, socket_in(&sockets));
            open_k(&mut other);
            assert!(both_until((&mut h, &mut other), PATIENCE, |h, other| {
                following(h) && following(other)
            }));
            let asked = asks(&daemon);
            assert_eq!((asked.len(), &asked[0]), (2, &asked[1]));
            assert_eq!(jobs(&spec), [(1, "running")]);
            spec.with(|d| d.end(1));
            assert!(both_until((&mut h, &mut other), PATIENCE, |h, other| {
                folder_state(h) == Some(State::Indexed)
                    && folder_state(other) == Some(State::Indexed)
            }));
        },
    );
}

#[test]
fn agreeing_in_one_window_moves_the_other_on() {
    hosted_in(
        MODULE,
        "columns",
        "agreeing_in_one_window_moves_the_other_on",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let spec = Spec::new();
            spec.with(|d| d.left.insert(root.clone(), (2, super::indexing::LARGE + 1)));
            let (daemon, sockets) = serving(&mut h, &spec, nothing);
            let mut other = beside(&h, folder.path());
            with_contents(&mut other, socket_in(&sockets));

            // 1. Both windows wait until the user agrees.
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_some()));
            open_k(&mut other);
            assert!(other.run_until(PATIENCE, |other| item(other, ":index").is_some()));

            // 2. Agreed in one, which asks again, confirming the folder: the other window, reading
            // on, sees the consent and asks again once, confirming it too.
            spec.with(|d| d.hold_asks = true);
            let before = asks(&daemon).len();
            press(&mut h, Key::Enter, Mods::default());
            assert!(both_until((&mut h, &mut other), PATIENCE, |_, _| {
                asks(&daemon).len() == before + 2
            }));
            let confirmed = ask_for(folder.path(), Some(&root));
            assert!(asks(&daemon)[before..].iter().all(|ask| *ask == confirmed));

            // 3. The folder indexes, once, and both windows follow its request.
            spec.with(|d| d.hold_asks = false);
            assert!(both_until((&mut h, &mut other), PATIENCE, |h, other| {
                item(h, ":index").is_none()
                    && item(other, ":index").is_none()
                    && matches!(
                        folder_state(other),
                        Some(super::indexing::Folder::Indexing(_))
                    )
            }));
            assert!(!both_until((&mut h, &mut other), POLLS, |_, _| {
                jobs(&spec).len() > 1
            }));
        },
    );
}

#[test]
fn a_resumed_run_counting_from_zero_still_refreshes_the_results() {
    use super::indexing::Folder as State;

    hosted_in(
        MODULE,
        "columns",
        "a_resumed_run_counting_from_zero_still_refreshes_the_results",
        |mut h| {
            let _folder = ready(&mut h);
            let spec = Spec::new();
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            type_q(&mut h, "quarterly");
            settle(&mut h, None);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            // A request at 8 of 12 files, then paused.
            spec.with(|d| d.progress(1, (8, 800), (12, 1200)));
            assert!(h.run_until(PATIENCE, |h| matches!(
                folder_state(h),
                Some(State::Indexing(Some(run))) if run.done_files == 8
            )));
            spec.with(Daemon::pause);
            assert!(h.run_until(PATIENCE, |h| folder_state(h) == Some(State::Paused)));
            idle(&mut h);

            // Resumed, it counts its files from 0, a file a second: the query is still searched
            // again as they finish.
            let before = folder_searches(&daemon);
            spec.with(Daemon::resume);
            let counting = spec.clone();
            let files = std::thread::spawn(move || {
                for done in 1..=4 {
                    counting.with(|d| d.progress(1, (done, done * 100), (12, 1200)));
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
            });
            assert!(h.run_until(PATIENCE, |_| folder_searches(&daemon) >= before + 2));
            files.join().unwrap();
        },
    );
}

#[test]
fn an_alias_joins_the_request_for_the_folder_it_names() {
    use super::indexing::Folder as State;

    hosted_in(
        MODULE,
        "columns",
        "an_alias_joins_the_request_for_the_folder_it_names",
        |mut h| {
            let folder = ready(&mut h);
            let base = std::path::PathBuf::from(resolved(&folder));
            let real = base.join("real");
            std::fs::create_dir_all(&real).unwrap();
            let alias = base.join("alias");
            std::os::unix::fs::symlink(&real, &alias).unwrap();
            // Another client's request for the folder, as the daemon resolves it.
            let spec = Spec::new();
            let named = real.to_string_lossy().into_owned();
            spec.with(|d| {
                let id = d.add(&[&named]);
                d.progress(id, (1, 400), (2, 900));
            });
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            list(&mut h, &alias);

            // Ctrl+K over the alias joins that request, asking about the folder as the column
            // lists it: running, paused, then over.
            open_k(&mut h);
            type_q(&mut h, "quarterly");
            assert!(h.run_until(PATIENCE, following));
            assert_eq!(asks(&daemon), [ask_for(&alias, None)]);
            spec.with(Daemon::pause);
            assert!(h.run_until(PATIENCE, |h| folder_state(h) == Some(State::Paused)));
            spec.with(|d| {
                d.resume();
                d.end(1);
            });
            assert!(h.run_until(PATIENCE, |h| folder_state(h) == Some(State::Indexed)));
            assert_eq!(jobs(&spec), [(1, "done")]);
        },
    );
}

#[test]
fn a_read_sent_before_the_folder_changed_is_dropped() {
    hosted_in(
        MODULE,
        "columns",
        "a_read_sent_before_the_folder_changed_is_dropped",
        |mut h| {
            let folder = ready(&mut h);
            let away = tempfile::tempdir().unwrap();
            let spec = Spec::new();
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            spec.with(|d| d.progress(1, (1, 400), (2, 900)));
            assert!(h.run_until(PATIENCE, following));

            // A read is on its way, slowly, answering from before any request. (Waiting on GLib
            // would wait for its answer.)
            spec.with(|d| d.stale = true);
            let deadline = std::time::Instant::now() + PATIENCE;
            while spec.with(|d| d.stale) && std::time::Instant::now() < deadline {
                h.turn();
                h.wait(std::time::Duration::from_millis(5));
            }
            // Meanwhile the column lists another folder, which Contents opens over (as Tab back
            // to it does), then this one again, which joins the request.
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
                !spec.with(|d| d.stale_answered),
                "the folder came back {:?} after the old read was sent: after it answered",
                sent.elapsed()
            );

            // The old read answers that nothing is there: the folder still indexes, read on,
            // and nothing asks again.
            assert!(h.run_until(PATIENCE, |_| spec.with(|d| d.stale_answered)));
            let (reads, asked) = (daemon.heard("status").len(), asks(&daemon).len());
            assert!(!h.run_until(POLLS, |h| !following(h)));
            assert!(daemon.heard("status").len() > reads);
            assert_eq!(asks(&daemon).len(), asked);
        },
    );
}

#[test]
fn an_exact_search_cut_off_while_the_daemon_was_away_settles_on_a_refresh() {
    use strata_components::search_palette::Phase;

    hosted_in(
        MODULE,
        "columns",
        "an_exact_search_cut_off_while_the_daemon_was_away_settles_on_a_refresh",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            // A request indexes the folder, a file more each read; a search finds a passage
            // there.
            let found = move |_: &Request| serde_json::json!({"mode": "fts", "hits": [passage(format!("{root}/note.md"))]});
            let spec = Spec::new();
            let (daemon, sockets) = serving(&mut h, &spec, found.clone());
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            spec.with(|d| {
                d.progress(1, (1, 100), (100, 10_000));
                d.ticking = Some(1);
            });
            assert!(h.run_until(PATIENCE, following));

            // The daemon goes away: the query's exact search finds it gone, before its hybrid
            // search runs.
            drop(daemon);
            std::fs::remove_file(socket_in(&sockets)).unwrap();
            type_q(&mut h, "quarterly");
            let offline = tr("media-index is not running.\nStart it to search inside files.");
            assert!(h.run_until(PATIENCE, |h| {
                h.app().palette.state.phase() == Some(Phase::Error(offline.clone()))
            }));

            // Back, the request's progress searches the query again, and that answer is its last.
            let _daemon = spec.serve(&socket_in(&sockets), found);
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

// One test for each way the client-side reconciliation it replaced went wrong.

#[test]
fn a_failed_read_keeps_following_and_a_restart_asks_again() {
    hosted_in(
        MODULE,
        "columns",
        "a_failed_read_keeps_following_and_a_restart_asks_again",
        |mut h| {
            use strata_fs::services::content_search::IndexRun;

            let folder = ready(&mut h);
            let spec = Spec::new();
            let (daemon, sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            spec.with(|d| d.progress(1, (1, 1000), (4, 4000)));
            assert!(h.run_until(PATIENCE, following));

            // 1. Three reads go unanswered, then the request has done more: the window, idle
            // otherwise, reads on and shows it.
            spec.with(|d| d.unanswered = 3);
            assert!(h.run_until(PATIENCE, |_| spec.with(|d| d.unanswered == 0)));
            spec.with(|d| d.progress(1, (3, 3000), (4, 4000)));
            let run = IndexRun {
                roots: vec![resolved(&folder).into()],
                total_files: 4,
                total_bytes: 4000,
                done_files: 3,
                done_bytes: 3000,
                ..IndexRun::default()
            };
            let shown = rust_i18n::t!(
                "Indexing %{progress}",
                progress = super::indexing::progress(&run)
            );
            assert!(h.run_until(PATIENCE, |h| {
                item(h, ":here").is_some_and(|here| here.detail == shown)
            }));

            // 2. The daemon goes away, and reads fail, then comes back restarted: the request is
            // gone, the folder is asked again and follows the new one, never failing meanwhile.
            drop(daemon);
            std::fs::remove_file(socket_in(&sockets)).unwrap();
            spec.with(Daemon::restart);
            assert!(!h.run_until(POLLS, failed));
            let daemon = spec.serve(&socket_in(&sockets), nothing);
            assert!(h.run_until(PATIENCE, |h| {
                !failed(h) && jobs(&spec) == [(1, "running")]
            }));
            spec.with(|d| d.progress(1, (1, 1000), (4, 4000)));
            assert!(h.run_until(PATIENCE, |h| !failed(h) && following(h)));
            assert!(!asks(&daemon).is_empty());

            // 3. It restarts again, answers a read, then goes down for the next call: the folder
            // is still asked again, and never fails.
            let fell = std::cell::Cell::new(false);
            spec.with(|d| {
                d.restart();
                d.dropped = 1;
            });
            assert!(
                h.run_until(PATIENCE, |h| {
                    fell.set(fell.get() || failed(h));
                    jobs(&spec) == [(1, "running")]
                }),
                "{:?}",
                folder_state(&h)
            );
            spec.with(|d| d.progress(1, (1, 1000), (4, 4000)));
            assert!(h.run_until(PATIENCE, |h| {
                fell.set(fell.get() || failed(h));
                following(h)
            }));
            assert!(!fell.get());
        },
    );
}

#[test]
fn a_replacement_request_for_the_folder_refreshes_the_results() {
    hosted_in(
        MODULE,
        "columns",
        "a_replacement_request_for_the_folder_refreshes_the_results",
        |mut h| {
            use super::indexing::Folder as State;

            let folder = ready(&mut h);
            let root = resolved(&folder);
            let spec = Spec::new();
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            spec.with(|d| d.progress(1, (5, 500), (10, 1000)));
            type_q(&mut h, "quarterly");
            settle(&mut h, None);
            assert!(h.run_until(PATIENCE, |h| matches!(
                folder_state(h),
                Some(State::Indexing(Some(run))) if run.done_files == 5
            )));
            // Refreshed at 5 files, and not again while that stays.
            assert!(!h.run_until(POLLS * 2, |_| false));
            let before = folder_searches(&daemon);

            // The daemon restarts and another client asks for the folder at once: its request,
            // at the same point, replaces the one followed, and the results are searched again.
            spec.with(|d| {
                d.restart();
                let id = d.add(&[&root]);
                d.progress(id, (5, 500), (10, 1000));
            });
            assert!(h.run_until(PATIENCE, |_| folder_searches(&daemon) > before));
        },
    );
}

#[test]
fn a_link_inside_a_folder_being_indexed_follows_its_own_request() {
    hosted_in(
        MODULE,
        "columns",
        "a_link_inside_a_folder_being_indexed_follows_its_own_request",
        |mut h| {
            let folder = ready(&mut h);
            let base = std::path::PathBuf::from(resolved(&folder));
            let (library, elsewhere) = (base.join("library"), base.join("elsewhere"));
            std::fs::create_dir_all(&library).unwrap();
            std::fs::create_dir_all(&elsewhere).unwrap();
            let link = library.join("link");
            std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
            // Another client indexes the library.
            let spec = Spec::new();
            let shelved = library.to_string_lossy().into_owned();
            let shelf = spec.with(|d| {
                let id = d.add(&[&shelved]);
                d.progress(id, (7, 700), (70, 7000));
                id
            });
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            list(&mut h, &link);

            // The link names a folder of its own: its request waits behind the library's, and
            // the library's progress isn't the link's.
            open_k(&mut h);
            let walking = tr("Indexing…");
            assert!(
                h.run_until(PATIENCE, |h| heading(h, &walking, Some(0.0))),
                "{:?}",
                item(&h, ":here").map(|here| here.detail)
            );
            assert!(!h.run_until(POLLS, |h| !heading(h, &walking, Some(0.0))));
            assert_eq!(asks(&daemon), [ask_for(&link, None)]);
            assert_eq!(jobs(&spec), [(shelf, "running"), (2, "waiting")]);

            // Once the library is done, the link's request runs.
            spec.with(|d| {
                d.end(shelf);
                d.progress(2, (1, 400), (2, 900));
            });
            assert!(h.run_until(PATIENCE, following));
        },
    );
}

#[test]
fn consent_for_an_alias_is_asked_again_once_it_names_the_root() {
    hosted_in(
        MODULE,
        "columns",
        "consent_for_an_alias_is_asked_again_once_it_names_the_root",
        |mut h| {
            let folder = ready(&mut h);
            let base = std::path::PathBuf::from(resolved(&folder));
            let big = base.join("big");
            std::fs::create_dir_all(&big).unwrap();
            let alias = base.join("alias");
            std::os::unix::fs::symlink(&big, &alias).unwrap();
            let spec = Spec::new();
            let named = big.to_string_lossy().into_owned();
            spec.with(|d| {
                d.left
                    .insert(named.clone(), (2, super::indexing::LARGE + 1))
            });
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            list(&mut h, &alias);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_some()));

            // The alias comes to name the root just as the user agrees to the folder it named.
            spec.with(|d| d.hold_asks = true);
            std::fs::remove_file(&alias).unwrap();
            std::os::unix::fs::symlink("/", &alias).unwrap();
            press(&mut h, Key::Enter, Mods::default());
            spec.with(|d| d.hold_asks = false);

            // The daemon asks again, for the root, and nothing starts.
            let root = tr("The whole file system");
            assert!(h.run_until(PATIENCE, |h| {
                item(h, ":index").is_some_and(|agree| agree.detail == root)
            }));
            assert!(jobs(&spec).is_empty());
            assert!(asks(&daemon).contains(&ask_for(&alias, Some(&named))));
        },
    );
}

#[test]
fn a_paused_request_inside_the_folder_leaves_it_indexing() {
    hosted_in(
        MODULE,
        "columns",
        "a_paused_request_inside_the_folder_leaves_it_indexing",
        |mut h| {
            let folder = ready(&mut h);
            // Another client's request for a folder inside, paused.
            let spec = Spec::new();
            let inside = format!("{}/documents", resolved(&folder));
            spec.with(|d| {
                let id = d.add(&[&inside]);
                d.job(id).state = "paused";
            });
            let (_daemon, _sockets) = serving(&mut h, &spec, nothing);

            // The folder's own request runs: it indexes, and isn't shown paused.
            open_k(&mut h);
            let walking = tr("Indexing…");
            assert!(
                h.run_until(PATIENCE, |h| heading(h, &walking, Some(0.0))),
                "{:?}",
                folder_state(&h)
            );
            assert!(!h.run_until(POLLS, |h| {
                folder_state(h) == Some(super::indexing::Folder::Paused)
            }));
            assert_eq!(jobs(&spec), [(1, "paused"), (2, "running")]);
        },
    );
}

#[test]
fn a_request_around_the_folder_ending_leaves_its_own_request_followed() {
    use super::indexing::Folder as State;

    hosted_in(
        MODULE,
        "columns",
        "a_request_around_the_folder_ending_leaves_its_own_request_followed",
        |mut h| {
            let folder = ready(&mut h);
            let inside = format!("{}/documents", resolved(&folder));
            // A file is left to index inside even once the folder around it is indexed.
            let spec = Spec::new();
            spec.with(|d| d.left.insert(inside.clone(), (1, 100)));
            let (_daemon, sockets) = serving(&mut h, &spec, nothing);
            list(&mut h, &folder.path().join("documents"));
            let mut other = beside(&h, folder.path());
            with_contents(&mut other, socket_in(&sockets));

            // The other window indexes the folder; this one, over the folder inside, follows a
            // request of its own.
            open_k(&mut other);
            assert!(other.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            open_k(&mut h);
            assert!(both_until((&mut h, &mut other), PATIENCE, |h, _| {
                matches!(folder_state(h), Some(State::Indexing(_)))
            }));

            // The folder around it is done: this one still indexes until its own request ends.
            spec.with(|d| d.end(1));
            assert!(
                !both_until((&mut h, &mut other), POLLS * 2, |h, _| {
                    folder_state(h) == Some(State::Indexed)
                }),
                "shown indexed with {:?} left to index",
                spec.with(|d| d.left_in(std::slice::from_ref(&inside)))
            );
            assert_eq!(jobs(&spec), [(1, "done"), (2, "running")]);
            spec.with(|d| d.end(2));
            assert!(both_until((&mut h, &mut other), PATIENCE, |h, _| {
                folder_state(h) == Some(State::Indexed)
            }));
        },
    );
}

#[test]
fn a_window_that_joined_a_request_searches_again_once_it_ends() {
    hosted_in(
        MODULE,
        "columns",
        "a_window_that_joined_a_request_searches_again_once_it_ends",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let spec = Spec::new();
            let search = Late::default().search(spec.clone(), root.clone());
            let (_daemon, sockets) = serving(&mut h, &spec, search);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));

            // Another window searches the folder while its read of the request is on its way,
            // and finds nothing there yet.
            spec.with(|d| d.hold_reads = true);
            let mut other = beside(&h, folder.path());
            with_contents(&mut other, socket_in(&sockets));
            open_k(&mut other);
            type_q(&mut other, "quarterly");
            assert!(other.run_until(PATIENCE, |other| {
                item(other, ":elsewhere").is_some() && !other.app().palette.state.busy()
            }));
            assert_eq!(found_in(&other, &root), 0);

            // The request ends before that read answers: the other window searches again.
            spec.with(|d| {
                d.end(1);
                d.hold_reads = false;
            });
            assert!(both_until((&mut h, &mut other), PATIENCE, |_, other| {
                found_in(other, &root) == 1
            }));
        },
    );
}

#[test]
fn a_request_lost_three_times_fails_and_nothing_asks_again() {
    hosted_in(
        MODULE,
        "columns",
        "a_request_lost_three_times_fails_and_nothing_asks_again",
        |mut h| {
            let _folder = ready(&mut h);
            // Reads are slow, and the daemon restarts after each ask.
            let spec = Spec::new();
            spec.with(|d| {
                d.crashy = true;
                d.read_delay = std::time::Duration::from_millis(300);
            });
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, failed));
            let asked = asks(&daemon).len();
            assert!(
                !h.run_until(POLLS * 2, |_| asks(&daemon).len() > asked),
                "failed after {asked} asks, then asked again"
            );
            // The first ask, then three more.
            assert_eq!(asked, 4);
        },
    );
}

#[test]
fn a_waiting_folder_shows_what_the_daemon_says_now() {
    use strata_core::i18n::file_size;

    hosted_in(
        MODULE,
        "columns",
        "a_waiting_folder_shows_what_the_daemon_says_now",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let spec = Spec::new();
            let large = super::indexing::LARGE + 1;
            spec.with(|d| d.left.insert(root.clone(), (2, large)));
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            let says = |h: &Offscreen, bytes: u64| {
                item(h, ":index").is_some_and(|agree| agree.label.contains(&file_size(bytes)))
            };
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| says(h, large)));

            // 1. More comes to index. Opened again over the folder, the daemon is asked again,
            // and the row says what it says now.
            close_k(&mut h);
            let most = large + 9_000_000_000;
            spec.with(|d| d.left.insert(root.clone(), (4, most)));
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| says(h, most)));

            // 2. Agreeing goes through the daemon, confirming the folder it named.
            press(&mut h, Key::Enter, Mods::default());
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            let asked = asks(&daemon);
            let (last, before) = asked.split_last().unwrap();
            assert_eq!(*last, ask_for(folder.path(), Some(&root)));
            assert!(
                before
                    .iter()
                    .all(|ask| *ask == ask_for(folder.path(), None))
            );
        },
    );
}

#[test]
fn a_home_reached_through_a_link_asks_first() {
    use strata_core::i18n::{count_u64, file_size};

    hosted_in(
        MODULE,
        "columns",
        "a_home_reached_through_a_link_asks_first",
        |mut h| {
            let folder = ready(&mut h);
            // The daemon user's home is a link to the folder the column lists.
            let links = tempfile::tempdir().unwrap();
            let home = links.path().join("home");
            std::os::unix::fs::symlink(folder.path(), &home).unwrap();
            let spec = Spec::new();
            spec.with(|d| d.home = Some(home));
            let (_daemon, _sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            let home = tr("Your whole home folder");
            assert!(h.run_until(PATIENCE, |h| {
                item(h, ":index").is_some_and(|agree| agree.detail == home)
            }));
            let agree = item(&h, ":index").unwrap();
            let name = folder
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            assert_eq!(
                agree.label,
                rust_i18n::t!(
                    "Index %{files} (%{size}) in %{folder}",
                    files = count_u64("files", 2),
                    size = file_size(900),
                    folder = name
                )
            );
            assert!(jobs(&spec).is_empty());
        },
    );
}

#[test]
fn zero_pending_consent_names_the_folder_across_scopes() {
    use strata_components::search_palette::Phase;
    use strata_core::i18n::{count_u64, file_size};

    hosted_in(
        MODULE,
        "columns",
        "zero_pending_consent_names_the_folder_across_scopes",
        |mut h| {
            let folder = ready(&mut h);
            let home = crate::launch::home_directory();
            let home_root = canonical(&home.to_string_lossy());
            let nas = folder.path().join("nas");
            std::fs::create_dir_all(&nas).unwrap();
            let nas_root = canonical(&nas.to_string_lossy());

            let spec = Spec::new();
            spec.with(|d| {
                d.home = Some(home.clone());
                d.network = Some(nas.clone());
                d.left.insert(home_root.clone(), (0, 0));
                d.left.insert(nas_root.clone(), (0, 0));
            });
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);

            // 1. Home with 0 pending files uses folder wording, keeps the reason, and exposes it
            // in the rendered accessibility tree; agreeing adopts the folder cleanly.
            list(&mut h, &home);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_some()));
            assert_eq!(item(&h, ":here").map(|i| i.detail), Some(tr("Not indexed")));
            let agree = item(&h, ":index").unwrap();
            let expected_home = rust_i18n::t!("Index everything in %{folder}", folder = "home");
            let home_reason = tr("Your whole home folder");
            assert_eq!(agree.kind, RowKind::Action);
            assert_eq!(agree.label, expected_home);
            assert!(!agree.label.contains(&count_u64("files", 0)));
            assert!(!agree.label.contains(&file_size(0)));
            assert_eq!(agree.detail, home_reason);
            let a11y_name = format!("{expected_home}, {home_reason}");
            assert!(h.run_until(PATIENCE, |h| {
                !view::all(&h.tree(), &|n| {
                    n["role"] == "list-box-option" && view::text(n, "name") == a11y_name
                })
                .is_empty()
            }));
            assert!(jobs(&spec).is_empty());

            press(&mut h, Key::Enter, Mods::default());
            let empty_hint = tr("Type to search inside files indexed by media-index");
            assert!(h.run_until(PATIENCE, |h| {
                h.app().palette.state.is_open()
                    && h.app().palette.state.phase() == Some(Phase::NoResults(empty_hint.clone()))
                    && item(h, ":index").is_none()
                    && folder_state(h) == Some(super::indexing::Folder::Indexed)
                    && jobs(&spec) == [(1, "done")]
                    && spec.with(|d| d.roots.contains(&home_root))
            }));
            assert_eq!(
                asks(&daemon).last(),
                Some(&ask_for(&home, Some(&home_root)))
            );
            close_k(&mut h);

            // 2. Network share with 0 pending files uses folder wording and keeps the network reason.
            list(&mut h, &nas);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_some()));
            let agree = item(&h, ":index").unwrap();
            let net_reason = tr("A network share: every file is read over the network");
            assert_eq!(
                agree.label,
                rust_i18n::t!("Index everything in %{folder}", folder = "nas")
            );
            assert_eq!(agree.detail, net_reason);
            close_k(&mut h);

            // 3. Network share with pending files exceeding LARGE keeps real counts/size and the
            // gravest reason ("network" over "size").
            let large = super::indexing::LARGE + 1;
            spec.with(|d| d.left.insert(nas_root, (3, large)));
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_some()));
            let agree = item(&h, ":index").unwrap();
            assert_eq!(
                agree.label,
                rust_i18n::t!(
                    "Index %{files} (%{size}) in %{folder}",
                    files = count_u64("files", 3),
                    size = file_size(large),
                    folder = "nas"
                )
            );
            assert_eq!(agree.detail, net_reason);
            close_k(&mut h);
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

#[test]
fn a_folders_menu_closes_once_its_folder_leaves_the_index() {
    use serde_json::json;
    use std::sync::{Arc, atomic::AtomicBool, atomic::Ordering};

    hosted_in(
        MODULE,
        "columns",
        "a_folders_menu_closes_once_its_folder_leaves_the_index",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let sockets = tempfile::tempdir().unwrap();
            let socket = sockets.path().join("index.sock");
            // The daemon indexes the folder until `removed`.
            let removed = Arc::new(AtomicBool::new(false));
            let (gone, shared) = (removed.clone(), root.clone());
            let _daemon = FakeIndex::serve(&socket, move |request| match request["cmd"].as_str() {
                Some("search") => json!({"mode": "fts", "hits": []}),
                _ => {
                    let roots = match gone.load(Ordering::SeqCst) {
                        true => json!([]),
                        false => json!([shared]),
                    };
                    json!({"indexing": {"state": "idle", "indexed_files": 1, "roots": roots}})
                }
            });
            with_contents(&mut h, socket);
            let folder_row = format!(":folder:{root}");
            open_k(&mut h);
            press(&mut h, Key::Text("i".into()), ctrl());
            assert!(h.run_until(PATIENCE, |h| item(h, &folder_row).is_some()));
            let at = ids(&h).iter().position(|id| *id == folder_row).unwrap();
            rclick(&mut h, &format!("palette-option-{at}"));
            assert!(h.app().palette.menu.is_open());

            // Another window removes the folder from the index: its row goes, and its menu with
            // it.
            removed.store(true, Ordering::SeqCst);
            assert!(h.run_until(PATIENCE, |h| {
                item(h, &folder_row).is_none() && !h.app().palette.menu.is_open()
            }));
        },
    );
}

#[test]
fn a_reopened_alias_searches_as_listed_until_its_ask_answers() {
    hosted_in(
        MODULE,
        "columns",
        "a_reopened_alias_searches_as_listed_until_its_ask_answers",
        |mut h| {
            let folder = ready(&mut h);
            let base = std::path::PathBuf::from(resolved(&folder));
            let (first, second) = (base.join("first"), base.join("second"));
            std::fs::create_dir_all(&first).unwrap();
            std::fs::create_dir_all(&second).unwrap();
            let link = base.join("link");
            std::os::unix::fs::symlink(&first, &link).unwrap();
            // A search in a folder finds a passage there.
            let within = |request: &Request| {
                let hits: Vec<_> = request["roots"][0]
                    .as_str()
                    .map(|folder| passage(format!("{folder}/note.md")))
                    .into_iter()
                    .collect();
                serde_json::json!({"mode": "fts", "hits": hits})
            };
            let spec = Spec::new();
            let (daemon, _sockets) = serving(&mut h, &spec, within);
            let (first, second) = (first.to_string_lossy(), second.to_string_lossy());
            list(&mut h, &link);
            open_k(&mut h);
            type_q(&mut h, "quarterly");
            assert!(h.run_until(PATIENCE, |h| found_in(h, &first) == 1));
            close_k(&mut h);

            // The link comes to name another folder. Opened again, its ask on its way, the
            // folder's search keeps to the folder as listed: nothing of the folder it named
            // before shows.
            std::fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(&*second, &link).unwrap();
            spec.with(|d| d.hold_asks = true);
            let searched = daemon.heard("search").len();
            open_k(&mut h);
            type_q(&mut h, "quarterly");
            let scoped = |daemon: &FakeIndex| {
                let searches = daemon.heard("search");
                let mut within = searches[searched..]
                    .iter()
                    .filter(|r| r.get("roots").is_some());
                within.next().map(|search| search["roots"].clone())
            };
            assert!(h.run_until(PATIENCE, |_| scoped(&daemon).is_some()));
            assert_eq!(scoped(&daemon), Some(serde_json::json!([link])));
            assert!(!h.run_until(POLLS, |h| found_in(h, &first) > 0));

            // Its ask answers: the search moves to the folder the link names now.
            spec.with(|d| d.hold_asks = false);
            assert!(h.run_until(PATIENCE, |h| {
                found_in(h, &second) == 1 && found_in(h, &first) == 0
            }));
        },
    );
}

#[test]
fn a_request_the_daemon_wont_join_leaves_the_consent_row() {
    hosted_in(
        MODULE,
        "columns",
        "a_request_the_daemon_wont_join_leaves_the_consent_row",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            let spec = Spec::new();
            spec.with(|d| d.left.insert(root.clone(), (2, super::indexing::LARGE + 1)));
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_some()));

            // Another client indexes the folder, asked with other fields (one step): the daemon
            // won't join an ask from Strata to it. Seen in status, it has the folder asked once
            // more, and the daemon still asks for consent: the row stays.
            let other = spec.with(|d| {
                let id = d.add(&[&root]);
                d.job(id).joinable = false;
                d.progress(id, (1, 400), (2, 900));
                id
            });
            assert!(
                !h.run_until(POLLS * 3, |h| item(h, ":index").is_none()),
                "{:?}",
                folder_state(&h)
            );
            assert!(h.run_until(PATIENCE, |_| asks(&daemon).len() == 2));

            // Its partial run ends: the folder still waits, and isn't asked about again.
            spec.with(|d| d.end(other));
            assert!(!h.run_until(POLLS * 2, |h| item(h, ":index").is_none()));
            assert_eq!(asks(&daemon).len(), 2);
            assert_eq!(jobs(&spec), [(other, "done")]);
        },
    );
}

#[test]
fn a_resumed_request_counting_from_less_still_refreshes() {
    use super::indexing::Folder as State;

    hosted_in(
        MODULE,
        "columns",
        "a_resumed_request_counting_from_less_still_refreshes",
        |mut h| {
            let _folder = ready(&mut h);
            let spec = Spec::new();
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            type_q(&mut h, "quarterly");
            settle(&mut h, None);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            let at = |done: u64| {
                move |h: &Offscreen| {
                    matches!(folder_state(h),
                        Some(State::Indexing(Some(run))) if run.done_files == done)
                }
            };

            // Refreshed at 2 files; 4 come within the next 2 s, too soon to refresh.
            let before = folder_searches(&daemon);
            spec.with(|d| d.progress(1, (2, 200), (12, 1200)));
            assert!(h.run_until(PATIENCE, |_| folder_searches(&daemon) > before));
            let refreshed = folder_searches(&daemon);
            spec.with(|d| d.progress(1, (4, 400), (12, 1200)));
            assert!(h.run_until(PATIENCE, at(4)));

            // Paused and resumed at once, it walks anew and counts 2: the 4 files found since
            // the refresh still refresh the results once 2 s have passed.
            spec.with(|d| {
                d.pause();
                d.resume();
                d.progress(1, (2, 200), (12, 1200));
            });
            assert!(h.run_until(PATIENCE, at(2)));
            assert!(h.run_until(PATIENCE, |_| folder_searches(&daemon) > refreshed));
        },
    );
}

#[test]
fn a_first_ask_cut_off_is_asked_again_and_the_folder_indexes() {
    use super::indexing::Folder as State;

    hosted_in(
        MODULE,
        "columns",
        "a_first_ask_cut_off_is_asked_again_and_the_folder_indexes",
        |mut h| {
            let _folder = ready(&mut h);
            // The daemon stops while it estimates the first ask, closing its connection, stays
            // offline for 3 s, then comes back on the same socket.
            let spec = Spec::new();
            let (daemon, sockets) = serving(&mut h, &spec, nothing);
            let socket = socket_in(&sockets);
            spec.with(|d| {
                d.dropped = 1;
                d.unlink_on_stop = Some(socket.clone());
            });
            let checking = tr("Checking what to index…");
            let fell = std::cell::Cell::new(false);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |_| !socket.exists()));
            assert_eq!(asks(&daemon).len(), 1);
            drop(daemon);

            assert!(h.run_until(PATIENCE, |h| heading(h, &checking, None)));
            assert!(
                !h.run_until(std::time::Duration::from_secs(3), |h| {
                    fell.set(fell.get() || failed(h));
                    !heading(h, &checking, None)
                }),
                "left checking heading while offline: {:?}",
                folder_state(&h)
            );

            let daemon = spec.serve(&socket, nothing);
            assert!(
                h.run_until(PATIENCE, |h| {
                    fell.set(fell.get() || failed(h));
                    jobs(&spec) == [(1, "running")]
                }),
                "{:?}",
                folder_state(&h)
            );
            spec.with(|d| d.end(1));
            assert!(h.run_until(PATIENCE, |h| {
                fell.set(fell.get() || failed(h));
                folder_state(h) == Some(State::Indexed)
            }));
            assert_eq!(asks(&daemon).len(), 1);
            assert!(!fell.get());
        },
    );
}

#[test]
fn a_joined_request_with_nothing_pending_shows_its_track() {
    use super::indexing::Folder as State;

    hosted_in(
        MODULE,
        "columns",
        "a_joined_request_with_nothing_pending_shows_its_track",
        |mut h| {
            let folder = ready(&mut h);
            let root = resolved(&folder);
            // Nothing is left as the ask is estimated; then an identical request starts, finding
            // files, and the ask joins it.
            let spec = Spec::new();
            spec.with(|d| {
                d.left.insert(root.clone(), (0, 0));
                d.racing = Some((2, 900));
            });
            let (_daemon, _sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            let walking = tr("Indexing…");
            assert!(
                h.run_until(PATIENCE, |h| heading(h, &walking, Some(0.0))),
                "{:?}",
                folder_state(&h)
            );
            assert!(!h.run_until(POLLS, |h| folder_state(h) == Some(State::Indexed)));
            spec.with(|d| d.progress(1, (1, 400), (2, 900)));
            assert!(h.run_until(PATIENCE, following));
        },
    );
}

#[test]
fn files_done_before_a_pause_refresh_the_results() {
    use super::indexing::Folder as State;

    hosted_in(
        MODULE,
        "columns",
        "files_done_before_a_pause_refresh_the_results",
        |mut h| {
            let _folder = ready(&mut h);
            let spec = Spec::new();
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            type_q(&mut h, "quarterly");
            settle(&mut h, None);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));

            // Refreshed at 2 files; 2 more are done as indexing pauses, first seen paused.
            let before = folder_searches(&daemon);
            spec.with(|d| d.progress(1, (2, 200), (12, 1200)));
            assert!(h.run_until(PATIENCE, |_| folder_searches(&daemon) > before));
            let refreshed = folder_searches(&daemon);
            spec.with(|d| {
                d.progress(1, (4, 400), (12, 1200));
                d.pause();
            });
            assert!(h.run_until(PATIENCE, |h| folder_state(h) == Some(State::Paused)));

            // Resumed, it walks anew and counts 2: the files done before the pause still refresh
            // the results.
            spec.with(|d| {
                d.resume();
                d.progress(1, (2, 200), (12, 1200));
            });
            assert!(h.run_until(PATIENCE, |_| folder_searches(&daemon) > refreshed));
        },
    );
}

#[test]
fn consent_to_a_folder_holds_when_an_alias_names_it_again() {
    hosted_in(
        MODULE,
        "columns",
        "consent_to_a_folder_holds_when_an_alias_names_it_again",
        |mut h| {
            let folder = ready(&mut h);
            let base = std::path::PathBuf::from(resolved(&folder));
            let (first, second) = (base.join("first"), base.join("second"));
            let alias = base.join("alias");
            let point = |to: &std::path::Path| {
                let _ = std::fs::remove_file(&alias);
                std::os::unix::fs::symlink(to, &alias).unwrap();
            };
            let spec = Spec::new();
            let names = [&first, &second].map(|big| {
                std::fs::create_dir_all(big).unwrap();
                big.to_string_lossy().into_owned()
            });
            spec.with(|d| {
                for name in &names {
                    d.left.insert(name.clone(), (2, super::indexing::LARGE + 1));
                }
            });
            point(&first);
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            list(&mut h, &alias);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_some()));

            // The alias names the second folder as the user agrees to the first, and the first
            // again as the user agrees to the second.
            point(&second);
            press(&mut h, Key::Enter, Mods::default());
            assert!(h.run_until(PATIENCE, |h| {
                asks(&daemon).len() == 2 && item(h, ":index").is_some()
            }));
            point(&first);
            press(&mut h, Key::Enter, Mods::default());

            // The first, agreed to already, is confirmed: it indexes without asking the user.
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
            assert_eq!(
                asks(&daemon).last(),
                Some(&ask_for(&alias, Some(&names[0])))
            );
        },
    );
}

#[test]
fn a_refusal_after_a_cut_off_ask_fails_the_folder() {
    hosted_in(
        MODULE,
        "columns",
        "a_refusal_after_a_cut_off_ask_fails_the_folder",
        |mut h| {
            let _folder = ready(&mut h);
            // The first ask is cut off; the daemon refuses the next.
            let spec = Spec::new();
            spec.with(|d| (d.dropped, d.refusing) = (1, 1));
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, failed), "{:?}", folder_state(&h));
            assert!(!h.run_until(POLLS, |_| asks(&daemon).len() > 2));
            assert!(jobs(&spec).is_empty());
        },
    );
}

#[test]
fn asks_cut_off_after_a_consent_reply_count_afresh() {
    hosted_in(
        MODULE,
        "columns",
        "asks_cut_off_after_a_consent_reply_count_afresh",
        |mut h| {
            let folder = ready(&mut h);
            let spec = Spec::new();
            spec.with(|d| {
                d.left
                    .insert(resolved(&folder), (2, super::indexing::LARGE + 1));
                d.dropped = 1;
            });
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            let fell = std::cell::Cell::new(false);
            open_k(&mut h);
            // The first ask is cut off; the next asks the user.
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_some()));

            // The daemon restarts as the user agrees, cutting off as many asks as an opening
            // asks again: the one after them starts the request.
            spec.with(|d| d.dropped = 3);
            press(&mut h, Key::Enter, Mods::default());
            assert!(
                h.run_until(PATIENCE, |h| {
                    fell.set(fell.get() || failed(h));
                    jobs(&spec) == [(1, "running")]
                }),
                "{:?}",
                folder_state(&h)
            );
            assert!(!fell.get());
            assert_eq!(asks(&daemon).len(), 6);
        },
    );
}

#[test]
fn an_alias_that_keeps_moving_is_asked_about_at_the_consent_rows_pace() {
    hosted_in(
        MODULE,
        "columns",
        "an_alias_that_keeps_moving_is_asked_about_at_the_consent_rows_pace",
        |mut h| {
            let folder = ready(&mut h);
            let base = std::path::PathBuf::from(resolved(&folder));
            let folders = [base.join("first"), base.join("second")];
            let alias = base.join("alias");
            let spec = Spec::new();
            for big in &folders {
                std::fs::create_dir_all(big).unwrap();
                let name = big.to_string_lossy().into_owned();
                spec.with(|d| d.left.insert(name, (2, super::indexing::LARGE + 1)));
            }
            std::os::unix::fs::symlink(&folders[0], &alias).unwrap();
            let (daemon, _sockets) = serving(&mut h, &spec, nothing);
            list(&mut h, &alias);
            open_k(&mut h);
            assert!(h.run_until(PATIENCE, |h| item(h, ":index").is_some()));

            // From then on, each ask finds the alias naming the other folder; the user agrees to
            // both.
            spec.with(|d| d.moving = Some((alias.clone(), folders.clone())));
            press(&mut h, Key::Enter, Mods::default());
            assert!(h.run_until(PATIENCE, |h| {
                asks(&daemon).len() == 2 && item(h, ":index").is_some()
            }));
            press(&mut h, Key::Enter, Mods::default());

            // Each answer names a folder agreed to that its ask didn't confirm: the folder is
            // asked about again every 2 s, not at once.
            assert!(h.run_until(PATIENCE, |_| asks(&daemon).len() >= 3));
            let asked = asks(&daemon).len();
            let pace = std::time::Duration::from_secs(3);
            assert!(!h.run_until(pace, |_| asks(&daemon).len() > asked + 2));

            // Once the alias stays, the request starts.
            spec.with(|d| d.moving = None);
            assert!(h.run_until(PATIENCE, |_| jobs(&spec) == [(1, "running")]));
        },
    );
}

#[test]
fn ctrl_k_lists_names_in_the_folder_first_with_their_thumbnails() {
    hosted_in(
        MODULE,
        "columns",
        "ctrl_k_lists_names_in_the_folder_first_with_their_thumbnails",
        |mut h| {
            use strata_fs::services::SearchItem;

            let home = crate::launch::home_directory();
            let grouped = home.join("grouped");
            std::fs::create_dir_all(&grouped).unwrap();
            let png = test_png();
            let pictures: Vec<_> = (0..10)
                .map(|n| grouped.join(format!("pairing-{n}.png")))
                .collect();
            let away = home.join("pairing-away.png");
            for picture in pictures.iter().chain([&away]) {
                std::fs::write(picture, &png).unwrap();
                seed_thumb(picture, &png);
            }
            std::os::unix::fs::symlink(&grouped, home.join("alias")).unwrap();
            let back = grouped.join("back");
            std::os::unix::fs::symlink(&home, &back).unwrap();
            set_thumbs(&mut h, true);
            let path = |p: &std::path::Path| p.to_string_lossy().into_owned();
            let open = |h: &mut Offscreen, folder: &std::path::Path| {
                let at = Location::local(folder);
                h.app().open(at.clone());
                assert!(h.run_until(PATIENCE, |h| {
                    let browser = h.app().browser();
                    browser.active_depth().and_then(|d| browser.location_at(d)) == Some(at.clone())
                        && h.app().columns.listed(0)
                }));
            };
            // Each result row's thumbnail is its own file's, wherever the headings put it.
            let own_thumbnails = |h: &Offscreen| {
                let palette = &h.app().palette;
                let items = palette.state.items();
                items.iter().enumerate().all(|(row, item)| {
                    item.kind != RowKind::Result || {
                        let at = super::results_before(items, row);
                        palette.thumbs.name_at(at) == Some(item.label.as_str())
                            && item.thumb == palette.thumbs.thumbnail_at(at)
                            && item.thumb.is_some()
                    }
                })
            };

            // 1. The folder's first eight results come first, then "Show 2 more", then the
            // rest under their own heading.
            open(&mut h, &grouped);
            query(&mut h, "pairing-");
            let rows = ids(&h);
            assert_eq!(rows[0], ":here");
            assert_eq!(&rows[9..], [":more", ":elsewhere", &*path(&away)]);
            let shown: std::collections::BTreeSet<_> = rows[1..9].iter().cloned().collect();
            assert!(
                shown
                    .iter()
                    .all(|id| pictures.iter().any(|p| path(p) == *id))
            );
            assert_eq!(shown.len(), 8);
            assert!(own_thumbnails(&h));
            let elsewhere = rows.iter().position(|id| *id == path(&away)).unwrap();
            let key = h.app().palette.state.items()[elsewhere].thumb.unwrap();
            wait_ready(&mut h, key);
            assert!(h.run_until(PATIENCE, |h| has_thumb(h, elsewhere) && has_thumb(h, 1)));

            // 2. "Show 2 more" shows the folder's other results, and the palette stays; the
            // rows that moved keep their own thumbnails.
            for _ in 0..8 {
                press(&mut h, Key::Down, Mods::default());
            }
            press(&mut h, Key::Enter, Mods::default());
            assert!(h.app().palette.state.is_open());
            assert!(h.run_until(PATIENCE, |h| {
                let rows = ids(h);
                rows.len() == 13 && rows[11] == ":elsewhere"
            }));
            assert!(own_thumbnails(&h));
            assert!(h.run_until(PATIENCE, |h| has_thumb(h, 12)));
            close_k(&mut h);

            // 3. "Show 2 more" from the previous query's rows leaves the next one's results
            // at eight.
            query(&mut h, "pairing-");
            assert_eq!(ids(&h)[9], ":more");
            h.runtime().update(|a, tx| {
                let polled = a.palette.state.set_query("pairing");
                super::route(a, polled, tx);
                super::search::act(a, ":more", tx);
            });
            settle(&mut h, None);
            assert_eq!(&ids(&h)[9..], [":more", ":elsewhere", &*path(&away)]);
            close_k(&mut h);

            // 4. A batch that brings the folder's first results takes the highlight from one
            // that had only others, unless the user chose a row.
            let item = |p: &std::path::Path| SearchItem::for_test(p.to_path_buf(), false);
            let outside = || vec![item(&away)];
            let all = || {
                pictures
                    .iter()
                    .chain([&away])
                    .map(|p| item(p))
                    .collect::<Vec<_>>()
            };
            let highlighted = |h: &Offscreen| {
                let state = &h.app().palette.state;
                state.highlighted_item().map(|item| item.id.clone())
            };
            query(&mut h, "pairing-");
            h.runtime().update(|a, tx| {
                super::search::answer(a, outside(), false, tx);
            });
            assert_eq!(highlighted(&h), Some(path(&away)));
            h.runtime().update(|a, tx| {
                super::search::answer(a, all(), true, tx);
            });
            assert_eq!(highlighted(&h), Some(path(&pictures[0])));
            h.runtime().update(|a, tx| {
                super::search::answer(a, outside(), false, tx);
            });
            press(&mut h, Key::Down, Mods::default());
            h.runtime().update(|a, tx| {
                super::search::answer(a, all(), true, tx);
            });
            assert_eq!(highlighted(&h), Some(path(&away)));
            close_k(&mut h);

            // A right-click chooses a row as the keys do, but only in the answer it was on.
            let right_click = |a: &mut App, tx: &mut Tx, id: String| {
                let row = a
                    .palette
                    .state
                    .items()
                    .iter()
                    .position(|item| item.id == id);
                a.palette.state.set_highlighted(row);
                let at = strata_components::contract::Point::new(4.0, 4.0);
                let intent =
                    strata_components::search_palette::PaletteIntent::ResultMenu { id, at };
                super::heard(a, intent, tx);
                a.palette.menu.close();
            };
            query(&mut h, "pairing-");
            let away_id = path(&away);
            h.runtime().update(move |a, tx| {
                super::search::answer(a, outside(), false, tx);
                right_click(a, tx, away_id);
                super::search::answer(a, all(), true, tx);
            });
            assert_eq!(highlighted(&h), Some(path(&away)));
            let away_id = path(&away);
            h.runtime().update(move |a, tx| {
                super::search::answer(a, outside(), false, tx);
                let polled = a.palette.state.set_query("pairing");
                super::route(a, polled, tx);
                right_click(a, tx, away_id);
                super::search::answer(a, outside(), false, tx);
                super::search::answer(a, all(), true, tx);
            });
            assert_eq!(highlighted(&h), Some(path(&pictures[0])));
            close_k(&mut h);

            // A right-clicked row that leaves the results stops being a choice, even if it
            // comes back.
            let others: Vec<_> = (1..=3)
                .map(|n| home.join(format!("pairing-other{n}.png")))
                .collect();
            let outsiders = move |n: usize| others[..n].iter().map(|p| item(p)).collect::<Vec<_>>();
            let third = path(&home.join("pairing-other3.png"));
            query(&mut h, "pairing-");
            h.runtime().update(move |a, tx| {
                super::search::answer(a, outsiders(3), false, tx);
                right_click(a, tx, third);
                super::search::answer(a, outsiders(2), false, tx);
                let mut every = all();
                every.extend(outsiders(3));
                super::search::answer(a, every, true, tx);
            });
            assert_eq!(highlighted(&h), Some(path(&pictures[0])));
            close_k(&mut h);

            // 5. Through a symbolic link, results (found at their real paths) show as ranked,
            // as from a folder holding none of them.
            let empty = home.join("empty");
            std::fs::create_dir(&empty).unwrap();
            open(&mut h, &empty);
            query(&mut h, "pairing-");
            let ranked = ids(&h);
            assert_eq!(ranked.len(), 11);
            close_k(&mut h);
            open(&mut h, &home.join("alias"));
            query(&mut h, "pairing-");
            assert_eq!(ids(&h), ranked);
            close_k(&mut h);

            // 6. A link to a folder above is not in the folder it leads to.
            open(&mut h, &back);
            query(&mut h, "back");
            assert_eq!(ids(&h), [path(&back)]);
            close_k(&mut h);

            // 7. Nothing in the folder matching: results show as ranked, without headings.
            open(&mut h, &grouped);
            query(&mut h, "pairing-away");
            assert_eq!(ids(&h), [path(&away)]);
        },
    );
}
