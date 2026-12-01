//! Runs a local command with a deadline, so a stuck CLI cannot hang the app.

use std::ffi::OsStr;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Exit code (`None` when killed by a signal), stdout and stderr.
pub type Captured = (Option<i32>, Vec<u8>, Vec<u8>);

#[derive(Debug)]
pub enum RunError {
    /// The command could not start (not found, not executable).
    Spawn(std::io::Error),
    /// The command ran past the deadline and was killed.
    TimedOut,
}

/// A command for `program` that opens no console window on Windows.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Reads a pipe on a thread into a shared buffer; the flag flips at EOF.
fn spawn_reader<R: std::io::Read + Send + 'static>(
    pipe: Option<R>,
) -> (Arc<Mutex<Vec<u8>>>, Arc<AtomicBool>) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let done = Arc::new(AtomicBool::new(false));
    let (b, d) = (buf.clone(), done.clone());
    std::thread::spawn(move || {
        if let Some(mut p) = pipe {
            let mut chunk = [0u8; 4096];
            while let Ok(n) = p.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                b.lock().unwrap().extend_from_slice(&chunk[..n]);
            }
        }
        d.store(true, Ordering::SeqCst);
    });
    (buf, done)
}

/// Spawns `cmd` and collects stdout and stderr, bounded by `timeout` for the whole
/// operation. Readers run on threads, so a background process that inherits a pipe
/// cannot block us: on timeout the child is killed. After exit we wait at most one
/// second for the pipes to close, then keep what arrived.
pub fn run_bounded(cmd: Command, timeout: Duration) -> Result<Captured, RunError> {
    // Only a stop flag ends a run without its output.
    run(cmd, None, timeout, None).map(Option::unwrap_or_default)
}

/// `run_bounded` with `input` on the command's stdin.
pub fn run_with_input(cmd: Command, input: &[u8], timeout: Duration) -> Result<Captured, RunError> {
    run(cmd, Some(input), timeout, None).map(Option::unwrap_or_default)
}

/// `run_bounded` that also kills the command once `stop` is set, such as when the user clicks
/// Cancel. None: it was stopped.
pub fn run_stoppable(
    cmd: Command,
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<Option<Captured>, RunError> {
    run(cmd, None, timeout, Some(stop))
}

fn run(
    mut cmd: Command,
    input: Option<&[u8]>,
    timeout: Duration,
    stop: Option<&AtomicBool>,
) -> Result<Option<Captured>, RunError> {
    let mut child = cmd
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(RunError::Spawn)?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        // On a thread, so a command that never reads cannot block us; the deadline below
        // still holds. Dropping stdin closes it, which ends the input.
        let input = input.to_vec();
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = stdin.write_all(&input);
        });
    }
    let (out, out_done) = spawn_reader(child.stdout.take());
    let (err, err_done) = spawn_reader(child.stderr.take());
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if stop.is_some_and(|s| s.load(Ordering::SeqCst)) => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(None);
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RunError::TimedOut);
            }
        }
    };
    let grace = Instant::now()
        + Duration::from_secs(1).min(deadline.saturating_duration_since(Instant::now()));
    while Instant::now() < grace
        && !(out_done.load(Ordering::SeqCst) && err_done.load(Ordering::SeqCst))
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    let o = out.lock().unwrap().clone();
    let e = err.lock().unwrap().clone();
    Ok(Some((status.code(), o, e)))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_stuck_command_is_killed_at_the_deadline() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "exec sleep 10"]);
        let start = Instant::now();
        assert!(matches!(
            run_bounded(cmd, Duration::from_millis(200)),
            Err(RunError::TimedOut)
        ));
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn a_stop_kills_the_command_at_once() {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            flag.store(true, Ordering::SeqCst);
        });
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "exec sleep 10"]);
        let start = Instant::now();
        assert!(matches!(
            run_stoppable(cmd, Duration::from_secs(30), &stop),
            Ok(None)
        ));
        assert!(start.elapsed() < Duration::from_secs(3));
        // Without a stop, it runs as `run_bounded` does.
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo done"]);
        let (code, out, _) = run_stoppable(cmd, Duration::from_secs(5), &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        assert_eq!((code, out), (Some(0), b"done\n".to_vec()));
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "exec sleep 10"]);
        assert!(matches!(
            run_stoppable(cmd, Duration::from_millis(200), &AtomicBool::new(false)),
            Err(RunError::TimedOut)
        ));
    }

    #[test]
    fn output_and_code_come_back() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo out; echo err >&2; exit 3"]);
        let (code, out, err) = run_bounded(cmd, Duration::from_secs(5)).unwrap();
        assert_eq!(code, Some(3));
        assert_eq!(out, b"out\n");
        assert_eq!(err, b"err\n");
        assert!(matches!(
            run_bounded(Command::new("/nonexistent/x"), Duration::from_secs(1)),
            Err(RunError::Spawn(_))
        ));
    }

    #[test]
    fn the_input_reaches_stdin_and_ends() {
        // cat exits only once its stdin closes.
        let (code, out, _) = run_with_input(
            Command::new("/bin/cat"),
            b"ssh://ibssh_x@h:2222",
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(code, Some(0));
        assert_eq!(out, b"ssh://ibssh_x@h:2222");
        // A command that never reads its input still ends at the deadline.
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "exec sleep 10"]);
        assert!(matches!(
            run_with_input(cmd, &[b'x'; 1 << 20], Duration::from_millis(200)),
            Err(RunError::TimedOut)
        ));
    }
}
