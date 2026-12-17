// SPDX-License-Identifier: MIT

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use strata_core::i18n::{count_u64, file_size, tr};
use strata_fs::services::content_search::{
    Asked, Caution, Consent, ContentError, ContentStatus, IndexRequest, IndexRun, RequestState,
    Requested,
};

use super::{
    BACKOFF, BACKOFF_MAX, Folder, Here, RECOVER, RETRIES, consent_detail, consent_label, failure,
    folder_name,
};

fn here_in(name: &str, state: Folder) -> Here {
    Here {
        token: 1,
        listed: PathBuf::from(format!("/synthetic/strata-indexing-test/{name}")),
        roots: None,
        state,
        ask: true,
        prompted: HashSet::new(),
        row_confirmed: false,
        followed: None,
        retries: 0,
        recovery: None,
        quiet: false,
    }
}

fn offline() -> ContentError {
    ContentError::Offline("socket absent".to_owned())
}

fn refused() -> ContentError {
    ContentError::Failed("invalid_request: not a folder".to_owned())
}

fn requested(id: u64, root: &Path) -> Asked {
    Asked::Request(Requested {
        id,
        state: RequestState::Running,
        roots: vec![root.to_path_buf()],
        joined: false,
        pending_files: Some(2),
    })
}

fn consent_for(root: &Path) -> Asked {
    Asked::Consent(Consent {
        why: vec![Caution::Size],
        roots: vec![root.to_path_buf()],
        pending_files: 2,
        pending_bytes: super::LARGE + 1,
    })
}

fn empty_status(instance: &str) -> ContentStatus {
    ContentStatus {
        instance: instance.to_owned(),
        ..ContentStatus::default()
    }
}

fn status_with(instance: &str, id: u64, root: &Path) -> ContentStatus {
    ContentStatus {
        instance: instance.to_owned(),
        requests: vec![IndexRequest {
            id,
            state: RequestState::Running,
            run: IndexRun {
                roots: vec![root.to_path_buf()],
                scanning: false,
                total_files: 2,
                total_bytes: 900,
                done_files: 1,
                done_bytes: 400,
            },
            error: None,
        }],
        ..ContentStatus::default()
    }
}

#[test]
fn recovery_backs_off_to_deadline_and_fails_with_offline_or_could_not_index() {
    let expected_waits = [
        BACKOFF,
        Duration::from_millis(500),
        Duration::from_secs(1),
        BACKOFF_MAX,
        BACKOFF_MAX,
        BACKOFF_MAX,
        BACKOFF_MAX,
        Duration::from_millis(250),
    ];
    let total: Duration = expected_waits.iter().copied().sum();
    assert_eq!(total, RECOVER);

    for (name, trigger, keep_failing_offline) in [
        ("shutting_down_then_offline", Asked::ShuttingDown, true),
        ("interrupted_then_offline", Asked::Interrupted, true),
        ("repeated_shutting_down", Asked::ShuttingDown, false),
        ("repeated_interrupted", Asked::Interrupted, false),
    ] {
        let mut here = here_in(name, Folder::Checking);
        let t0 = Instant::now();
        let mut now = t0;

        let mut waits = Vec::new();
        let Some(first) = here.asked(trigger.clone(), None, now) else {
            panic!("{name}: expected recovery wait on initial trigger");
        };
        assert_eq!(here.state, Folder::Checking);
        assert!(here.ask);
        waits.push(first);
        now += first;

        loop {
            let next = if keep_failing_offline {
                here.not_asked(&offline(), now)
            } else {
                here.asked(trigger.clone(), None, now)
            };
            match next {
                Some(wait) => {
                    assert!(
                        !wait.is_zero(),
                        "{name}: recovery must never schedule a zero-delay spin"
                    );
                    assert_eq!(here.state, Folder::Checking);
                    assert!(here.ask);
                    waits.push(wait);
                    now += wait;
                }
                None => break,
            }
        }

        assert_eq!(waits, expected_waits, "{name}: backoff schedule mismatch");
        assert_eq!(now.duration_since(t0), RECOVER);
        assert!(!here.ask);
        assert!(here.recovery.is_none());
        let expected_error = if keep_failing_offline {
            tr("media-index is not running.")
        } else {
            tr("Could not index")
        };
        assert_eq!(here.state, Folder::Failed(expected_error));
    }
}

