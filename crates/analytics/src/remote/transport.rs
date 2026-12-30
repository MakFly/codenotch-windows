//! How the remote script is run: a [`Transport`] (the real one is [`SshTransport`]; tests use
//! a local python or canned answers) and the process runner shared by both.
//!
//! The runner never deadlocks on full pipes: stdin is written, and stdout and stderr are
//! drained, each on its own thread. stdout is handed over line by line (bounded line length
//! and total size); a trailing line without a newline is dropped (truncated answer). A hard
//! deadline, a cancel flag (app shutdown) or a refused line kills the child, which is always
//! reaped.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use codenotch_core::Env;

/// `CREATE_NO_WINDOW`: the child gets no console window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Environment variable that disables every child process when set to `1`.
pub const NO_SPAWN_ENV: &str = "CODENOTCH_NO_SPAWN";
/// stderr kept for classification (the rest is drained and dropped).
const STDERR_KEEP: usize = 8 * 1024;
/// How often the runner checks the deadline and the cancel flag.
const POLL: Duration = Duration::from_millis(50);

/// May CodeNotch start child processes? (`CODENOTCH_NO_SPAWN=1` disables it.)
pub fn spawn_allowed(env: &Env) -> bool {
    env.var(NO_SPAWN_ENV).as_deref().map(str::trim) != Some("1")
}

/// Bounds of one run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Hard deadline for the whole run (connection included); the child is killed after it.
    pub timeout: Duration,
    /// Longest stdout line accepted; a longer one stops the run (`overflow`).
    pub max_line: usize,
    /// Most stdout bytes accepted; more stops the run (`overflow`).
    pub max_output: u64,
}

/// How a run ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunOutcome {
    /// Exit code (`None` when killed or unknown).
    pub exit_code: Option<i32>,
    /// The first bytes of stderr (lossy UTF-8). For classification only: never shown, never
    /// logged beyond a bounded debug line.
    pub stderr: String,
    pub timed_out: bool,
    pub cancelled: bool,
    /// A line or the whole output went over [`Limits`].
    pub overflow: bool,
    /// The line callback asked to stop.
    pub stopped: bool,
    /// stdout bytes handed over.
    pub bytes: u64,
}

/// The run could not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportError {
    /// No OpenSSH client found.
    SshMissing,
    /// `CODENOTCH_NO_SPAWN=1`.
    SpawnDisabled,
    /// The host failed [`codenotch_core::validate_ssh_host`].
    InvalidHost,
    /// The process could not be started.
    Spawn(std::io::ErrorKind),
}

/// Runs the remote program on `host`, writing `input` to its stdin and handing each stdout
/// line (without the newline) to `on_line`, which returns `false` to stop.
pub trait Transport: Send + Sync {
    fn run(
        &self,
        host: &str,
        input: &[u8],
        limits: &Limits,
        cancel: &AtomicBool,
        on_line: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<RunOutcome, TransportError>;
}

/// Set Windows creation flags (no-op elsewhere).
fn set_flags(cmd: &mut Command, flags: u32) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(flags);
    }
    #[cfg(not(windows))]
    let _ = (cmd, flags);
}

enum Out {
    Line(Vec<u8>),
    TooLong,
}

/// Read one `\n`-terminated line into `buf` (newline dropped), never holding more than `max`
/// bytes. `Ok(None)` at end of input (a trailing partial line is dropped), `Err(())` when the
/// line is longer than `max`.
fn bounded_line(
    reader: &mut impl BufRead,
    buf: &mut Vec<u8>,
    max: usize,
) -> std::io::Result<Option<Result<(), ()>>> {
    buf.clear();
    loop {
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            return Ok(None);
        }
        match avail.iter().position(|b| *b == b'\n') {
            Some(i) => {
                let fits = buf.len() + i <= max;
                if fits {
                    buf.extend_from_slice(&avail[..i]);
                }
                reader.consume(i + 1);
                return Ok(Some(if fits { Ok(()) } else { Err(()) }));
            }
            None => {
                let n = avail.len();
                if buf.len() + n > max {
                    return Ok(Some(Err(())));
                }
                buf.extend_from_slice(avail);
                reader.consume(n);
            }
        }
    }
}

