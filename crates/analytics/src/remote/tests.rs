//! Remote reader tests. The script runs under a local `python3` / `python` >= 3.8 when one
//! exists (each such test prints `SKIPPED` and passes otherwise); the protocol, cache and
//! classification tests need no python.

use super::*;
use crate::cache::{Bucket, Tokens};
use crate::index::{self, IndexStats, Root};
use crate::parse::Cli;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// A python >= 3.8 on this machine (`python3`, then `python`), checked once.
fn python() -> Option<String> {
    static FOUND: OnceLock<Option<String>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            for cand in ["python3", "python"] {
                let Ok(out) = Command::new(cand)
                    .args(["-I", "-c", "import sys;print('%d %d'%sys.version_info[:2])"])
                    .output()
                else {
                    continue;
                };
                if !out.status.success() {
                    continue;
                }
                let text = String::from_utf8_lossy(&out.stdout);
                let mut it = text
                    .split_whitespace()
                    .filter_map(|n| n.parse::<u32>().ok());
                if let (Some(major), Some(minor)) = (it.next(), it.next()) {
                    if (major, minor) >= (3, 8) {
                        return Some(cand.to_string());
                    }
                }
            }
            None
        })
        .clone()
}

macro_rules! need_python {
    () => {
        match python() {
            Some(p) => p,
            None => {
                eprintln!("SKIPPED: no python >= 3.8 on this machine");
                return;
            }
        }
    };
}

/// Runs the script under the local python with `HOME` = a fixture folder (the host is ignored).
struct LocalPython {
    python: String,
    home: PathBuf,
}

impl Transport for LocalPython {
    fn run(
        &self,
        _host: &str,
        input: &[u8],
        limits: &Limits,
        cancel: &AtomicBool,
        on_line: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<RunOutcome, TransportError> {
        let mut cmd = Command::new(&self.python);
        cmd.args(["-I", "-c", BOOTSTRAP])
            .env("HOME", &self.home)
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME");
        run_command(cmd, input, limits, cancel, on_line)
    }
}

/// Keeps every answer line of the inner transport.
struct Capture<'a> {
    inner: &'a dyn Transport,
    seen: Mutex<Vec<Vec<u8>>>,
}

impl Transport for Capture<'_> {
    fn run(
        &self,
        host: &str,
        input: &[u8],
        limits: &Limits,
        cancel: &AtomicBool,
        on_line: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<RunOutcome, TransportError> {
        self.inner.run(host, input, limits, cancel, &mut |l| {
            self.seen.lock().unwrap().push(l.to_vec());
            on_line(l)
        })
    }
}

/// A canned answer.
struct Canned {
    lines: Vec<String>,
    outcome: RunOutcome,
}

impl Transport for Canned {
    fn run(
        &self,
        _host: &str,
        _input: &[u8],
        _limits: &Limits,
        _cancel: &AtomicBool,
        on_line: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<RunOutcome, TransportError> {
        let mut outcome = self.outcome.clone();
        for l in &self.lines {
            outcome.bytes += l.len() as u64 + 1;
            if !on_line(l.as_bytes()) {
                outcome.stopped = true;
                break;
            }
        }
        Ok(outcome)
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn append(path: &Path, text: &str) {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

fn claude(id: &str, ts: &str, model: &str, input: u64, output: u64) -> String {
    format!(
        r#"{{"type":"assistant","cwd":"/home/dev/app","timestamp":"{ts}","requestId":"req_{id}","gitBranch":"MARKER_BRANCH","message":{{"id":"{id}","model":"{model}","role":"assistant","stop_reason":"MARKER_STOP","content":[{{"type":"text","text":"MARKER_PROMPT words"}},{{"type":"thinking","thinking":"MARKER_THINKING"}}],"usage":{{"input_tokens":{input},"output_tokens":{output},"cache_creation_input_tokens":40,"cache_read_input_tokens":300,"cache_creation":{{"ephemeral_1h_input_tokens":10,"ephemeral_5m_input_tokens":30,"note":"MARKER_USAGE_EXTRA"}},"service_tier":"MARKER_TIER","speed":"standard","server_tool_use":{{"web_search_requests":0,"query":"MARKER_QUERY"}}}}}},"toolUseResult":{{"stdout":"MARKER_TOOL"}},"version":"MARKER_VERSION"}}"#
    ) + "\n"
}

fn token_count(ts: &str, input: u64, cached: u64, output: u64) -> String {
    format!(
        r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{input},"cached_input_tokens":{cached},"cache_write_input_tokens":0,"output_tokens":{output},"reasoning_output_tokens":0,"total_tokens":1}},"last_token_usage":{{"input_tokens":1,"note":"MARKER_LAST"}},"model_context_window":200000}},"rate_limits":{{"primary":{{"used_percent":5.0,"note":"MARKER_RATE"}}}}}}}}"#
    ) + "\n"
}