#[test]
fn recovery_succeeds_before_and_at_deadline_and_clears_state() {
    for (name, fail_steps) in [
        ("after_3s_outage", 4usize),
        ("on_clamped_final_probe_at_deadline", 8usize),
    ] {
        let mut here = here_in(name, Folder::Checking);
        let root = here.listed.clone();
        let t0 = Instant::now();
        let mut now = t0;

        let Some(wait) = here.asked(Asked::ShuttingDown, None, now) else {
            panic!("{name}: expected initial backoff");
        };
        now += wait;

        for step in 1..fail_steps {
            let Some(wait) = here.not_asked(&offline(), now) else {
                panic!("{name}: unexpectedly gave up at step {step}");
            };
            assert_eq!(here.state, Folder::Checking);
            now += wait;
        }
        assert!(
            now.duration_since(t0) >= Duration::from_secs(3),
            "{name}: outage duration was {:?}",
            now.duration_since(t0)
        );

        let next = here.asked(requested(1, &root), None, now);
        assert_eq!(next, Some(Duration::ZERO));
        assert_eq!(here.state, Folder::Indexing(None));
        assert!(here.recovery.is_none());
        assert!(!here.ask);

        // Confirm `Asked::Request` cleared `recovery`: a much later restart past the original
        // deadline starts a fresh 10 s recovery window at the initial backoff.
        let later = t0 + RECOVER + Duration::from_secs(5);
        assert_eq!(here.asked(Asked::ShuttingDown, None, later), Some(BACKOFF));
        assert_eq!(here.state, Folder::Checking);
    }
}

#[test]
fn recover_sets_checking_heading_from_any_prior_state() {
    let prior_states = [
        ("from_indexed", Folder::Indexed),
        ("from_indexing", Folder::Indexing(None)),
        ("from_paused", Folder::Paused),
        ("from_failed", Folder::Failed("old failure".to_owned())),
    ];
    for (name, initial) in prior_states {
        let mut here = here_in(name, initial);
        let now = Instant::now();
        assert_eq!(here.asked(Asked::ShuttingDown, None, now), Some(BACKOFF));
        assert_eq!(here.state, Folder::Checking, "{name}");
    }
}

#[test]
fn initial_offline_and_explicit_refusal_during_recovery_fail_at_once() {
    let now = Instant::now();

    // Fresh opening with daemon offline fails immediately.
    let mut fresh = here_in("fresh_offline", Folder::Checking);
    assert_eq!(fresh.not_asked(&offline(), now), None);
    assert_eq!(
        fresh.state,
        Folder::Failed(tr("media-index is not running."))
    );
    assert!(!fresh.ask);
    assert!(fresh.recovery.is_none());

    // Explicit refusal during active recovery fails immediately without waiting for the deadline.
    for (name, trigger) in [
        ("refusal_after_shutting_down", Asked::ShuttingDown),
        ("refusal_after_interrupted", Asked::Interrupted),
    ] {
        let mut here = here_in(name, Folder::Checking);
        let Some(wait) = here.asked(trigger, None, now) else {
            panic!("{name}: expected recovery");
        };
        let err = refused();
        assert_eq!(here.not_asked(&err, now + wait), None);
        assert_eq!(here.state, Folder::Failed(failure(&err)));
        assert!(!here.ask);
        assert!(here.recovery.is_none());
    }
}

#[test]
fn consent_reply_clears_recovery_and_resets_window_for_later_restart() {
    let mut here = here_in("consent_resets_recovery", Folder::Checking);
    let root = here.listed.clone();
    let t0 = Instant::now();

    let Some(wait) = here.asked(Asked::Interrupted, None, t0) else {
        panic!("expected recovery after interrupted ask");
    };
    let t1 = t0 + wait;
    assert_eq!(
        here.asked(consent_for(&root), None, t1),
        Some(super::WAITING)
    );
    assert!(here.recovery.is_none());
    assert_eq!(here.retries, 0);

    // An immediate Offline after consent (not preceded by a new shutdown/cut-off) fails at once.
    let mut after_consent = here_in("offline_after_consent", Folder::Checking);
    let root_b = after_consent.listed.clone();
    let _ = after_consent.asked(Asked::Interrupted, None, t0);
    let _ = after_consent.asked(consent_for(&root_b), None, t1);
    assert_eq!(after_consent.not_asked(&offline(), t1), None);
    assert_eq!(
        after_consent.state,
        Folder::Failed(tr("media-index is not running."))
    );

    // Past the original 10 s deadline, a new interruption after consent gets a fresh window and
    // initial backoff.
    let later = t0 + RECOVER + Duration::from_secs(2);
    assert_eq!(here.asked(Asked::Interrupted, None, later), Some(BACKOFF));
    assert_eq!(here.state, Folder::Checking);
    assert_eq!(
        here.not_asked(&offline(), later + BACKOFF),
        Some(Duration::from_millis(500))
    );
}