/// Run `cmd` under `limits` (see the module docs).
pub fn run_command(
    mut cmd: Command,
    input: &[u8],
    limits: &Limits,
    cancel: &AtomicBool,
    on_line: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<RunOutcome, TransportError> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    set_flags(&mut cmd, CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => TransportError::SshMissing,
        k => TransportError::Spawn(k),
    })?;
    let started = Instant::now();
    let deadline = started + limits.timeout;

    if let Some(mut stdin) = child.stdin.take() {
        let data = input.to_vec();
        let _ = std::thread::Builder::new()
            .name("codenotch-remote-stdin".into())
            .spawn(move || {
                let _ = stdin.write_all(&data);
                // Dropping stdin closes it: the remote side sees the end of the request.
            });
    }
    let (err_tx, err_rx) = mpsc::channel::<String>();
    if let Some(stderr) = child.stderr.take() {
        let _ = std::thread::Builder::new()
            .name("codenotch-remote-stderr".into())
            .spawn(move || {
                let mut kept = Vec::new();
                let mut reader = BufReader::new(stderr);
                let mut chunk = [0u8; 4096];
                while let Ok(n) = reader.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    let room = STDERR_KEEP.saturating_sub(kept.len());
                    kept.extend_from_slice(&chunk[..n.min(room)]);
                }
                let _ = err_tx.send(String::from_utf8_lossy(&kept).into_owned());
            });
    }
    let (out_tx, out_rx) = mpsc::sync_channel::<Out>(256);
    if let Some(stdout) = child.stdout.take() {
        let max = limits.max_line;
        let _ = std::thread::Builder::new()
            .name("codenotch-remote-stdout".into())
            .spawn(move || {
                let mut reader = BufReader::with_capacity(64 * 1024, stdout);
                let mut buf = Vec::new();
                loop {
                    match bounded_line(&mut reader, &mut buf, max) {
                        Ok(Some(Ok(()))) => {
                            if out_tx.send(Out::Line(std::mem::take(&mut buf))).is_err() {
                                return;
                            }
                        }
                        Ok(Some(Err(()))) => {
                            let _ = out_tx.send(Out::TooLong);
                            return;
                        }
                        Ok(None) | Err(_) => return,
                    }
                }
            });
    }

    let mut outcome = RunOutcome::default();
    let mut kill = false;
    loop {
        if cancel.load(Ordering::SeqCst) {
            outcome.cancelled = true;
            kill = true;
            break;
        }
        if Instant::now() >= deadline {
            outcome.timed_out = true;
            kill = true;
            break;
        }
        match out_rx.recv_timeout(POLL) {
            Ok(Out::Line(line)) => {
                outcome.bytes += line.len() as u64 + 1;
                if outcome.bytes > limits.max_output {
                    outcome.overflow = true;
                    kill = true;
                    break;
                }
                if !on_line(&line) {
                    outcome.stopped = true;
                    kill = true;
                    break;
                }
            }
            Ok(Out::TooLong) => {
                outcome.overflow = true;
                kill = true;
                break;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // Stop reading: a reader blocked on a full channel ends.
    drop(out_rx);
    if !kill {
        // stdout closed: wait for the exit within what is left of the deadline.
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    outcome.exit_code = status.code();
                    break;
                }
                Ok(None) if cancel.load(Ordering::SeqCst) => {
                    outcome.cancelled = true;
                    kill = true;
                    break;
                }
                Ok(None) if Instant::now() >= deadline => {
                    outcome.timed_out = true;
                    kill = true;
                    break;
                }
                Ok(None) => std::thread::sleep(POLL),
                Err(_) => {
                    kill = true;
                    break;
                }
            }
        }
    }
    if kill {
        let _ = child.kill();
        let _ = child.wait();
    }
    // A grandchild holding the pipe could keep stderr open: wait a little, never forever.
    outcome.stderr = err_rx
        .recv_timeout(Duration::from_millis(if kill { 300 } else { 2000 }))
        .unwrap_or_default();
    Ok(outcome)
}

/// The command run on the server: the shell-neutral bootstrap at the lowest CPU priority.
/// Only plain words and one single-quoted argument without backslash, single quote, `$` or
/// `!`: the same in sh, bash, zsh, fish and csh.
pub fn remote_command() -> String {
    format!("nice -n 19 python3 -I -c '{}'", super::BOOTSTRAP)
}

/// ssh arguments for `host` (validated by the caller). Never touches host key checking: an
/// unknown or changed host key fails.
pub fn ssh_args(host: &str) -> Vec<String> {
    let mut args: Vec<String> = vec!["-T".into()];
    for opt in [
        "BatchMode=yes",
        "ConnectTimeout=10",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=3",
        "ClearAllForwardings=yes",
        "ForwardAgent=no",
        "ForwardX11=no",
        "PermitLocalCommand=no",
        "Compression=yes",
    ] {
        args.push("-o".into());
        args.push(opt.into());
    }
    args.push("--".into());
    args.push(host.into());
    args.push(remote_command());
    args
}

/// The OpenSSH client: `%SystemRoot%\System32\OpenSSH\ssh.exe`, else `ssh(.exe)` in an
/// absolute `PATH` folder (never the current directory).
pub fn find_ssh(env: &Env) -> Option<PathBuf> {
    let exe = if cfg!(windows) { "ssh.exe" } else { "ssh" };
    if let Some(root) = env.var("SystemRoot").filter(|r| !r.trim().is_empty()) {
        let p = Path::new(root.trim())
            .join("System32")
            .join("OpenSSH")
            .join(exe);
        if p.is_file() {
            return Some(p);
        }
    }
    let path = env.var("PATH")?;
    std::env::split_paths(&path)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(exe))
        .find(|p| p.is_file())
}