fn rollout_head(cwd: &str, model: &str) -> String {
    format!(
        "{{\"timestamp\":\"2026-11-12T09:59:00Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"s\",\"cwd\":\"{cwd}\",\"originator\":\"MARKER_ORIGIN\",\"instructions\":\"MARKER_INSTR\",\"git\":{{\"branch\":\"MARKER_BRANCH2\",\"repository_url\":\"MARKER_REPO\"}}}}}}\n\
         {{\"timestamp\":\"2026-11-12T09:59:01Z\",\"type\":\"turn_context\",\"payload\":{{\"cwd\":\"{cwd}\",\"model\":\"{model}\",\"approval_policy\":\"MARKER_POLICY\",\"user_instructions\":\"MARKER_USERINSTR\"}}}}\n\
         {{\"timestamp\":\"2026-11-12T09:59:02Z\",\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"MARKER_CODEX_PROMPT token_count turn_context\"}}]}}}}\n\
         {{\"timestamp\":\"2026-11-12T09:59:03Z\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":null,\"rate_limits\":{{\"note\":\"MARKER_TICK\"}}}}}}\n"
    )
}

/// Sum of buckets per (hour, cli, model, project).
fn totals<'a>(
    entries: impl Iterator<Item = &'a FileEntry>,
) -> BTreeMap<(i64, String, String, String), Tokens> {
    let mut out: BTreeMap<(i64, String, String, String), Tokens> = BTreeMap::new();
    for e in entries {
        for b in &e.buckets {
            out.entry((b.hour, b.cli.clone(), b.model.clone(), b.project.clone()))
                .or_default()
                .add(&b.tokens);
        }
    }
    out.retain(|_, t| !t.is_empty());
    out
}

fn local_roots(home: &Path) -> Vec<Root> {
    vec![
        Root {
            path: home.join(".claude").join("projects"),
            cli: Cli::Claude,
        },
        Root {
            path: home.join(".claude-work").join("projects"),
            cli: Cli::Claude,
        },
        Root {
            path: home.join(".codex").join("sessions"),
            cli: Cli::Codex,
        },
        Root {
            path: home.join(".codex").join("archived_sessions"),
            cli: Cli::Codex,
        },
    ]
}

fn index_locally(home: &Path) -> (crate::cache::Cache, IndexStats) {
    let mut cache = crate::cache::Cache::empty();
    let stats = index::update(&mut cache, &local_roots(home), 0);
    (cache, stats)
}

fn round(t: &dyn Transport, cache: &mut RemoteCache) -> Round {
    read_round(
        t,
        "local",
        cache,
        0,
        &RoundOptions::default(),
        &AtomicBool::new(false),
    )
}

/// A fixture home with Claude (two profiles, a subagent, streaming re-writes, odd lines) and
/// Codex (sessions and archived) transcripts, every non-whitelisted field full of markers.
/// `parity`: add an over-long line (skipped on both sides); otherwise add a line whose working
/// directory is longer than any real one (dropped by the script's bounds, so not comparable).
fn fixture(home: &Path, parity: bool) {
    let p = home.join(".claude").join("projects").join("-home-dev-app");
    let mut s1 = String::new();
    s1.push_str("{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"MARKER_USER_PROMPT\"},\"cwd\":\"/home/dev/app\"}\n");
    s1.push_str(&claude(
        "msg_1",
        "2026-11-12T10:15:00Z",
        "claude-opus-5-5",
        10,
        20,
    ));
    s1.push_str(&claude(
        "msg_1",
        "2026-11-12T10:15:01Z",
        "claude-opus-5-5",
        10,
        50,
    ));
    s1.push_str(
        &claude("msg_2", "2026-11-12T11:00:00Z", "claude-sonnet-5-5", 5, 7).replace('\n', "\r\n"),
    );
    s1.push('\n');
    s1.push_str("{\"type\":\"user\",\"toolUseResult\":{\"usage\":{\"input_tokens\":5},\"out\":\"MARKER_TOOL2\"}}\n");
    s1.push_str("{\"type\":\"assistant\",\"timestamp\":\"2026-11-12T10:00:00Z\",\"message\":{\"id\":\"syn\",\"model\":\"<synthetic>\",\"usage\":{\"input_tokens\":0}}}\n");
    s1.push_str("{\"type\":\"assistant\",\"usage\" broken MARKER_BROKEN\n");
    s1.push_str("{\"type\":\"assistant\",\"message\":\"MARKER_NOT_AN_OBJECT\",\"usage\":1}\n");
    s1.push_str("{\"type\":\"assistant\",\"message\":{\"id\":\"nots\",\"model\":\"m\",\"usage\":{\"input_tokens\":1}}}\n");
    if !parity {
        s1.push_str(&format!(
        "{{\"type\":\"assistant\",\"cwd\":\"/{}MARKER_LONG_CWD\",\"timestamp\":\"2026-11-12T12:00:00Z\",\"message\":{{\"id\":\"msg_3\",\"model\":{{\"x\":\"MARKER_MODEL_OBJ\"}},\"usage\":{{\"input_tokens\":3,\"output_tokens\":-4,\"cache_read_input_tokens\":2.9,\"speed\":\"fast\"}}}}}}\n",
        "a".repeat(5000)
    ));
    }
    s1.push_str("{\"type\":\"assistant\",\"timestamp\":\"2026-11-12T12:30:00Z\",\"message\":{\"model\":\"claude-haiku-4-5\",\"usage\":{\"input_tokens\":9}}}\n");
    s1.push_str("{\"type\":\"assistant\",\"timestamp\":\"2026-11-12T12:4"); // partial last line
    write(&p.join("s1.jsonl"), &s1);
    write(
        &p.join("s1").join("subagents").join("agent-1.jsonl"),
        &claude("msg_9", "2026-11-12T10:20:00Z", "claude-sonnet-5-5", 1, 2),
    );
    let mut s2 = claude("msg_w", "2026-11-13T08:00:00Z", "claude-opus-5-5", 100, 200);
    if parity {
        s2.push_str(&"MARKER_HUGE".repeat(index::MAX_LINE / 11 + 10));
        s2.push('\n');
    }
    s2.push_str(&claude(
        "msg_w2",
        "2026-11-13T09:00:00Z",
        "claude-opus-5-5",
        1,
        1,
    ));
    write(
        &home
            .join(".claude-work")
            .join("projects")
            .join("p")
            .join("s2.jsonl"),
        &s2,
    );
    // Not a transcript.
    write(&p.join("notes.txt"), "MARKER_NOTES\n");

    let day = home
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join("11")
        .join("12");
    write(
        &day.join("rollout-2026-11-12T09-59-00-aaaa.jsonl"),
        &format!(
            "{}{}{}{}{}",
            rollout_head("/home/dev/cli", "gpt-5-codex"),
            token_count("2026-11-12T10:00:05Z", 1000, 600, 50),
            token_count("2026-11-12T10:00:06Z", 1000, 600, 50),
            "{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":\"MARKER_BAD_INFO\"}}\n",
            token_count("2026-11-12T11:30:00Z", 1500, 1000, 80),
        ),
    );
    write(&day.join("notes.jsonl"), "{\"MARKER_NOT_ROLLOUT\":1}\n");
    write(
        &home
            .join(".codex")
            .join("archived_sessions")
            .join("rollout-2026-11-01T08-00-00-bbbb.jsonl"),
        &format!(
            "{}{}",
            rollout_head("/home/dev/old", "gpt-5"),
            token_count("2026-11-01T08:10:00Z", 300, 0, 30),
        ),
    );
}