#[test]
fn slow_delayed_asks_respect_original_deadline_without_extending_it() {
    let mut here = here_in("slow_asks", Folder::Checking);
    let t0 = Instant::now();

    assert_eq!(here.asked(Asked::Interrupted, None, t0), Some(BACKOFF));
    // Ask 2 takes 6 s to be interrupted: remaining is 4 s, next backoff is 500 ms.
    let t1 = t0 + Duration::from_secs(6);
    assert_eq!(
        here.asked(Asked::Interrupted, None, t1),
        Some(Duration::from_millis(500))
    );
    // Ask 3 lands right at t0 + 10 s (exact deadline): fails immediately with no zero-delay spin.
    let t2 = t0 + RECOVER;
    assert_eq!(here.not_asked(&offline(), t2), None);
    assert_eq!(
        here.state,
        Folder::Failed(tr("media-index is not running."))
    );
}

#[test]
fn lost_followed_request_recovers_if_offline_while_crashy_daemon_still_caps_at_retries() {
    let mut here = here_in("lost_then_offline", Folder::Checking);
    let root = here.listed.clone();
    let t0 = Instant::now();

    // Follow a request, then lose it RETRIES (3) times in a row on `read`.
    for attempt in 1..=RETRIES {
        assert_eq!(
            here.asked(requested(u64::from(attempt), &root), None, t0),
            Some(Duration::ZERO)
        );
        assert_eq!(
            here.read(&empty_status("inst-1"), t0),
            (Some(Duration::ZERO), false)
        );
        assert_eq!(here.retries, attempt);
    }

    // On the 3rd lost request's re-ask (`retries == RETRIES`), hitting Offline enters the full
    // time-bounded recovery window instead of short-circuiting on `retries >= RETRIES`.
    let mut now = t0;
    let Some(wait) = here.not_asked(&offline(), now) else {
        panic!("expected recovery after lost followed request went offline");
    };
    assert_eq!(wait, BACKOFF);
    assert_eq!(here.state, Folder::Checking);
    assert_eq!(here.retries, RETRIES);
    now += wait;

    // Daemon comes back and accepts the ask, then crashes again -> 4th loss hits `retries >= 3`.
    assert_eq!(
        here.asked(requested(4, &root), None, now),
        Some(Duration::ZERO)
    );
    assert!(here.recovery.is_none());
    assert_eq!(here.retries, RETRIES);
    assert_eq!(here.read(&empty_status("inst-2"), now), (None, false));
    assert_eq!(here.state, Folder::Failed(tr("Could not index")));
    assert!(!here.ask);

    // Confirm a surviving request in `read` resets `retries` back to 0.
    let mut healthy = here_in("healthy_reset", Folder::Checking);
    let root_h = healthy.listed.clone();
    assert_eq!(
        healthy.asked(requested(1, &root_h), None, t0),
        Some(Duration::ZERO)
    );
    assert_eq!(
        healthy.read(&empty_status("inst-1"), t0),
        (Some(Duration::ZERO), false)
    );
    assert_eq!(healthy.retries, 1);
    assert_eq!(
        healthy.asked(requested(2, &root_h), None, t0),
        Some(Duration::ZERO)
    );
    assert_eq!(
        healthy.read(&status_with("inst-2", 2, &root_h), t0).0,
        Some(super::POLL)
    );
    assert_eq!(healthy.retries, 0);
}

#[test]
fn consent_label_uses_folder_wording_when_zero_files_pending_and_counts_otherwise() {
    let root = folder_name(Path::new("/"));
    assert_eq!(root, "/");

    for (files, bytes, folder) in [
        (0, 0, "home"),
        (0, 4096, root.as_str()),
        (1, 0, "home"),
        (2, 900, "nas"),
    ] {
        let label = consent_label(files, bytes, folder);
        if files == 0 {
            assert_eq!(
                label,
                rust_i18n::t!("Index everything in %{folder}", folder = folder)
            );
            assert!(!label.contains(&count_u64("files", 0)));
            assert!(!label.contains(&file_size(0)));
        } else {
            assert_eq!(
                label,
                rust_i18n::t!(
                    "Index %{files} (%{size}) in %{folder}",
                    files = count_u64("files", files),
                    size = file_size(bytes),
                    folder = folder
                )
            );
        }
    }
}

#[test]
fn consent_detail_uses_gravest_caution_and_empty_when_none() {
    let cases: &[(&[Caution], String)] = &[
        (
            &[Caution::Root, Caution::Home, Caution::Size],
            tr("The whole file system"),
        ),
        (
            &[Caution::Home, Caution::Size],
            tr("Your whole home folder"),
        ),
        (
            &[Caution::Network, Caution::Size],
            tr("A network share: every file is read over the network"),
        ),
        (&[], String::new()),
    ];
    for (why, expected) in cases {
        assert_eq!(consent_detail(why), *expected, "{why:?}");
    }
}
