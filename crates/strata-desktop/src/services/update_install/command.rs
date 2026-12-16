// SPDX-License-Identifier: MIT

use std::{
    io::{self, Read},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

use super::{InstallCancel, InstallStop};

const MAX_OUTPUT: usize = 64 * 1024;
const BUSY_RETRY: Duration = Duration::from_secs(2);

/// Spawns `command`, retrying for up to `retry_for` while Linux reports it busy (ETXTBSY).
///
/// A thread that forks while another holds a freshly written executable open for writing passes
/// that descriptor to the child until it execs, and Linux refuses to run the file until then.
/// `keep_trying` is checked before and after each retry sleep; returning false gives up with the
/// busy error.
fn spawn_when_not_busy(
    command: &mut Command,
    retry_for: Duration,
    mut keep_trying: impl FnMut() -> bool,
) -> io::Result<Child> {
    let deadline = Instant::now() + retry_for;
    loop {
        match command.spawn() {
            Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy => {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    return Err(error);
                };
                if remaining.is_zero() || !keep_trying() {
                    return Err(error);
                }
                std::thread::sleep(remaining.min(Duration::from_millis(10)));
                if !keep_trying() {
                    return Err(error);
                }
            }
            result => return result,
        }
    }
}

/// [`Command::output`] that waits out a briefly busy executable, like [`spawn_when_not_busy`].
pub(super) fn output(command: &mut Command) -> io::Result<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn_when_not_busy(command, BUSY_RETRY, || true)?.wait_with_output()
}

pub(super) fn run(
    command: &mut Command,
    cancel: &InstallCancel,
    timeout: Duration,
) -> Result<Output, InstallStop> {
    cancel.check()?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match spawn_when_not_busy(command, BUSY_RETRY, || !cancel.is_cancelled()) {
        Ok(child) => child,
        Err(error)
            if error.kind() == io::ErrorKind::ExecutableFileBusy && cancel.is_cancelled() =>
        {
            return Err(InstallStop::Cancelled);
        }
        Err(error) => {
            return Err(InstallStop::Failed(
                rust_i18n::t!(
                    "Could not run “%{program}”: %{error}",
                    program = command.get_program().to_string_lossy(),
                    error = crate::services::io_error_detail(&error)
                )
                .into_owned(),
            ));
        }
    };
    let result = (|| {
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| crate::i18n::tr("Missing verification stdout"))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| crate::i18n::tr("Missing verification stderr"))?;
        rustix::fs::fcntl_setfl(&stdout, rustix::fs::OFlags::NONBLOCK)
            .map_err(|error| crate::services::io_error_message(&error.into()))?;
        rustix::fs::fcntl_setfl(&stderr, rustix::fs::OFlags::NONBLOCK)
            .map_err(|error| crate::services::io_error_message(&error.into()))?;
        let mut out = Vec::new();
        let mut err = Vec::new();
        let deadline = Instant::now() + timeout;
        loop {
            cancel.check()?;
            if Instant::now() >= deadline {
                return Err(InstallStop::Failed(crate::i18n::tr(
                    "Update verification timed out",
                )));
            }
            drain(&mut stdout, &mut out)?;
            drain(&mut stderr, &mut err)?;
            if let Some(status) = child
                .try_wait()
                .map_err(|error| crate::services::io_error_message(&error))?
            {
                drain(&mut stdout, &mut out)?;
                drain(&mut stderr, &mut err)?;
                return Ok(Output {
                    status,
                    stdout: out,
                    stderr: err,
                });
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if result.is_err() {
        let _killed = child.kill();
        let _waited = child.wait();
    }
    result
}

fn drain(reader: &mut impl Read, output: &mut Vec<u8>) -> Result<(), InstallStop> {
    let mut buffer = [0_u8; 4096];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(count) => {
                if output.len() + count > MAX_OUTPUT {
                    return Err(InstallStop::Failed(crate::i18n::tr(
                        "Update verification produced too much output",
                    )));
                }
                output.extend_from_slice(&buffer[..count]);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => {
                return Err(InstallStop::Failed(crate::services::io_error_message(
                    &error,
                )));
            }
        }
    }
}

#[cfg(test)]
mod tests;