/// The real transport: the system OpenSSH client.
#[derive(Debug, Clone)]
pub struct SshTransport {
    exe: Option<PathBuf>,
    spawn_allowed: bool,
}

impl SshTransport {
    /// Look up `ssh` once; honour `CODENOTCH_NO_SPAWN`.
    pub fn new(env: &Env) -> Self {
        Self {
            exe: find_ssh(env),
            spawn_allowed: spawn_allowed(env),
        }
    }
}

impl Transport for SshTransport {
    fn run(
        &self,
        host: &str,
        input: &[u8],
        limits: &Limits,
        cancel: &AtomicBool,
        on_line: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<RunOutcome, TransportError> {
        if !self.spawn_allowed {
            return Err(TransportError::SpawnDisabled);
        }
        // Checked again right before ssh starts, whatever the caller did.
        if codenotch_core::validate_ssh_host(host).is_err() {
            return Err(TransportError::InvalidHost);
        }
        let exe = self.exe.as_ref().ok_or(TransportError::SshMissing)?;
        let mut cmd = Command::new(exe);
        cmd.args(ssh_args(host));
        run_command(cmd, input, limits, cancel, on_line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_command_line_is_fixed_and_shell_neutral() {
        let args = ssh_args("dev@box.lan");
        let host_at = args.iter().position(|a| a == "dev@box.lan").unwrap();
        assert_eq!(args[host_at - 1], "--", "the host follows --");
        assert_eq!(host_at, args.len() - 2);
        for opt in [
            "BatchMode=yes",
            "ConnectTimeout=10",
            "ClearAllForwardings=yes",
            "ForwardAgent=no",
            "PermitLocalCommand=no",
            "Compression=yes",
        ] {
            assert!(args.iter().any(|a| a == opt), "{opt}");
        }
        assert!(args[0] == "-T");
        assert!(!args.iter().any(|a| a.contains("StrictHostKeyChecking")));
        let cmd = remote_command();
        assert!(cmd.starts_with("nice -n 19 python3 -I -c '"));
        let quoted = &cmd["nice -n 19 python3 -I -c '".len()..cmd.len() - 1];
        for c in ['\'', '\\', '$', '!', '\n', '`'] {
            assert!(!quoted.contains(c), "{c:?} in the bootstrap");
        }
        assert!(cmd.ends_with('\''));
    }

    #[test]
    fn invalid_host_or_no_spawn_never_starts_ssh() {
        let t = SshTransport {
            exe: Some(PathBuf::from("Z:\\nowhere\\ssh.exe")),
            spawn_allowed: true,
        };
        let cancel = AtomicBool::new(false);
        let limits = Limits {
            timeout: Duration::from_secs(1),
            max_line: 1024,
            max_output: 1024,
        };
        for bad in ["-oProxyCommand=calc", "a b", "host;rm", "", "[::1]", "u@-x"] {
            assert_eq!(
                t.run(bad, b"", &limits, &cancel, &mut |_| true),
                Err(TransportError::InvalidHost),
                "{bad}"
            );
        }
        let off = SshTransport {
            spawn_allowed: false,
            ..t.clone()
        };
        assert_eq!(
            off.run("box", b"", &limits, &cancel, &mut |_| true),
            Err(TransportError::SpawnDisabled)
        );
        let missing = SshTransport { exe: None, ..t };
        assert_eq!(
            missing.run("box", b"", &limits, &cancel, &mut |_| true),
            Err(TransportError::SshMissing)
        );
        let env = Env::for_test(Path::new("Z:\\none")).with_var(NO_SPAWN_ENV, "1");
        assert!(!SshTransport::new(&env).spawn_allowed);
        assert_eq!(SshTransport::new(&env).exe, None, "no PATH, no SystemRoot");
    }

    #[test]
    fn find_ssh_ignores_relative_path_entries() {
        let dir = tempfile::tempdir().unwrap();
        let exe = if cfg!(windows) { "ssh.exe" } else { "ssh" };
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(exe), b"").unwrap();
        let path = std::env::join_paths([PathBuf::from("."), PathBuf::from("rel"), bin.clone()])
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let env = Env::for_test(dir.path()).with_var("PATH", &path);
        assert_eq!(find_ssh(&env), Some(bin.join(exe)));
    }

    #[test]
    fn bounded_lines_drop_partial_tails_and_refuse_long_lines() {
        let mut r = std::io::Cursor::new(b"ab\ncd\npartial".to_vec());
        let mut buf = Vec::new();
        assert_eq!(bounded_line(&mut r, &mut buf, 10).unwrap(), Some(Ok(())));
        assert_eq!(buf, b"ab");
        assert_eq!(bounded_line(&mut r, &mut buf, 10).unwrap(), Some(Ok(())));
        assert_eq!(bounded_line(&mut r, &mut buf, 10).unwrap(), None);
        let mut r = std::io::Cursor::new(b"0123456789abc\n".to_vec());
        assert_eq!(bounded_line(&mut r, &mut buf, 10).unwrap(), Some(Err(())));
    }
}
