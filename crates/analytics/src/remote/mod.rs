//! Claude Code and Codex usage of other machines, read over SSH (`settings.remoteMachines`).
//!
//! ## How
//! [`read_round`] runs `ssh … -- <host> "nice -n 19 python3 -I -c '<bootstrap>'"` through a
//! [`Transport`] ([`SshTransport`] in the app) and sends on stdin `"<len>\n"`, the script
//! [`SCRIPT`] (`codenotch_remote.py`, stdlib only, Python 3.8+) and one JSON request line:
//!
//! ```json
//! {"v":1,"since":<unix secs>,"budget":45,"maxLine":33554432,
//!  "files":{"<key>":{"o":<offset>,"s":<size>,"m":<mtime>,"h":"<len>:<fnv64>"}}}
//! ```
//!
//! The script lists the transcripts modified since `since` (`$CLAUDE_CONFIG_DIR` or
//! `~/.claude` and every `~/.claude-*` profile's `projects`; `$CODEX_HOME` or `~/.codex`
//! `sessions` and `archived_sessions`, plain and `.jsonl.zst`), newest first, with the same
//! rules as the local index (depth 8, no symlinks, complete lines only, resume at the offset,
//! restart when a file shrank or its first bytes changed, over-long lines skipped unbuffered),
//! and answers one record per line (see the script's header). For a usage line it prints a new
//! object built from a whitelist only (type, timestamp, ids, model, working directory, token
//! counts) which the local parsers ([`crate::parse::claude_line`] / `codex_line`) count, so no
//! counting rule exists twice. A Codex rollout is keyed by its file stem whatever its folder or
//! compression (`codex:<stem>`), so an archived or compressed session is never counted twice;
//! a Claude transcript by its profile label and relative path (`claude:<label>/<path>`).
//!
//! A round stops at its time budget (`more: true`: ask again). Files are committed to the
//! [`RemoteCache`] one by one, on their end record, so an interrupted round keeps every file it
//! completed. Nothing is installed on or written to the server; no port is opened.
//!
//! ## Storage
//! One `analytics-remote-<id>.json` per machine ([`codenotch_core::Paths::remote_cache`],
//! [`RemoteCache`]). Unlike the local cache, a file that vanished from the server keeps its
//! buckets until they leave the horizon ([`RemoteCache::prune`]): the server deletes old
//! sessions, the PC keeps the history. An unreadable cache file is moved aside, never silently
//! overwritten ([`RemoteCache::load_for_update`]).

pub mod transport;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use codenotch_core::{RemoteErrorKind, RemoteTestReport};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cache::FileEntry;
use crate::parse::{claude_line, codex_line, Outcome};

pub use transport::{
    find_ssh, remote_command, run_command, spawn_allowed, ssh_args, Limits, RunOutcome,
    SshTransport, Transport, TransportError, NO_SPAWN_ENV,
};

/// Version of the request / answer protocol (the script's `PROTOCOL`).
pub const PROTOCOL: u64 = 1;
/// The remote reader, sent on every run (never installed).
pub const SCRIPT: &str = include_str!("codenotch_remote.py");
/// Reads `"<len>\n<script>"` from stdin and runs the script. One line, no backslash, no single
/// quote (see [`remote_command`]).
pub const BOOTSTRAP: &str = "import sys;r=sys.stdin.buffer;n=int(r.readline());exec(compile(r.read(n),\"codenotch_remote\",\"exec\"))";
/// Time budget of one round on the server.
pub const BUDGET_SECS: u32 = 45;
/// Hard deadline of one round (connection, budget, transfer).
pub const ROUND_TIMEOUT: Duration = Duration::from_secs(120);
/// Hard deadline of a connection test.
pub const TEST_TIMEOUT: Duration = Duration::from_secs(45);
/// Longest answer line accepted (whitelisted records are small).
pub const MAX_RECORD: usize = 1024 * 1024;
/// Most answer bytes accepted per round (the script stops itself at 64 MiB).
pub const MAX_ANSWER: u64 = 256 * 1024 * 1024;
/// Remote cache format version.
pub const CACHE_VERSION: u32 = 1;

