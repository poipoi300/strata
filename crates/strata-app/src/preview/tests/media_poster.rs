// SPDX-License-Identifier: MIT

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::AtomicBool,
        mpsc::{self, Sender},
    },
    time::Duration,
};

use strata_components::{
    media_player::{MediaKind, MediaState},
    thumbnails::Outcome,
};
use strata_core::model::Location;
use strata_fs::services::{PreviewContent, SandboxedMedia};
use strata_preview::{
    media::{Header, storyboard as preview_storyboard},
    sandbox::media::{Session, StoryboardEvent, fixtures},
};

use super::*;
use crate::{
    host::offscreen::Offscreen,
    preview::media::{
        MEDIA_KEY, MockStoryboard, START_DECODER, START_STORYBOARD, clear_storyboard_cache,
        forget_position, remember_position,
    },
    test_support::PATIENCE,
    thumbnails::{self, Made},
};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct GateState {
    label: &'static str,
    max_opens: usize,
    opens: usize,
    first_size: Option<(i32, i32)>,
    released: bool,
    waiters: Vec<Sender<()>>,
}

struct FrameGate {
    state: Mutex<GateState>,
}

impl FrameGate {
    fn new(label: &'static str, max_opens: usize) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(GateState {
                label,
                max_opens,
                opens: 0,
                first_size: None,
                released: false,
                waiters: Vec::new(),
            }),
        })
    }

    fn release(&self) {
        let waiters = {
            let mut state = lock(&self.state);
            state.released = true;
            std::mem::take(&mut state.waiters)
        };
        for tx in waiters {
            let _ = tx.send(());
        }
    }

    fn open(&self, header: Header, size: (i32, i32)) -> Result<Session, String> {
        let mut state = lock(&self.state);
        assert!(
            state.opens < state.max_opens,
            "gated decoder opened {} times for '{}', expected at most {} \
             (header {}x{}, size {}x{}, audio={}, start_tick={})",
            state.opens + 1,
            state.label,
            state.max_opens,
            header.width,
            header.height,
            size.0,
            size.1,
            header.audio,
            header.start_tick,
        );
        if state.opens > 0 {
            assert!(
                state.released && state.first_size.is_some_and(|first| first != size),
                "unexpected non-resize reopen #{} for '{}' \
                 (released={}, first_size={:?}, size={:?}, header {}x{}, start_tick={})",
                state.opens + 1,
                state.label,
                state.released,
                state.first_size,
                size,
                header.width,
                header.height,
                header.start_tick,
            );
        }
        let (tx, rx) = mpsc::channel();
        // `gated_stream` only acquires a worker slot and spawns a thread; transient busy
        // errors return before mutating `state` so `Stream`'s retry does not consume `max_opens`.
        let session = fixtures::gated_stream(header, rx)?;
        state.opens += 1;
        state.first_size.get_or_insert(size);
        if state.released {
            let _ = tx.send(());
        } else {
            state.waiters.push(tx);
        }
        Ok(session)
    }
}

static FRAME_GATE: Mutex<Option<Arc<FrameGate>>> = Mutex::new(None);
static SB_SENDERS: Mutex<Vec<Sender<StoryboardEvent>>> = Mutex::new(Vec::new());

fn disarm_gate() {
    *lock(&FRAME_GATE) = None;
}

struct PosterHooks(Vec<PathBuf>);
impl PosterHooks {
    fn new() -> Self {
        clear_storyboard_cache();
        disarm_gate();
        lock(&SB_SENDERS).clear();
        START_DECODER.set(None);
        START_STORYBOARD.set(None);
        Self(Vec::new())
    }
}
impl Drop for PosterHooks {
    fn drop(&mut self) {
        START_DECODER.set(None);
        START_STORYBOARD.set(None);
        disarm_gate();
        lock(&SB_SENDERS).clear();
        clear_storyboard_cache();
        for p in &self.0 {
            forget_position(p);
        }
    }
}

