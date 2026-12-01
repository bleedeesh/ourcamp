//! The log of a release build (ADR-0097): what the app says on stderr, in a file in its data
//! directory, each line with the time. A release build on Windows has no console, so without
//! this everything it says, a stream's reports among it, goes nowhere.
//!
//! `logs/ourcamp.log` is this run's, `logs/ourcamp.previous.log` the run before; a run writes
//! at most [`MAX_BYTES`]. Debug builds keep their console.

use std::io::{BufRead, Write};
use std::path::Path;

/// What one run may write: a stream's report is a line every ten seconds, so this is days of
/// streaming, and a loop gone wrong cannot fill the disk.
const MAX_BYTES: usize = 20 * 1024 * 1024;
const FILE: &str = "ourcamp.log";
const PREVIOUS: &str = "ourcamp.previous.log";

/// From now on stderr goes to the log in `dir`; in a debug build, nothing changes. A log that
/// cannot be made is no reason not to run.
pub fn start(dir: &Path) {
    if cfg!(debug_assertions) {
        return;
    }
    if let Err(e) = redirect(dir) {
        eprintln!("[ourcamp] log: {e}");
    }
}

#[cfg(windows)]
fn redirect(dir: &Path) -> std::io::Result<()> {
    use std::os::windows::io::IntoRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE};

    let logs = dir.join("logs");
    std::fs::create_dir_all(&logs)?;
    match std::fs::rename(logs.join(FILE), logs.join(PREVIOUS)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let file = std::fs::File::create(logs.join(FILE))?;
    let (reader, writer) = std::io::pipe()?;
    std::thread::Builder::new()
        .name("oc-log".into())
        .spawn(move || copy_lines(std::io::BufReader::new(reader), file, local_time))?;
    // The writing end stays open for the life of the process: it is stderr now. `eprintln!`
    // asks the system for stderr on every call, so it writes here from this line on.
    let handle = HANDLE(writer.into_raw_handle());
    // SAFETY: `handle` is a pipe's open writing end that is never closed.
    unsafe { SetStdHandle(STD_ERROR_HANDLE, handle) }.map_err(std::io::Error::other)?;
    eprintln!(
        "[ourcamp] OurCamp {}, {}",
        env!("CARGO_PKG_VERSION"),
        local_date()
    );
    Ok(())
}

#[cfg(not(windows))]
fn redirect(_dir: &Path) -> std::io::Result<()> {
    // Other systems come with M6 step 6; there the app is started from a terminal for now.
    Ok(())
}

/// Copies lines from `from` to `to` with the time in front, until `from` ends or the log is
/// full. A line that is not UTF-8 is written as near as it can be.
fn copy_lines(mut from: impl BufRead, mut to: impl Write, now: impl Fn() -> String) {
    let mut written = 0;
    let mut line = Vec::new();
    loop {
        line.clear();
        match from.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if written >= MAX_BYTES {
            // Read on all the same: a full pipe would stop whoever writes to stderr.
            continue;
        }
        let text = String::from_utf8_lossy(&line);
        let text = format!("{} {}\n", now(), text.trim_end_matches(['\r', '\n']));
        written += text.len();
        let mut wrote = to.write_all(text.as_bytes());
        if written >= MAX_BYTES {
            wrote = wrote.and_then(|()| to.write_all(b"[ourcamp] the log is full for this run\n"));
        }
        if wrote.and_then(|()| to.flush()).is_err() {
            // The disk is gone or full: keep the pipe moving, write nothing.
            written = MAX_BYTES;
        }
    }
}

#[cfg(windows)]
fn local_time() -> String {
    // SAFETY: no arguments; it only reads the clock.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

#[cfg(windows)]
fn local_date() -> String {
    // SAFETY: as above.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copied(input: &[u8]) -> String {
        let mut out = Vec::new();
        copy_lines(input, &mut out, || "12:00:00.000".to_owned());
        String::from_utf8(out).unwrap()
    }

    /// The real thing: stderr goes to the file, the last run's file is kept. Takes the
    /// test process's stderr for good, so only on its own and with `--nocapture`: the test
    /// harness keeps `eprintln!` from reaching stderr. Not in CI.
    #[cfg(windows)]
    #[test]
    #[ignore = "takes over the process's stderr; run alone with --nocapture"]
    fn stderr_goes_to_the_file() {
        let dir = std::env::temp_dir().join(format!("oc-log-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::write(dir.join("logs").join(FILE), "the run before\n").unwrap();
        redirect(&dir).unwrap();
        eprintln!("[oc-stream] a line");
        let file = dir.join("logs").join(FILE);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let text = loop {
            let text = std::fs::read_to_string(&file).unwrap();
            if text.contains("a line") || std::time::Instant::now() > deadline {
                break text;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let previous = std::fs::read_to_string(dir.join("logs").join(PREVIOUS)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(previous, "the run before\n");
        assert!(text.contains("[ourcamp] OurCamp "), "{text}");
        let line = text.lines().find(|l| l.contains("a line")).unwrap();
        // "HH:MM:SS.mmm [oc-stream] a line"
        assert_eq!(
            line.len(),
            "12:00:00.000 [oc-stream] a line".len(),
            "{line}"
        );
    }

    #[test]
    fn each_line_gets_the_time() {
        assert_eq!(
            copied(b"[oc-stream] one\r\n[oc-stream] two\nlast without an end"),
            "12:00:00.000 [oc-stream] one\n12:00:00.000 [oc-stream] two\n12:00:00.000 last without an end\n"
        );
    }

    #[test]
    fn a_line_that_is_not_utf8_is_still_written() {
        assert_eq!(copied(b"a \xff b\n"), "12:00:00.000 a \u{fffd} b\n");
    }

    #[test]
    fn a_full_log_says_so_once_and_takes_no_more() {
        let line = vec![b'x'; 1024 * 1024];
        let mut input = Vec::new();
        for _ in 0..25 {
            input.extend_from_slice(&line);
            input.push(b'\n');
        }
        let out = copied(&input);
        assert!(out.len() < MAX_BYTES + 2 * line.len(), "{}", out.len());
        assert_eq!(out.matches("the log is full").count(), 1);
    }
}