/// Options of one round (tests shorten them).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundOptions {
    pub budget_secs: u32,
    pub limits: Limits,
}

impl Default for RoundOptions {
    fn default() -> Self {
        Self {
            budget_secs: BUDGET_SECS,
            limits: Limits {
                timeout: ROUND_TIMEOUT,
                max_line: MAX_RECORD,
                max_output: MAX_ANSWER,
            },
        }
    }
}

/// A failed round or test: the kind (shown, see [`RemoteErrorKind::message`]) and a bounded
/// technical detail for the debug log (no path; may hold a few words of ssh's stderr).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteError {
    pub kind: RemoteErrorKind,
    pub detail: String,
}

impl RemoteError {
    fn new(kind: RemoteErrorKind, detail: impl Into<String>) -> Self {
        let mut detail: String = detail.into();
        if detail.len() > 200 {
            let mut cut = 200;
            while !detail.is_char_boundary(cut) {
                cut -= 1;
            }
            detail.truncate(cut);
        }
        Self { kind, detail }
    }
}

// ---------------------------------------------------------------------------------------------
// Cache
// ---------------------------------------------------------------------------------------------

/// `analytics-remote-<id>.json`: per remote file, the same [`FileEntry`] as the local cache
/// (offset, size, mtime, head signature, de-duplication state, hourly buckets).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCache {
    pub version: u32,
    /// Machine id (informational).
    #[serde(default)]
    pub machine: String,
    /// Last successful round (unix secs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ok_at: Option<i64>,
    /// Compressed rollouts the server could not read in the last round.
    #[serde(default)]
    pub skipped_zst: u32,
    /// Remote file key (`claude:<label>/<path>`, `codex:<stem>`) → index state.
    #[serde(default)]
    pub files: BTreeMap<String, FileEntry>,
}

impl RemoteCache {
    pub fn new(machine: &str) -> Self {
        Self {
            version: CACHE_VERSION,
            machine: machine.to_string(),
            ..Default::default()
        }
    }

    /// Parse; `None` when the bytes are not a cache of this version. A malformed file entry is
    /// dropped (that file is simply read again).
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let root: Value = serde_json::from_slice(bytes).ok()?;
        if root.get("version").and_then(Value::as_u64) != Some(u64::from(CACHE_VERSION)) {
            return None;
        }
        let mut cache = RemoteCache::new(root.get("machine").and_then(Value::as_str).unwrap_or(""));
        cache.last_ok_at = root.get("lastOkAt").and_then(Value::as_i64);
        cache.skipped_zst = root
            .get("skippedZst")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        if let Some(files) = root.get("files").and_then(Value::as_object) {
            for (key, entry) in files {
                if let Ok(e) = serde_json::from_value::<FileEntry>(entry.clone()) {
                    cache.files.insert(key.clone(), e);
                }
            }
        }
        Some(cache)
    }

    /// Read-only load (analytics runs): missing or unreadable = empty.
    pub fn load(path: &Path, machine: &str) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| Self::parse(&b))
            .unwrap_or_else(|| Self::new(machine))
    }

    /// Load before a round that will save: a missing file is empty; an unreadable one is moved
    /// aside (`<name>.unreadable-<now>.json`, its history is not destroyed) and replaced by an
    /// empty cache. Returns the cache and where an unreadable file went.
    pub fn load_for_update(path: &Path, machine: &str, now: i64) -> (Self, Option<PathBuf>) {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(_) => return (Self::new(machine), None),
        };
        if let Some(cache) = Self::parse(&bytes) {
            return (cache, None);
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "analytics-remote".into());
        let aside = path.with_file_name(format!("{stem}.unreadable-{now}.json"));
        match std::fs::rename(path, &aside) {
            Ok(()) => (Self::new(machine), Some(aside)),
            // Could not move it: keep it in place and do not overwrite it this time.
            Err(_) => (Self::new(machine), None),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        codenotch_core::paths::write_atomic(path, &bytes)
    }

    /// Forget what fell out of the horizon: buckets older than `horizon`, then files with no
    /// bucket left whose last change is older too. Files that vanished from the server are
    /// kept until then (the server prunes its old sessions, the PC keeps the history).
    pub fn prune(&mut self, horizon: i64) {
        for entry in self.files.values_mut() {
            entry.buckets.retain(|b| b.hour >= horizon);
        }
        self.files
            .retain(|_, e| !e.buckets.is_empty() || e.mtime.is_some_and(|m| m >= horizon));
    }

    /// Transcript files with usage.
    pub fn sessions(&self) -> u32 {
        self.files
            .values()
            .filter(|e| e.buckets.iter().any(|b| !b.tokens.is_empty()))
            .count() as u32
    }
}