// ---------------------------------------------------------------------------------------------
// Script runs (local python)
// ---------------------------------------------------------------------------------------------

#[test]
fn script_and_local_index_give_the_same_buckets() {
    let py = need_python!();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    fixture(&home, true);
    let (local, stats) = index_locally(&home);
    let t = LocalPython {
        python: py,
        home: home.clone(),
    };
    let mut rc = RemoteCache::new("m-test");
    let r = round(&t, &mut rc);
    assert_eq!(r.error, None, "{r:?}");
    assert!(!r.report.more);
    assert_eq!(r.report.committed, 5, "{:?}", r.report);
    assert!(r.report.new_data);
    let want = totals(local.files.values());
    assert!(!want.is_empty());
    assert_eq!(totals(rc.files.values()), want);
    assert_eq!(
        r.report.malformed, stats.malformed,
        "{:?} vs {stats:?}",
        r.report
    );
    assert_eq!(r.report.long_lines, 1);
    assert_eq!(
        (r.report.counted, r.report.duplicates),
        (stats.counted, stats.duplicates)
    );
    // Keys: profile label + relative path for Claude, the stem for Codex.
    let keys: Vec<&str> = rc.files.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "claude:.claude-work/p/s2.jsonl",
            "claude:.claude/-home-dev-app/s1.jsonl",
            "claude:.claude/-home-dev-app/s1/subagents/agent-1.jsonl",
            "codex:rollout-2026-11-01T08-00-00-bbbb",
            "codex:rollout-2026-11-12T09-59-00-aaaa",
        ]
    );
    // The partial last line is left for later: same offset as the local index.
    let local_s1 = local
        .files
        .iter()
        .find(|(k, _)| k.ends_with("s1.jsonl"))
        .map(|(_, e)| e)
        .unwrap();
    let remote_s1 = &rc.files["claude:.claude/-home-dev-app/s1.jsonl"];
    assert_eq!(remote_s1.offset, local_s1.offset);
    assert_eq!(remote_s1.head, local_s1.head, "same head signature format");

    // A second round with nothing new reads nothing.
    let r2 = round(&t, &mut rc);
    assert_eq!(r2.error, None);
    assert_eq!((r2.report.committed, r2.report.new_data), (0, false));
    assert_eq!(totals(rc.files.values()), want);
}

