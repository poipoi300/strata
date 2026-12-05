// SPDX-License-Identifier: MIT

use strata_fs::services::{PreviewContent, content_search::ContentPlace};

use super::*;
use crate::test_support::PATIENCE;

hosted_test!(content_search_hits_open_pdfs_at_their_page, |h| {
    let p = Recorded::default();
    let dir = listed_with(
        &mut h,
        &[("report.pdf", "%PDF-1.4\n"), ("other.pdf", "%PDF-1.4\n")],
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
});
