// SPDX-License-Identifier: MIT

use std::{
    cell::{Cell, RefCell},
    path::Path,
    time::Duration,
};

use strata_core::file_activity::HELD_FOR_OPERATION;
use strata_fs::services::{PreviewContent, content_search::ContentPlace};

use super::*;
use crate::{preview::media::START_DECODER, test_support::PATIENCE};

fn pdf() -> PreviewContent {
    PreviewContent::Pdf {
        png: png(80, 110),
        page: 0,
        pages: 30,
        text_layer: None,
    }
}

/// The PDF viewer shown: its id and 0-based page.
fn pdf_page(h: &Offscreen) -> Option<(u64, usize)> {
    match &h.app().preview.viewer {
        Viewer::Pdf(pdf) => Some((pdf.id(), pdf.state.current_page())),
        _ => None,
    }
}

/// Opens `path` from a content search, at `page` when given, and returns its load's request.
fn hit(h: &mut Offscreen, p: &Recorded, path: &Path, page: Option<u32>) -> usize {
    let path = path.to_path_buf();
    let asked = p.count();
    upd(h, move |a, tx| {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        crate::preview::show_search_hit(a, &path, name, page.map(ContentPlace::Page), tx);
    });
    p.wait_for(h, asked);
    asked
}

/// Previews `path` as a plain selection would, and returns its load's request.
fn plain(h: &mut Offscreen, p: &Recorded, path: &Path) -> usize {
    let path = path.to_path_buf();
    let asked = p.count();
    upd(h, move |a, tx| {
        crate::preview::session::show(a, file_entry(path), None, tx);
    });
    p.wait_for(h, asked);
    asked
}

fn shows_page(h: &mut Offscreen, page: usize) -> bool {
    h.run_until(PATIENCE, |h| pdf_page(h).is_some_and(|(_, at)| at == page))
}

hosted_test!(content_search_hits_open_pdfs_at_their_page, |h| {
    let p = Recorded::default();
    let dir = listed_with(
        &mut h,
        &[
            ("report.pdf", "%PDF-1.4\n"),
            ("other.pdf", "%PDF-1.4\n"),
            ("notes.txt", "notes\n"),
        ],
    );
    disable_auto_preview(&mut h);
    install(&mut h, &p);
    let (report, other) = (dir.path().join("report.pdf"), dir.path().join("other.pdf"));

    // A hit opens its PDF at its page; a plain search result in another opens at the first.
    p.answer(hit(&mut h, &p, &report, Some(12)), pdf());
    assert!(shows_page(&mut h, 11));
    p.answer(hit(&mut h, &p, &other, None), pdf());
    assert!(shows_page(&mut h, 0));

    // Another hit in the PDF shown loads it again, there, as a new viewer that lays out, and
    // ends a Find left open in it as another file does.
    let (shown, _) = pdf_page(&h).expect("other.pdf shown");
    upd(&mut h, |a, _| a.preview.drawer.start_find("alpha"));
    p.answer(hit(&mut h, &p, &other, Some(5)), pdf());
    assert!(h.run_until(PATIENCE, |h| {
        let laid_out = matches!(&h.app().preview.viewer,
            Viewer::Pdf(pdf) if pdf.state.visible().contains(&4));
        laid_out && pdf_page(h).is_some_and(|(viewer, page)| viewer != shown && page == 4)
    }));
    assert!(!h.app().preview.drawer.is_finding());

    // So does a hit with no page.
    let (shown, _) = pdf_page(&h).expect("other.pdf shown");
    p.answer(hit(&mut h, &p, &other, None), pdf());
    assert!(h.run_until(PATIENCE, |h| {
        pdf_page(h).is_some_and(|(viewer, _)| viewer != shown)
    }));

    // A file found by name, though, keeps the preview already showing it.
    let (shown, _) = pdf_page(&h).expect("other.pdf shown");
    let path = other.clone();
    upd(&mut h, move |a, tx| {
        crate::preview::show_search_file(a, &path, "other.pdf".to_owned(), tx);
    });
    while h.turn() {}
    assert_eq!(pdf_page(&h).map(|(viewer, _)| viewer), Some(shown));

    // A hit's page goes with its load: a load of another file, or the preview letting go of
    // the file, drops it, and a later plain preview of its file opens at the first page.
    hit(&mut h, &p, &report, Some(12));
    plain(&mut h, &p, &dir.path().join("notes.txt"));
    p.answer(plain(&mut h, &p, &report), pdf());
    assert!(shows_page(&mut h, 0));
    hit(&mut h, &p, &other, Some(12));
    upd(&mut h, crate::preview::session::close);
    p.answer(plain(&mut h, &p, &other), pdf());
    assert!(shows_page(&mut h, 0));

    // A selection moving off a hit's file while it loads takes its page with it, even when it
    // comes back before anything else loads.
    hit(&mut h, &p, &report, Some(12));
    let notes = file_entry(dir.path().join("notes.txt"));
    let back = file_entry(report.clone());
    let asked = p.count();
    upd(&mut h, move |a, tx| {
        crate::preview::session::show_after_focus_change(a, notes, None, tx);
        crate::preview::session::show_after_focus_change(a, back, None, tx);
    });
    assert!(h.app().preview.jump.is_none());
    p.wait_for(&mut h, asked);
    p.answer(asked, pdf());
    assert!(shows_page(&mut h, 0));

    // A hit whose preview fails takes its page with it.
    p.fail(hit(&mut h, &p, &report, Some(3)), "damaged");
    assert!(h.run_until(PATIENCE, |h| h.app().preview.jump.is_none()
        && pdf_page(h).is_none()));
    p.answer(hit(&mut h, &p, &report, Some(9)), pdf());
    assert!(shows_page(&mut h, 8));

    // A hit opened while the drawer is suspended (too narrow), here in the PDF already shown,
    // opens at its page once the drawer shows it.
    set_drawer_suspended(&mut h, true);
    let asked = p.count();
    let path = report.clone();
    upd(&mut h, move |a, tx| {
        let place = Some(ContentPlace::Page(20));
        crate::preview::show_search_hit(a, &path, "report.pdf".to_owned(), place, tx);
    });
    set_drawer_suspended(&mut h, false);
    p.wait_for(&mut h, asked);
    p.answer(asked, pdf());
    assert!(shows_page(&mut h, 19));
    assert!(h.app().preview.jump.is_none());
});

