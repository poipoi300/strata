// SPDX-License-Identifier: MIT

use std::path::Path;

use strata_fs::services::{PreviewContent, content_search::ContentPlace};

use super::*;
use crate::test_support::PATIENCE;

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
        crate::preview::show_search_file(a, &path, name, page.map(ContentPlace::Page), tx);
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

    // Another hit in the PDF shown loads it again, there, as a new viewer that lays out.
    let (shown, _) = pdf_page(&h).expect("other.pdf shown");
    p.answer(hit(&mut h, &p, &other, Some(5)), pdf());
    assert!(h.run_until(PATIENCE, |h| {
        let laid_out = matches!(&h.app().preview.viewer,
            Viewer::Pdf(pdf) if pdf.state.visible().contains(&4));
        laid_out && pdf_page(h).is_some_and(|(viewer, page)| viewer != shown && page == 4)
    }));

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
        crate::preview::show_search_file(a, &path, "report.pdf".to_owned(), place, tx);
    });
    set_drawer_suspended(&mut h, false);
    p.wait_for(&mut h, asked);
    p.answer(asked, pdf());
    assert!(shows_page(&mut h, 19));
    assert!(h.app().preview.jump.is_none());
});