// ---------------------------------------------------------------------------------------------
// Rounds
// ---------------------------------------------------------------------------------------------

/// Counters of one round (no paths, no names).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoundReport {
    /// Python version on the server.
    pub python: String,
    /// `"module"`, `"cmd"` or `"none"`: how the server reads `.jsonl.zst`.
    pub zstd: String,
    /// Candidate files on the server (modified since the horizon).
    pub files: u32,
    /// Files committed this round (read up to a complete line).
    pub committed: u32,
    /// Committed files that were read again from the start (shrunk or replaced).
    pub restarted: u32,
    /// Some committed file brought usage the cache did not have.
    pub new_data: bool,
    /// Answer bytes received.
    pub bytes: u64,
    /// Whitelisted lines received.
    pub lines: u64,
    pub counted: u64,
    pub duplicates: u64,
    /// Malformed lines (on the server: not JSON or wrong shape; here: no timestamp …).
    pub malformed: u64,
    /// Lines longer than the limit, skipped on the server.
    pub long_lines: u64,
    /// Files the server could not read this time.
    pub server_errors: u32,
    pub skipped_zst: u32,
    /// The round stopped at its budget: ask again.
    pub more: bool,
    pub elapsed_ms: u64,
}

/// A round's outcome. `error` set = it failed; files committed before the failure are in the
/// cache all the same (save it when `report.committed > 0`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Round {
    pub report: RoundReport,
    pub error: Option<RemoteError>,
}

#[derive(Deserialize)]
struct Hello {
    #[serde(default)]
    v: u64,
    #[serde(default)]
    py: String,
    #[serde(default)]
    zstd: String,
}

#[derive(Deserialize)]
struct Fatal {
    #[serde(default)]
    error: String,
}

#[derive(Deserialize)]
struct FileStart {
    k: String,
    cli: String,
    #[serde(default)]
    src: String,
    #[serde(default)]
    reset: bool,
    #[serde(default)]
    from: u64,
}

#[derive(Deserialize)]
struct FileEnd {
    k: String,
    o: u64,
    s: u64,
    m: i64,
    h: String,
    #[serde(default)]
    bad: u64,
    #[serde(default)]
    long: u64,
}

#[derive(Deserialize)]
struct Done {
    #[serde(default)]
    more: bool,
    #[serde(default)]
    files: u32,
    #[serde(default, rename = "skippedZst")]
    skipped_zst: u32,
    #[serde(default)]
    errors: u32,
}

#[derive(Deserialize)]
struct TestCounts {
    #[serde(default)]
    claude: u32,
    #[serde(default)]
    codex: u32,
    #[serde(default)]
    zst: u32,
}

/// A remote file key the script may send.
fn valid_key(k: &str) -> bool {
    k.len() <= 8192 && (k.starts_with("claude:") || k.starts_with("codex:"))
}

/// The stdin of a run: `"<len>\n" + script + request + "\n"`.
pub fn stdin_payload(request: &Value) -> Vec<u8> {
    let mut out = format!("{}\n", SCRIPT.len()).into_bytes();
    out.extend_from_slice(SCRIPT.as_bytes());
    out.extend_from_slice(request.to_string().as_bytes());
    out.push(b'\n');
    out
}

