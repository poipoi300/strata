// SPDX-License-Identifier: MIT

use strata_fs::services::{PreviewContent, content_search::ContentPlace};

use super::*;
use crate::test_support::PATIENCE;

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
    // A hit's page, then a file with none: the page armed for one file never reaches another.
    for (name, place, first) in [
        ("report.pdf", Some(ContentPlace::Page(12)), 11),
        ("other.pdf", None, 0),
    ] {
        let path = dir.path().join(name);
        let asked = p.count();
        upd(&mut h, move |a, tx| {
            crate::preview::show_search_file(a, &path, name.to_owned(), place, tx);
        });
        p.wait_for(&mut h, asked);
        p.answer(
            asked,
            PreviewContent::Pdf {
                png: png(80, 110),
                page: 0,
                pages: 30,
                text_layer: None,
            },
        );
        assert!(
            h.run_until(PATIENCE, |h| matches!(
                &h.app().preview.viewer,
                Viewer::Pdf(pdf) if pdf.state.current_page() == first
                    && pdf.state.page_input_text() == (first + 1).to_string()
            )),
            "{name}"
        );
    }
    let pdf_page = |h: &Offscreen| match &h.app().preview.viewer {
        Viewer::Pdf(pdf) => Some((pdf.id(), pdf.state.current_page())),
        _ => None,
    };

    // Another hit in the PDF already shown moves the same viewer there.
    let (shown, _) = pdf_page(&h).expect("other.pdf shown");
    let other = dir.path().join("other.pdf");
    upd(&mut h, move |a, tx| {
        let place = Some(ContentPlace::Page(5));
        crate::preview::show_search_file(a, &other, "other.pdf".to_owned(), place, tx);
    });
    assert!(h.run_until(PATIENCE, |h| pdf_page(h) == Some((shown, 4))));

    // A hit's page dropped by previewing another file never comes back with a plain preview.
    let report = dir.path().join("report.pdf");
    let hit = report.clone();
    let asked = p.count();
    upd(&mut h, move |a, tx| {
        let place = Some(ContentPlace::Page(12));
        crate::preview::show_search_file(a, &hit, "report.pdf".to_owned(), place, tx);
    });
    p.wait_for(&mut h, asked);
    let mut asked = asked;
    for path in [dir.path().join("notes.txt"), report] {
        asked = p.count();
        upd(&mut h, move |a, tx| {
            crate::preview::session::show(a, file_entry(path), None, tx);
        });
        p.wait_for(&mut h, asked);
    }
    p.answer(
        asked,
        PreviewContent::Pdf {
            png: png(80, 110),
            page: 0,
            pages: 30,
            text_layer: None,
        },
    );
    assert!(h.run_until(PATIENCE, |h| {
        pdf_page(h).is_some_and(|(viewer, page)| viewer != shown && page == 0)
    }));
    assert!(h.app().preview.jump.is_none());

    // A hit dismissed while it loads never comes back with a plain preview of its file.
    let pdf_answer = || PreviewContent::Pdf {
        png: png(80, 110),
        page: 0,
        pages: 30,
        text_layer: None,
    };
    let other = dir.path().join("other.pdf");
    let (hit, plain) = (other.clone(), other.clone());
    let asked = p.count();
    upd(&mut h, move |a, tx| {
        let place = Some(ContentPlace::Page(12));
        crate::preview::show_search_file(a, &hit, "other.pdf".to_owned(), place, tx);
        crate::preview::session::close(a, tx);
    });
    p.wait_for(&mut h, asked);
    let asked = p.count();
    upd(&mut h, move |a, tx| {
        crate::preview::session::show(a, file_entry(plain), None, tx);
    });
    p.wait_for(&mut h, asked);
    p.answer(asked, pdf_answer());
    assert!(h.run_until(PATIENCE, |h| pdf_page(h).is_some_and(|(_, page)| page == 0)));

    // A hit opened while the drawer is suspended (too narrow) opens at its page once it shows.
    set_drawer_suspended(&mut h, true);
    let report = dir.path().join("report.pdf");
    let asked = p.count();
    upd(&mut h, move |a, tx| {
        let place = Some(ContentPlace::Page(7));
        crate::preview::show_search_file(a, &report, "report.pdf".to_owned(), place, tx);
    });
    set_drawer_suspended(&mut h, false);
    p.wait_for(&mut h, asked);
    p.answer(asked, pdf_answer());
    assert!(h.run_until(PATIENCE, |h| pdf_page(h).is_some_and(|(_, page)| page == 6)));
});