thread_local! {
    /// Decoders starting at this tick or later are held by a file operation.
    static HELD_FROM: Cell<Option<u32>> = const { Cell::new(None) };
    static TICKS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

/// A 10 s recording whose decoders [`HELD_FROM`] holds; records where each started one starts.
fn held_from(media: SandboxedMedia, tick: u32) -> Result<Session, String> {
    if HELD_FROM.get().is_some_and(|from| tick >= from) {
        return Err(HELD_FOR_OPERATION.to_owned());
    }
    TICKS.with_borrow_mut(|ticks| ticks.push(tick));
    audio_10s(media, tick)
}

/// Opens `path`, a recording, from a content search at 4 s; answers the load and its retry.
fn held_hit(h: &mut Offscreen, p: &Recorded, path: &Path) {
    let asked = p.count();
    let shown = path.to_path_buf();
    upd(h, move |a, tx| {
        let place = Some(ContentPlace::Time(Duration::from_secs(4)));
        crate::preview::show_search_hit(a, &shown, "talk.mp3".to_owned(), place, tx);
    });
    p.wait_for(h, asked);
    p.answer_as(asked, "audio/mpeg", sandboxed(path.to_path_buf(), true));
    p.wait_for(h, asked + 1);
    HELD_FROM.set(None);
    p.answer_as(asked + 1, "audio/mpeg", sandboxed(path.to_path_buf(), true));
}

hosted_test!(
    content_search_hits_held_before_their_time_start_there,
    |h| {
        let p = Recorded::default();
        let dir = listed_with(&mut h, &[("talk.mp3", "")]);
        disable_auto_preview(&mut h);
        install(&mut h, &p);
        let talk = dir.path().join("talk.mp3");
        START_DECODER.set(Some(held_from));
        let tick = strata_preview::media::seek_tick(4_000_000, 10_000_000);

        // A file operation holds the decoder past its own retries before it reached the hit's
        // time, before the header or once restarted there: the recording loads again, and once
        // the operation ends it starts at the hit's time (audio keeps no resume position).
        for held in [0, tick] {
            TICKS.with_borrow_mut(Vec::clear);
            HELD_FROM.set(Some(held));
            held_hit(&mut h, &p, &talk);
            let started = h.run_until(PATIENCE, |_| {
                TICKS.with_borrow(|ticks| ticks.last() == Some(&tick))
            });
            let ticks = TICKS.with_borrow(Clone::clone);
            assert!(started, "held from {held}: {ticks:?}");
        }
        START_DECODER.set(None);
    }
);