/// The request of a round: horizon, budget and the known state of every cached file that can
/// still change (modified since `since`).
pub fn round_request(cache: &RemoteCache, since: i64, budget_secs: u32) -> Value {
    let mut files = serde_json::Map::new();
    for (key, e) in &cache.files {
        if e.mtime.is_some_and(|m| m < since) {
            continue;
        }
        files.insert(
            key.clone(),
            serde_json::json!({"o": e.offset, "s": e.size, "m": e.mtime, "h": e.head}),
        );
    }
    serde_json::json!({
        "v": PROTOCOL,
        "since": since,
        "budget": budget_secs,
        "maxLine": crate::index::MAX_LINE,
        "files": files,
    })
}

/// Map a run that gave no usable answer to an error kind, from ssh's exit code and stderr
/// (OpenSSH messages are not translated, so the patterns hold whatever the locale).
pub fn classify(outcome: &RunOutcome) -> RemoteErrorKind {
    let e = outcome.stderr.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| e.contains(w));
    if has(&[
        "remote host identification has changed",
        "possible dns spoofing",
        "has changed and you have requested strict checking",
    ]) {
        RemoteErrorKind::HostKeyChanged
    } else if has(&[
        "host key verification failed",
        "authenticity of host",
        "host key is known for",
    ]) {
        RemoteErrorKind::HostKeyUnknown
    } else if has(&[
        "permission denied",
        "too many authentication failures",
        "no more authentication methods",
        "no supported authentication methods",
        "passphrase",
        "password:",
    ]) {
        RemoteErrorKind::AuthFailed
    } else if has(&[
        "could not resolve hostname",
        "name or service not known",
        "connection timed out",
        "operation timed out",
        "connection refused",
        "no route to host",
        "network is unreachable",
        "connection reset",
        "connection closed",
        "kex_exchange_identification",
        "broken pipe",
    ]) {
        RemoteErrorKind::Unreachable
    } else if outcome.exit_code == Some(127)
        || (e.contains("python3") && has(&["not found", "no such file", "unknown command"]))
    {
        RemoteErrorKind::PythonMissing
    } else if outcome.timed_out || outcome.exit_code == Some(255) {
        RemoteErrorKind::Unreachable
    } else {
        RemoteErrorKind::UnexpectedAnswer
    }
}

fn transport_error(e: TransportError) -> RemoteError {
    match e {
        TransportError::SshMissing => RemoteError::new(RemoteErrorKind::SshMissing, "no ssh"),
        TransportError::SpawnDisabled => {
            RemoteError::new(RemoteErrorKind::SpawnDisabled, "launch disabled")
        }
        TransportError::InvalidHost => RemoteError::new(RemoteErrorKind::InvalidHost, "host"),
        TransportError::Spawn(kind) => {
            RemoteError::new(RemoteErrorKind::SshMissing, format!("spawn: {kind:?}"))
        }
    }
}

/// A bounded, single-line debug detail of a failed run (exit code and the first words of
/// stderr; never logged above debug).
fn run_detail(outcome: &RunOutcome) -> String {
    let first = outcome
        .stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('@'))
        .unwrap_or("");
    let first: String = first.chars().take(120).collect();
    format!(
        "exit {:?}{}{} {}",
        outcome.exit_code,
        if outcome.timed_out { ", timed out" } else { "" },
        if outcome.overflow {
            ", too much output"
        } else {
            ""
        },
        codenotch_core::logging::redact(&first)
    )
}

/// The parse state of one answer.
struct Answer<'a> {
    cache: &'a mut RemoteCache,
    report: RoundReport,
    hello: bool,
    fatal: Option<RemoteError>,
    /// (key, cli is Claude, source, entry before, working entry, reset)
    open: Option<(String, bool, String, FileEntry, FileEntry, bool)>,
    done: Option<Done>,
    test: Option<TestCounts>,
}