fn gated(media: &SandboxedMedia, header: Header) -> Result<Session, String> {
    let size = (media.size.width, media.size.height);
    let gate = lock(&FRAME_GATE).clone().unwrap_or_else(|| {
        panic!(
            "gated decoder opened without an armed frame gate \
             (header {}x{}, size {}x{}, audio={}, start_tick={})",
            header.width, header.height, size.0, size.1, header.audio, header.start_tick,
        )
    });
    gate.open(header, size)
}
fn gated_video(media: SandboxedMedia, t: u32) -> Result<Session, String> {
    gated(
        &media,
        Header {
            width: 64,
            height: 36,
            audio: false,
            duration_us: 10_000_000,
            start_tick: t,
            raw_video: false,
        },
    )
}
fn gated_audio(media: SandboxedMedia, t: u32) -> Result<Session, String> {
    gated(
        &media,
        Header {
            width: 0,
            height: 0,
            audio: true,
            duration_us: 10_000_000,
            start_tick: t,
            raw_video: false,
        },
    )
}
fn fast_video(_: SandboxedMedia, t: u32) -> Result<Session, String> {
    make_stream(64, 36, false, 10_000_000, t)
}
fn mock_sb(_: SandboxedMedia, _: u32) -> Option<MockStoryboard> {
    let (tx, rx) = mpsc::channel();
    lock(&SB_SENDERS).push(tx);
    Some(MockStoryboard::new(rx, Arc::new(AtomicBool::new(false))))
}
fn arm_gate(label: &'static str, max_opens: usize) -> Arc<FrameGate> {
    let gate = FrameGate::new(label, max_opens);
    *lock(&FRAME_GATE) = Some(Arc::clone(&gate));
    gate
}
fn wait_thumb(h: &mut Offscreen, name: &str) -> rune::Pixels {
    let find = |h: &Offscreen| {
        (0..)
            .map_while(|i| h.app().browser.entry_at(0, i))
            .find(|e| e.display_name == name)
    };
    assert!(h.run_until(PATIENCE, |h| {
        find(h).is_some_and(|e| thumbnails::cached(h.app(), &e).is_some())
    }));
    thumbnails::cached(h.app(), &find(h).unwrap()).unwrap().0
}

