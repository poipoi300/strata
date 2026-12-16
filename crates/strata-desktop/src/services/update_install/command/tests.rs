// SPDX-License-Identifier: MIT

use super::super::tests::{release_after, write_busy_exec};
use super::*;

#[test]
fn verifier_command_enforces_timeout_output_cap_and_cancellation() {
    assert!(
        matches!(run(Command::new("sh").args(["-c", "exec sleep 60"]), &InstallCancel::new(), Duration::from_millis(50)), Err(InstallStop::Failed(m)) if m.contains("timed out"))
    );
    assert!(
        matches!(run(Command::new("sh").args(["-c", "exec yes"]), &InstallCancel::new(), Duration::from_secs(2)), Err(InstallStop::Failed(m)) if m.contains("too much output"))
    );
    let cancel = InstallCancel::new();
    let c2 = cancel.clone();
    let worker = std::thread::spawn(move || {
        run(
            Command::new("sh").args(["-c", "exec sleep 60"]),
            &c2,
            Duration::from_secs(2),
        )
    });
    std::thread::sleep(Duration::from_millis(50));
    cancel.cancel();
    assert!(matches!(
        worker.join().expect("ok"),
        Err(InstallStop::Cancelled)
    ));
}

fn busy_exit_script(dir: &std::path::Path, exit: u8) -> (std::path::PathBuf, std::fs::File) {
    let path = dir.join(format!("exit-{exit}"));
    let writer = write_busy_exec(&path, &format!("#!/bin/sh\nexit {exit}\n"));
    (path, writer)
}

#[test]
fn spawning_waits_out_a_briefly_busy_executable() {
    let dir = tempfile::tempdir().expect("ok");
    let (script, writer) = busy_exit_script(dir.path(), 3);
    let release = release_after(writer, Duration::from_millis(80));
    let output = output(&mut Command::new(&script)).expect("the executable stops being busy");
    assert_eq!(output.status.code(), Some(3));
    release.join().expect("ok");

    let (script, writer) = busy_exit_script(dir.path(), 0);
    let release = release_after(writer, Duration::from_millis(80));
    let output = run(
        &mut Command::new(&script),
        &InstallCancel::new(),
        Duration::from_secs(2),
    )
    .expect("the executable stops being busy");
    assert!(output.status.success());
    release.join().expect("ok");
}

#[test]
fn spawning_gives_up_on_a_busy_executable_and_other_errors() {
    let dir = tempfile::tempdir().expect("ok");
    let (script, _writer) = busy_exit_script(dir.path(), 0);

    let error = spawn_when_not_busy(&mut Command::new(&script), Duration::ZERO, || {
        unreachable!("a zero retry budget does not retry")
    })
    .expect_err("still busy with zero budget");
    assert_eq!(error.kind(), io::ErrorKind::ExecutableFileBusy);

    let started = Instant::now();
    let mut checks = 0;
    let error = spawn_when_not_busy(
        &mut Command::new(&script),
        Duration::from_millis(80),
        || {
            checks += 1;
            true
        },
    )
    .expect_err("still busy at the deadline");
    let elapsed = started.elapsed();
    assert_eq!(error.kind(), io::ErrorKind::ExecutableFileBusy);
    assert!(checks >= 2, "expected multiple retries, got {checks}");
    assert!(
        elapsed >= Duration::from_millis(80) && elapsed < Duration::from_secs(1),
        "expected deadline near 80ms, got {elapsed:?}"
    );

    let mut retries = 0;
    let error = spawn_when_not_busy(&mut Command::new(&script), Duration::from_secs(60), || {
        retries += 1;
        false
    })
    .expect_err("stopped before the deadline");
    assert_eq!(
        (error.kind(), retries),
        (io::ErrorKind::ExecutableFileBusy, 1)
    );

    let missing = dir.path().join("missing");
    let error = spawn_when_not_busy(&mut Command::new(&missing), Duration::from_secs(60), || {
        unreachable!("only a busy executable is retried")
    })
    .expect_err("missing");
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(matches!(
        run(
            &mut Command::new(&missing),
            &InstallCancel::new(),
            Duration::from_secs(2)
        ),
        Err(InstallStop::Failed(_))
    ));

    let cancel = InstallCancel::new();
    let c2 = cancel.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        ready_tx.send(()).expect("ok");
        run(&mut Command::new(&script), &c2, Duration::from_secs(2))
    });
    ready_rx.recv().expect("ok");
    std::thread::sleep(Duration::from_millis(30));
    let cancelled_at = Instant::now();
    cancel.cancel();
    assert!(matches!(
        worker.join().expect("ok"),
        Err(InstallStop::Cancelled)
    ));
    assert!(
        cancelled_at.elapsed() < Duration::from_secs(1),
        "run must abort promptly when cancelled while busy"
    );
}