impl Answer<'_> {
    fn fail(&mut self, kind: RemoteErrorKind, detail: &str) -> bool {
        self.fatal = Some(RemoteError::new(kind, detail));
        false
    }

    /// Handle one answer line; false = stop (protocol error or end).
    fn line(&mut self, line: &[u8]) -> bool {
        if line.len() < 2 || line[1] != b' ' {
            return self.fail(RemoteErrorKind::UnexpectedAnswer, "bad record");
        }
        let (tag, body) = (line[0], &line[2..]);
        if !self.hello {
            return match tag {
                b'H' => match serde_json::from_slice::<Hello>(body) {
                    Ok(h) if h.v == PROTOCOL => {
                        self.hello = true;
                        self.report.python = h.py.chars().take(32).collect();
                        self.report.zstd = h.zstd.chars().take(16).collect();
                        true
                    }
                    _ => self.fail(RemoteErrorKind::UnexpectedAnswer, "protocol version"),
                },
                b'X' => self.fatal_record(body),
                _ => self.fail(RemoteErrorKind::UnexpectedAnswer, "no hello"),
            };
        }
        if self.done.is_some() {
            return self.fail(RemoteErrorKind::UnexpectedAnswer, "after done");
        }
        match tag {
            b'X' => self.fatal_record(body),
            b'F' => {
                // A file left open = the server failed on it: nothing of it is committed.
                self.open = None;
                let Ok(f) = serde_json::from_slice::<FileStart>(body) else {
                    return self.fail(RemoteErrorKind::UnexpectedAnswer, "file record");
                };
                let claude = match f.cli.as_str() {
                    "claude" => true,
                    "codex" => false,
                    _ => return self.fail(RemoteErrorKind::UnexpectedAnswer, "cli"),
                };
                if !valid_key(&f.k) {
                    return self.fail(RemoteErrorKind::UnexpectedAnswer, "key");
                }
                let before = self.cache.files.get(&f.k).cloned().unwrap_or_default();
                let mut entry = before.clone();
                let mut reset = f.reset;
                if reset {
                    entry.reset();
                }
                if entry.offset != f.from {
                    if f.from != 0 {
                        return self.fail(RemoteErrorKind::UnexpectedAnswer, "offset");
                    }
                    entry.reset();
                    reset = true;
                }
                let source: String = f.src.chars().take(256).collect();
                self.open = Some((f.k, claude, source, before, entry, reset));
                true
            }
            b'L' => {
                let Some((_, claude, source, _, entry, _)) = self.open.as_mut() else {
                    return self.fail(RemoteErrorKind::UnexpectedAnswer, "line outside a file");
                };
                self.report.lines += 1;
                let outcome = if *claude {
                    claude_line(body, source, entry)
                } else {
                    codex_line(body, source, entry)
                };
                match outcome {
                    Outcome::Counted => self.report.counted += 1,
                    Outcome::Duplicate => self.report.duplicates += 1,
                    Outcome::Malformed => self.report.malformed += 1,
                    Outcome::Skipped | Outcome::Context => {}
                }
                true
            }
            b'E' => {
                let Ok(end) = serde_json::from_slice::<FileEnd>(body) else {
                    return self.fail(RemoteErrorKind::UnexpectedAnswer, "end record");
                };
                let Some((key, _, _, before, mut entry, reset)) = self.open.take() else {
                    return self.fail(RemoteErrorKind::UnexpectedAnswer, "end outside a file");
                };
                if key != end.k || end.h.len() > 64 {
                    return self.fail(RemoteErrorKind::UnexpectedAnswer, "end key");
                }
                entry.offset = end.o;
                entry.size = end.s;
                entry.mtime = Some(end.m);
                entry.head = Some(end.h);
                self.report.malformed += end.bad;
                self.report.long_lines += end.long;
                self.report.committed += 1;
                if reset {
                    self.report.restarted += 1;
                }
                if reset || entry.buckets != before.buckets {
                    self.report.new_data = true;
                }
                self.cache.files.insert(key, entry);
                true
            }
            b'T' => match serde_json::from_slice::<TestCounts>(body) {
                Ok(t) => {
                    self.test = Some(t);
                    true
                }
                Err(_) => self.fail(RemoteErrorKind::UnexpectedAnswer, "test record"),
            },
            b'D' => match serde_json::from_slice::<Done>(body) {
                Ok(d) => {
                    self.open = None;
                    self.done = Some(d);
                    true
                }
                Err(_) => self.fail(RemoteErrorKind::UnexpectedAnswer, "done record"),
            },
            _ => self.fail(RemoteErrorKind::UnexpectedAnswer, "unknown record"),
        }
    }

    fn fatal_record(&mut self, body: &[u8]) -> bool {
        let error = serde_json::from_slice::<Fatal>(body)
            .map(|f| f.error)
            .unwrap_or_default();
        if error == "python-old" {
            self.fail(RemoteErrorKind::PythonMissing, "python older than 3.8")
        } else {
            self.fail(RemoteErrorKind::UnexpectedAnswer, "refused request")
        }
    }

    /// The error of the run, if any, once it ended.
    fn finish(&mut self, run: Result<RunOutcome, TransportError>) -> Option<RemoteError> {
        let outcome = match run {
            Ok(o) => o,
            Err(e) => return Some(transport_error(e)),
        };
        self.report.bytes = outcome.bytes;
        if let Some(f) = self.fatal.take() {
            return Some(f);
        }
        if outcome.cancelled {
            return Some(RemoteError::new(RemoteErrorKind::Unreachable, "cancelled"));
        }
        if outcome.overflow {
            return Some(RemoteError::new(
                RemoteErrorKind::UnexpectedAnswer,
                run_detail(&outcome),
            ));
        }
        if self.done.is_some() {
            return None;
        }
        let kind = if self.hello {
            // The script started and the answer stopped short (killed, timed out, link lost).
            if outcome.timed_out {
                RemoteErrorKind::Unreachable
            } else {
                match classify(&outcome) {
                    RemoteErrorKind::UnexpectedAnswer | RemoteErrorKind::PythonMissing => {
                        RemoteErrorKind::UnexpectedAnswer
                    }
                    k => k,
                }
            }
        } else {
            classify(&outcome)
        };
        Some(RemoteError::new(kind, run_detail(&outcome)))
    }
}