hosted_test!(
    video_poster_stand_in_storyboard_resume_exclusions_and_failure_clear,
    |h| {
        let mut hooks = PosterHooks::new();
        let _rg = thumbnails::install_test_render(|_, _| {
            Made::from(Outcome::Ready {
                width: 16,
                height: 9,
                rgba: vec![77; 16 * 9 * 4],
            })
        });

        let p = Recorded::default();
        install(&mut h, &p);
        let dir = listed_with(
            &mut h,
            &[
                ("alpha.mp4", MP4),
                ("song.mp3", MP3),
                ("anim.gif", GIF),
                ("broken.mp4", MP4),
            ],
        );
        disable_auto_preview(&mut h);
        set_prefs(&mut h, |s| s.reduce_motion = true);

        let alpha = dir.path().join("alpha.mp4");
        hooks.0.push(alpha.clone());
        let thumb = wait_thumb(&mut h, "alpha.mp4");
        let _ = (
            wait_thumb(&mut h, "anim.gif"),
            wait_thumb(&mut h, "broken.mp4"),
        );

        // 1. Gated video shows cached browser thumbnail as stand-in; frame 1 replaces it.
        // Allow up to 2 opens: the initial stream and a post-first-frame `DecodeSize` resize.
        let gate = arm_gate("alpha.mp4 stand-in", 2);
        START_DECODER.set(Some(gated_video));
        START_STORYBOARD.set(Some(mock_sb));
        select(&mut h, &Location::local(&alpha));
        focus_view(&mut h);
        space(&mut h);
        answer_media(&mut h, &p, 0, "alpha.mp4", "video/mp4", false);

        wait_media(
            &mut h,
            |s| s.clip().kind == MediaKind::Video && s.poster().is_some(),
            "stand-in",
        );
        let st = media_state(&h).unwrap();
        let sk = format!("{MEDIA_KEY}-stand-in");
        assert!(
            !st.has_frame()
                && st.stand_in_shown()
                && st.aspect() == Some(16.0 / 9.0)
                && has_element_key(&h, &sk)
        );
        assert_eq!(
            (
                st.poster().unwrap().signature(),
                st.poster().unwrap().size()
            ),
            (thumb.signature(), (16, 9))
        );

        gate.release();
        wait_media(&mut h, |s| s.has_frame() && !s.stand_in_shown(), "frame 1");
        assert!(media_state(&h).unwrap().poster().is_none() && !has_element_key(&h, &sk));

        // 2. Storyboard cell 6 preferred on 7.5s resume; 0s falls back to browser thumbnail.
        assert!(h.run_until(PATIENCE, |_| !lock(&SB_SENDERS).is_empty()));
        let tx = lock(&SB_SENDERS).remove(0);
        let sheet = preview_storyboard::Sheet {
            width: 128,
            height: 72,
            count: 8,
            duration_us: 10_000_000,
        };
        tx.send(StoryboardEvent::Sheet(sheet)).unwrap();
        tx.send(StoryboardEvent::Cell {
            index: 0,
            pixels: vec![11; sheet.cell_bytes()],
        })
        .unwrap();
        tx.send(StoryboardEvent::Cell {
            index: 6,
            pixels: vec![222; sheet.cell_bytes()],
        })
        .unwrap();
        tx.send(StoryboardEvent::Finished).unwrap();
        wait_media(
            &mut h,
            |s| s.storyboard().is_some_and(|b| b.loaded() == 2),
            "sb",
        );
        let (ci, csig) = media_state(&h)
            .and_then(MediaState::storyboard)
            .and_then(|b| b.nearest(Duration::from_micros(7_500_000)))
            .map(|(i, px)| (i, px.signature()))
            .unwrap();
        assert_eq!(ci, 6);

        for (req, pos_us, label, exp_sig, exp_px) in [
            (
                1,
                7_500_000,
                "alpha.mp4 resume poster (7.5s)",
                csig,
                Some(222u8),
            ),
            (
                2,
                0,
                "alpha.mp4 fallback poster (0s)",
                thumb.signature(),
                None,
            ),
        ] {
            space(&mut h);
            remember_position(alpha.clone(), pos_us);
            let _ = arm_gate(label, 1);
            START_DECODER.set(Some(gated_video));
            space(&mut h);
            answer_media(&mut h, &p, req, "alpha.mp4", "video/mp4", false);
            wait_media(
                &mut h,
                |s| s.clip().kind == MediaKind::Video && s.poster().is_some(),
                "poster",
            );
            let poster = media_state(&h).unwrap().poster().unwrap();
            assert!(!media_state(&h).unwrap().has_frame() && poster.signature() == exp_sig);
            if let Some(b) = exp_px {
                assert_eq!(poster.to_rgba().unwrap().2[0], b);
            }
        }

        // 3. Audio, GIF, pre-stream failure & decode failure omit/clear video poster.
        for (i, name, ct, kind, dec) in [
            (
                3,
                "song.mp3",
                "audio/mpeg",
                MediaKind::Audio,
                gated_audio as fn(_, _) -> _,
            ),
            (
                4,
                "anim.gif",
                "image/gif",
                MediaKind::Animation,
                gated_video as fn(_, _) -> _,
            ),
        ] {
            space(&mut h);
            let _ = arm_gate(name, 1);
            START_DECODER.set(Some(dec));
            select(&mut h, &Location::local(dir.path().join(name)));
            focus_view(&mut h);
            space(&mut h);
            answer_media(&mut h, &p, i, name, ct, false);
            wait_media(&mut h, |s| s.clip().kind == kind, name);
            assert!(media_state(&h).and_then(MediaState::poster).is_none());
        }

        disarm_gate();
        for (i, dec, content) in [
            (5, fast_video as fn(_, _) -> _, PreviewContent::Media),
            (
                6,
                (|_, _| fixtures::failing_stream()) as fn(_, _) -> _,
                sandboxed(dir.path().join("broken.mp4"), false),
            ),
        ] {
            START_DECODER.set(Some(dec));
            if i == 5 {
                select(&mut h, &Location::local(dir.path().join("broken.mp4")));
            } else {
                space(&mut h);
                space(&mut h);
            }
            p.wait_for(&mut h, i);
            p.answer_as(i, "video/mp4", content);
            wait_media(
                &mut h,
                |s| s.clip().kind == MediaKind::Video && s.error().is_some(),
                "fail",
            );
            assert!(media_state(&h).and_then(MediaState::poster).is_none());
        }
    }
);