#[test]
fn script_output_carries_no_other_field() {
    let py = need_python!();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    fixture(&home, false);
    let inner = LocalPython { python: py, home };
    let t = Capture {
        inner: &inner,
        seen: Mutex::new(Vec::new()),
    };
    let mut rc = RemoteCache::new("m");
    let r = round(&t, &mut rc);
    assert_eq!(r.error, None);
    let seen = t.seen.lock().unwrap();
    assert!(seen.len() > 10);
    let all = seen.concat();
    let text = String::from_utf8_lossy(&all);
    assert!(!text.contains("MARKER"), "a marker left the server");
    // Data lines hold whitelisted keys only.
    fn keys(v: &Value, path: &str, out: &mut Vec<String>) {
        if let Value::Object(m) = v {
            for (k, v) in m {
                let p = format!("{path}.{k}");
                out.push(p.clone());
                keys(v, &p, out);
            }
        }
    }
    let allowed = [
        ".type",
        ".timestamp",
        ".requestId",
        ".cwd",
        ".message",
        ".message.id",
        ".message.model",
        ".message.usage",
        ".message.usage.input_tokens",
        ".message.usage.output_tokens",
        ".message.usage.cache_creation_input_tokens",
        ".message.usage.cache_read_input_tokens",
        ".message.usage.cache_creation",
        ".message.usage.cache_creation.ephemeral_1h_input_tokens",
        ".message.usage.speed",
        ".payload",
        ".payload.type",
        ".payload.cwd",
        ".payload.model",
        ".payload.info",
        ".payload.info.total_token_usage",
        ".payload.info.total_token_usage.input_tokens",
        ".payload.info.total_token_usage.cached_input_tokens",
        ".payload.info.total_token_usage.cache_write_input_tokens",
        ".payload.info.total_token_usage.output_tokens",
    ];
    for line in seen.iter().filter(|l| l.starts_with(b"L ")) {
        let v: Value = serde_json::from_slice(&line[2..]).unwrap();
        let mut found = Vec::new();
        keys(&v, "", &mut found);
        for k in found {
            assert!(allowed.contains(&k.as_str()), "{k}");
        }
    }
}

#[test]
fn resume_partial_lines_shrink_and_replace_follow_the_local_index() {
    let py = need_python!();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let file = home
        .join(".claude")
        .join("projects")
        .join("p")
        .join("s.jsonl");
    let t = LocalPython {
        python: py,
        home: home.clone(),
    };
    let root = Root {
        path: home.join(".claude").join("projects"),
        cli: Cli::Claude,
    };
    let mut local = FileEntry::default();
    let mut rc = RemoteCache::new("m");
    let key = "claude:.claude/p/s.jsonl";
    let mut check = |rc: &mut RemoteCache, restarted: u32| {
        let mut st = IndexStats::default();
        let meta = std::fs::metadata(&file).unwrap();
        index::index_file(&file, &meta, &root, &mut local, &mut st).unwrap();
        let r = round(&t, rc);
        assert_eq!(r.error, None);
        assert_eq!(r.report.restarted, restarted);
        assert_eq!(st.files_restarted, restarted);
        assert_eq!(
            totals(rc.files.values()),
            totals(std::iter::once(&local)),
            "{:?}",
            r.report
        );
        assert_eq!(rc.files[key].offset, local.offset);
    };
    let full = claude("m1", "2026-11-12T10:30:00Z", "claude-opus-5-5", 1, 5);
    let second = claude("m2", "2026-11-12T11:30:00Z", "claude-opus-5-5", 1, 7);
    write(&file, &format!("{full}{}", &second[..20]));
    check(&mut rc, 0);
    append(
        &file,
        &format!("{}{{not json \"usage\"\n\n{full}", &second[20..]),
    );
    check(&mut rc, 0);
    // Shrink: start over.
    write(
        &file,
        &claude("m9", "2026-11-12T12:30:00Z", "claude-opus-5-5", 1, 3),
    );
    check(&mut rc, 1);
    // Replaced by a larger, different file: head changes, start over.
    write(
        &file,
        &format!(
            "{}{}",
            claude("x1", "2026-11-12T09:30:00Z", "claude-opus-5-5", 1, 100),
            claude("x2", "2026-11-12T09:31:00Z", "claude-opus-5-5", 1, 200)
        ),
    );
    check(&mut rc, 1);
}

#[test]
fn streaming_rewrites_across_two_rounds_count_once() {
    let py = need_python!();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let file = home
        .join(".claude")
        .join("projects")
        .join("p")
        .join("s.jsonl");
    let t = LocalPython {
        python: py,
        home: home.clone(),
    };
    write(
        &file,
        &claude("msg_1", "2026-11-12T10:15:00Z", "claude-opus-5-5", 10, 20),
    );
    let mut rc = RemoteCache::new("m");
    assert_eq!(round(&t, &mut rc).error, None);
    append(
        &file,
        &claude("msg_1", "2026-11-12T11:15:00Z", "claude-opus-5-5", 10, 50),
    );
    append(
        &file,
        &claude("msg_1", "2026-11-12T11:16:00Z", "claude-opus-5-5", 10, 50),
    );
    let r = round(&t, &mut rc);
    assert_eq!(r.error, None);
    assert!(r.report.new_data);
    let e = &rc.files["claude:.claude/p/s.jsonl"];
    assert_eq!(e.buckets.len(), 1, "growth goes to the first hour");
    assert_eq!(
        (e.buckets[0].tokens.input, e.buckets[0].tokens.output),
        (10, 50)
    );
}