/// One reading round of a machine: ask for everything new since `since` and fold it into
/// `cache` (file by file). Blocking; runs up to `options.limits.timeout`. Never takes the
/// analytics run lock. `cancel` (app shutdown) kills the transfer.
pub fn read_round(
    transport: &dyn Transport,
    host: &str,
    cache: &mut RemoteCache,
    since: i64,
    options: &RoundOptions,
    cancel: &AtomicBool,
) -> Round {
    let started = Instant::now();
    let input = stdin_payload(&round_request(cache, since, options.budget_secs));
    let mut answer = Answer {
        cache,
        report: RoundReport::default(),
        hello: false,
        fatal: None,
        open: None,
        done: None,
        test: None,
    };
    let run = transport.run(host, &input, &options.limits, cancel, &mut |l| {
        answer.line(l)
    });
    let error = answer.finish(run);
    let mut report = answer.report;
    if let Some(done) = &answer.done {
        report.more = done.more;
        report.files = done.files;
        report.skipped_zst = done.skipped_zst;
        report.server_errors = done.errors;
        if error.is_none() {
            answer.cache.skipped_zst = done.skipped_zst;
        }
    }
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    Round { report, error }
}

/// Try a machine without saving anything: connection, python version, transcript counts.
pub fn test_machine(
    transport: &dyn Transport,
    host: &str,
    cancel: &AtomicBool,
) -> Result<RemoteTestReport, RemoteError> {
    let mut scratch = RemoteCache::new("");
    let input = stdin_payload(&serde_json::json!({"v": PROTOCOL, "mode": "test"}));
    let limits = Limits {
        timeout: TEST_TIMEOUT,
        max_line: MAX_RECORD,
        max_output: 1024 * 1024,
    };
    let mut answer = Answer {
        cache: &mut scratch,
        report: RoundReport::default(),
        hello: false,
        fatal: None,
        open: None,
        done: None,
        test: None,
    };
    let run = transport.run(host, &input, &limits, cancel, &mut |l| answer.line(l));
    if let Some(e) = answer.finish(run) {
        return Err(e);
    }
    let Some(t) = answer.test.take() else {
        return Err(RemoteError::new(
            RemoteErrorKind::UnexpectedAnswer,
            "no counts",
        ));
    };
    Ok(RemoteTestReport {
        python: answer.report.python.clone(),
        claude_files: t.claude,
        codex_files: t.codex,
        zst_files: t.zst,
        zst_supported: answer.report.zstd == "module" || answer.report.zstd == "cmd",
    })
}