/// Compress `src` into `dst` with the local python's `compression.zstd` (3.14+); false when
/// that module is missing.
fn zstd_compress(py: &str, src: &Path, dst: &Path) -> bool {
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    Command::new(py)
        .args([
            "-I",
            "-c",
            "import sys\nfrom compression import zstd\nopen(sys.argv[2],'wb').write(zstd.compress(open(sys.argv[1],'rb').read()))",
        ])
        .arg(src)
        .arg(dst)
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn a_rollout_archived_and_compressed_is_the_same_entry() {
    let py = need_python!();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let stem = "rollout-2026-11-12T09-59-00-cccc";
    let live = home
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join(format!("{stem}.jsonl"));
    let first = format!(
        "{}{}",
        rollout_head("/home/dev/z", "gpt-5-codex"),
        token_count("2026-11-12T10:00:05Z", 1000, 600, 50)
    );
    write(&live, &first);
    let t = LocalPython {
        python: py.clone(),
        home: home.clone(),
    };
    let mut rc = RemoteCache::new("m");
    assert_eq!(round(&t, &mut rc).error, None);
    let key = format!("codex:{stem}");
    let offset = rc.files[&key].offset;

    // The session goes on, then is archived compressed and the plain file removed.
    let full = format!(
        "{first}{}",
        token_count("2026-11-12T11:30:00Z", 1500, 1000, 80)
    );
    let plain = dir.path().join("plain").join(format!("{stem}.jsonl"));
    write(&plain, &full);
    let zst = home
        .join(".codex")
        .join("archived_sessions")
        .join(format!("{stem}.jsonl.zst"));
    if !zstd_compress(&py, &plain, &zst) {
        eprintln!("SKIPPED: the local python has no compression.zstd");
        return;
    }
    std::fs::remove_file(&live).unwrap();
    let r = round(&t, &mut rc);
    assert_eq!(r.error, None, "{r:?}");
    assert_eq!(r.report.zstd, "module");
    assert_eq!(
        (r.report.committed, r.report.restarted),
        (1, 0),
        "resumed, not restarted"
    );
    assert_eq!(rc.files.len(), 1);
    assert!(
        rc.files[&key].offset > offset,
        "offsets in uncompressed bytes"
    );
    assert_eq!(rc.files[&key].offset, full.len() as u64);
    // Counted once: the same buckets as indexing the full plain file.
    let mut local = FileEntry::default();
    let root = Root {
        path: plain.parent().unwrap().to_path_buf(),
        cli: Cli::Codex,
    };
    let meta = std::fs::metadata(&plain).unwrap();
    index::index_file(&plain, &meta, &root, &mut local, &mut IndexStats::default()).unwrap();
    assert_eq!(totals(rc.files.values()), totals(std::iter::once(&local)));

    // Both forms present: the plain one wins (nothing new, nothing doubled).
    write(&live, &full);
    let r = round(&t, &mut rc);
    assert_eq!(r.error, None);
    assert_eq!(totals(rc.files.values()), totals(std::iter::once(&local)));

    // The test mode counts both kinds.
    let report = test_machine(&t, "local", &AtomicBool::new(false)).unwrap();
    assert_eq!((report.codex_files, report.zst_files), (1, 0), "{report:?}");
    assert!(report.zst_supported);
    assert!(!report.python.is_empty());
}

#[test]
fn a_file_gone_from_the_server_keeps_its_figures_until_the_horizon() {
    let py = need_python!();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    fixture(&home, false);
    let t = LocalPython {
        python: py,
        home: home.clone(),
    };
    let mut rc = RemoteCache::new("m");
    assert_eq!(round(&t, &mut rc).error, None);
    let before = totals(rc.files.values());
    let sessions = rc.sessions();
    std::fs::remove_dir_all(home.join(".claude-work")).unwrap();
    let r = round(&t, &mut rc);
    assert_eq!(r.error, None);
    assert_eq!(totals(rc.files.values()), before);
    assert_eq!(rc.sessions(), sessions);
    // Out of the horizon: forgotten.
    let latest = rc
        .files
        .values()
        .flat_map(|e| e.buckets.iter().map(|b| b.hour))
        .max()
        .unwrap();
    rc.prune(latest + 1);
    assert!(rc.files.values().all(|e| e.buckets.is_empty()));
    rc.prune(i64::MAX);
    assert!(rc.files.is_empty());
}

#[test]
fn a_tiny_budget_reads_in_several_rounds_and_loses_nothing() {
    let py = need_python!();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let file = home
        .join(".claude")
        .join("projects")
        .join("p")
        .join("big.jsonl");
    let mut text = String::new();
    for i in 0..5000u64 {
        text.push_str(&claude(
            &format!("m{i}"),
            &format!("2026-11-12T{:02}:00:00Z", i % 24),
            "claude-opus-5-5",
            1,
            i,
        ));
    }
    write(&file, &text);
    write(
        &home
            .join(".claude")
            .join("projects")
            .join("p")
            .join("small.jsonl"),
        &claude("s1", "2026-11-12T10:00:00Z", "claude-opus-5-5", 1, 1),
    );
    let t = LocalPython {
        python: py,
        home: home.clone(),
    };
    let mut rc = RemoteCache::new("m");
    let options = RoundOptions {
        budget_secs: 0,
        ..RoundOptions::default()
    };
    let mut rounds = 0;
    loop {
        rounds += 1;
        assert!(rounds < 20);
        let r = read_round(&t, "local", &mut rc, 0, &options, &AtomicBool::new(false));
        assert_eq!(r.error, None);
        if !r.report.more {
            break;
        }
        assert!(r.report.committed >= 1, "every round makes progress");
    }
    assert!(rounds >= 3, "{rounds}");
    let (local, _) = index_locally(&home);
    assert_eq!(totals(rc.files.values()), totals(local.files.values()));
}

#[test]
fn the_runner_kills_on_timeout_and_never_deadlocks_on_full_pipes() {
    let py = need_python!();
    let cancel = AtomicBool::new(false);
    // Writes a lot on both pipes and never reads its (large) stdin.
    let mut cmd = Command::new(&py);
    cmd.args([
        "-I",
        "-c",
        "import sys\nsys.stderr.write('e'*2000000)\nsys.stderr.flush()\nfor i in range(20000): sys.stdout.buffer.write(b'x'*100+b'\\n')\n",
    ]);
    let mut n = 0;
    let limits = Limits {
        timeout: Duration::from_secs(60),
        max_line: 1000,
        max_output: 1 << 30,
    };
    let out = run_command(cmd, &vec![b'i'; 8 << 20], &limits, &cancel, &mut |l| {
        assert_eq!(l.len(), 100);
        n += 1;
        true
    })
    .unwrap();
    assert_eq!(n, 20000);
    assert_eq!(out.exit_code, Some(0));
    assert_eq!(out.stderr.len(), STDERR_KEEP_FOR_TESTS);

    let mut cmd = Command::new(&py);
    cmd.args([
        "-I",
        "-c",
        "import time\nprint('hi', flush=True)\ntime.sleep(60)",
    ]);
    let started = Instant::now();
    let limits = Limits {
        timeout: Duration::from_secs(2),
        ..limits
    };
    let out = run_command(cmd, b"", &limits, &cancel, &mut |_| true).unwrap();
    assert!(out.timed_out);
    assert_eq!(out.exit_code, None);
    assert!(started.elapsed() < Duration::from_secs(15));

    // Cancelled (app shutdown).
    let mut cmd = Command::new(&py);
    cmd.args(["-I", "-c", "import time\ntime.sleep(60)"]);
    let flag = AtomicBool::new(true);
    let out = run_command(cmd, b"", &limits, &flag, &mut |_| true).unwrap();
    assert!(out.cancelled);
}

const STDERR_KEEP_FOR_TESTS: usize = 8 * 1024;

// ---------------------------------------------------------------------------------------------
// Protocol, cache and classification (no python)
// ---------------------------------------------------------------------------------------------

fn canned(lines: &[&str], exit: Option<i32>, stderr: &str) -> Canned {
    Canned {
        lines: lines.iter().map(|s| s.to_string()).collect(),
        outcome: RunOutcome {
            exit_code: exit,
            stderr: stderr.into(),
            ..Default::default()
        },
    }
}

const HELLO: &str = r#"H {"v":1,"py":"3.12.3","zstd":"none"}"#;

fn data_line(id: &str, out: u64) -> String {
    format!(
        "L {}",
        r#"{"type":"assistant","timestamp":"2026-11-12T10:00:00Z","cwd":"/w","message":{"id":"ID","model":"claude-opus-5-5","usage":{"input_tokens":1,"output_tokens":OUT}}}"#
            .replace("ID", id)
            .replace("OUT", &out.to_string())
    )
}

#[test]
fn truncated_answer_keeps_completed_files_only() {
    let l1 = data_line("a", 5);
    let l2 = data_line("b", 7);
    let t = canned(
        &[
            HELLO,
            r#"F {"k":"claude:.claude/p/a.jsonl","cli":"claude","src":"claude:.claude","reset":false,"from":0}"#,
            &l1,
            r#"E {"k":"claude:.claude/p/a.jsonl","o":120,"s":130,"m":1700000000,"h":"120:0000000000000001","lines":1,"bad":0,"long":0,"partial":false}"#,
            r#"F {"k":"claude:.claude/p/b.jsonl","cli":"claude","src":"claude:.claude","reset":false,"from":0}"#,
            &l2,
        ],
        Some(255),
        "Connection reset by 10.0.0.2 port 22\r\n",
    );
    let mut rc = RemoteCache::new("m");
    let r = round(&t, &mut rc);
    assert_eq!(
        r.error.as_ref().map(|e| e.kind),
        Some(RemoteErrorKind::Unreachable)
    );
    assert_eq!(r.report.committed, 1);
    assert_eq!(rc.files.len(), 1);
    let a = &rc.files["claude:.claude/p/a.jsonl"];
    assert_eq!((a.offset, a.size, a.mtime), (120, 130, Some(1_700_000_000)));
    assert_eq!(a.buckets[0].tokens.output, 5);
    assert_eq!(a.buckets[0].source, "claude:.claude");
}

#[test]
fn garbage_or_inconsistent_answers_are_refused() {
    let orphan = data_line("a", 1);
    for lines in [
        vec!["Welcome to Ubuntu!"],
        vec![r#"H {"v":2}"#],
        vec![HELLO, "Z {}"],
        vec![HELLO, orphan.as_str()],
        vec![HELLO, r#"F {"k":"/etc/passwd","cli":"claude","from":0}"#],
        vec![HELLO, r#"F {"k":"codex:x","cli":"gemini","from":0}"#],
        vec![HELLO, r#"F {"k":"codex:x","cli":"codex","from":99}"#],
        vec![
            HELLO,
            r#"F {"k":"codex:x","cli":"codex","from":0}"#,
            r#"E {"k":"codex:y","o":1,"s":1,"m":1,"h":"1:00"}"#,
        ],
        vec![HELLO, r#"D {"more":false}"#, HELLO],
    ] {
        let t = canned(&lines, Some(0), "");
        let mut rc = RemoteCache::new("m");
        let r = round(&t, &mut rc);
        assert_eq!(
            r.error.as_ref().map(|e| e.kind),
            Some(RemoteErrorKind::UnexpectedAnswer),
            "{lines:?}"
        );
        assert!(rc.files.is_empty(), "{lines:?}");
    }
    // Python too old.
    let t = canned(&[r#"X {"error":"python-old","py":"3.6.9"}"#], Some(0), "");
    let r = round(&t, &mut RemoteCache::new("m"));
    assert_eq!(
        r.error.map(|e| e.kind),
        Some(RemoteErrorKind::PythonMissing)
    );
    // A clean answer with "more".
    let t = canned(
        &[
            HELLO,
            r#"D {"more":true,"files":3,"skippedZst":2,"errors":1}"#,
        ],
        Some(0),
        "",
    );
    let mut rc = RemoteCache::new("m");
    let r = round(&t, &mut rc);
    assert_eq!(r.error, None);
    assert!(r.report.more);
    assert_eq!((r.report.skipped_zst, r.report.server_errors), (2, 1));
    assert_eq!(rc.skipped_zst, 2);
}

#[test]
fn a_reset_or_a_new_start_replaces_the_cached_entry() {
    let mut rc = RemoteCache::new("m");
    let mut old = FileEntry {
        offset: 500,
        size: 500,
        ..Default::default()
    };
    old.buckets.push(Bucket {
        hour: 0,
        cli: "claude".into(),
        model: "x".into(),
        tokens: Tokens {
            input: 99,
            ..Default::default()
        },
        ..Default::default()
    });
    rc.files.insert("claude:.claude/p/a.jsonl".into(), old);
    let l = data_line("n", 3);
    let t = canned(
        &[
            HELLO,
            r#"F {"k":"claude:.claude/p/a.jsonl","cli":"claude","src":"s","reset":true,"from":0}"#,
            &l,
            r#"E {"k":"claude:.claude/p/a.jsonl","o":100,"s":100,"m":5,"h":"100:00"}"#,
            r#"D {"more":false}"#,
        ],
        Some(0),
        "",
    );
    let r = round(&t, &mut rc);
    assert_eq!(r.error, None);
    assert_eq!((r.report.restarted, r.report.new_data), (1, true));
    let e = &rc.files["claude:.claude/p/a.jsonl"];
    assert_eq!(e.buckets.len(), 1);
    assert_eq!(e.buckets[0].tokens.output, 3);
}

#[test]
fn the_request_lists_known_files_within_the_horizon() {
    let mut rc = RemoteCache::new("m");
    rc.files.insert(
        "codex:new".into(),
        FileEntry {
            offset: 10,
            size: 12,
            mtime: Some(2_000),
            head: Some("10:00".into()),
            ..Default::default()
        },
    );
    rc.files.insert(
        "codex:old".into(),
        FileEntry {
            mtime: Some(500),
            ..Default::default()
        },
    );
    let req = round_request(&rc, 1_000, 45);
    assert_eq!(req["v"], 1);
    assert_eq!(req["since"], 1_000);
    assert_eq!(req["files"]["codex:new"]["o"], 10);
    assert_eq!(req["files"]["codex:new"]["h"], "10:00");
    assert!(req["files"].get("codex:old").is_none());
    let payload = stdin_payload(&req);
    let text = String::from_utf8(payload).unwrap();
    let (len, rest) = text.split_once('\n').unwrap();
    assert_eq!(len.parse::<usize>().unwrap(), SCRIPT.len());
    assert!(rest.starts_with(SCRIPT));
    assert!(rest[SCRIPT.len()..].starts_with("{\""));
    assert!(text.ends_with("}\n"));
}

#[test]
fn ssh_errors_are_classified_whatever_the_wording_around_them() {
    let case = |code: Option<i32>, stderr: &str| {
        classify(&RunOutcome {
            exit_code: code,
            stderr: stderr.into(),
            ..Default::default()
        })
    };
    use RemoteErrorKind::*;
    let changed = "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\r\n@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\nIT IS POSSIBLE THAT SOMEONE IS DOING SOMETHING NASTY!\r\nHost key for box has changed and you have requested strict checking.\r\nHost key verification failed.\r\n";
    assert_eq!(case(Some(255), changed), HostKeyChanged);
    assert_eq!(
        case(
            Some(255),
            "No ED25519 host key is known for box and you have requested strict checking.\r\nHost key verification failed.\r\n"
        ),
        HostKeyUnknown
    );
    assert_eq!(
        case(Some(255), "Host key verification failed.\n"),
        HostKeyUnknown
    );
    assert_eq!(
        case(
            Some(255),
            "dev@box: Permission denied (publickey,password).\r\n"
        ),
        AuthFailed
    );
    assert_eq!(
        case(
            Some(255),
            "Load key \"id_ed25519\": incorrect passphrase supplied to decrypt private key\r\n"
        ),
        AuthFailed
    );
    assert_eq!(
        case(
            Some(255),
            "ssh: Could not resolve hostname nowhere: No such host is known.\r\n"
        ),
        Unreachable
    );
    assert_eq!(
        case(
            Some(255),
            "ssh: connect to host 10.0.0.9 port 22: Connection timed out\r\n"
        ),
        Unreachable
    );
    assert_eq!(
        case(
            Some(255),
            "ssh: connect to host box port 22: Connection refused\r\n"
        ),
        Unreachable
    );
    assert_eq!(
        case(
            Some(255),
            "kex_exchange_identification: read: Connection reset\r\n"
        ),
        Unreachable
    );
    assert_eq!(
        case(Some(127), "nice: 'python3': No such file or directory\n"),
        PythonMissing
    );
    assert_eq!(
        case(Some(127), "fish: Unknown command: python3\n"),
        PythonMissing
    );
    assert_eq!(case(Some(1), "sh: 1: python3: not found\n"), PythonMissing);
    assert_eq!(case(Some(255), ""), Unreachable);
    assert_eq!(
        classify(&RunOutcome {
            timed_out: true,
            ..Default::default()
        }),
        Unreachable
    );
    assert_eq!(
        case(Some(1), "Traceback (most recent call last):\n"),
        UnexpectedAnswer
    );
    assert_eq!(case(Some(0), ""), UnexpectedAnswer);
    // Upper/lower case does not matter.
    assert_eq!(case(Some(255), "PERMISSION DENIED (PUBLICKEY)"), AuthFailed);
}

#[test]
fn transport_failures_map_to_their_kind() {
    struct Fails(TransportError);
    impl Transport for Fails {
        fn run(
            &self,
            _: &str,
            _: &[u8],
            _: &Limits,
            _: &AtomicBool,
            _: &mut dyn FnMut(&[u8]) -> bool,
        ) -> Result<RunOutcome, TransportError> {
            Err(self.0)
        }
    }
    for (e, kind) in [
        (TransportError::SshMissing, RemoteErrorKind::SshMissing),
        (
            TransportError::SpawnDisabled,
            RemoteErrorKind::SpawnDisabled,
        ),
        (TransportError::InvalidHost, RemoteErrorKind::InvalidHost),
    ] {
        let r = round(&Fails(e), &mut RemoteCache::new("m"));
        assert_eq!(r.error.map(|e| e.kind), Some(kind));
        assert_eq!(
            test_machine(&Fails(e), "h", &AtomicBool::new(false)).map_err(|e| e.kind),
            Err(kind)
        );
    }
}

#[test]
fn an_unreadable_cache_is_moved_aside_not_destroyed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("analytics-remote-m-1.json");
    // Missing: empty, nothing moved.
    let (c, aside) = RemoteCache::load_for_update(&path, "m-1", 100);
    assert!(c.files.is_empty() && aside.is_none());
    // A good file round-trips (and keeps lastOkAt / skippedZst).
    let mut good = RemoteCache::new("m-1");
    good.last_ok_at = Some(42);
    good.skipped_zst = 3;
    good.files.insert(
        "codex:x".into(),
        FileEntry {
            offset: 7,
            ..Default::default()
        },
    );
    good.save(&path).unwrap();
    let (c, aside) = RemoteCache::load_for_update(&path, "m-1", 100);
    assert_eq!((c, aside), (good.clone(), None));
    assert_eq!(RemoteCache::load(&path, "m-1"), good);
    // Garbage: moved aside, original gone, empty cache returned.
    std::fs::write(&path, b"{ not json").unwrap();
    let (c, aside) = RemoteCache::load_for_update(&path, "m-1", 100);
    assert!(c.files.is_empty());
    let aside = aside.expect("moved aside");
    assert_eq!(
        aside.file_name().unwrap().to_string_lossy(),
        "analytics-remote-m-1.unreadable-100.json"
    );
    assert_eq!(std::fs::read(&aside).unwrap(), b"{ not json");
    assert!(!path.exists());
    // A foreign version is unreadable too; the read-only load never moves anything.
    std::fs::write(&path, br#"{"version":9,"files":{}}"#).unwrap();
    assert!(RemoteCache::load(&path, "m-1").files.is_empty());
    assert!(path.exists());
}
