//! Remote machine scheduling with a fake transport (no ssh, no network), the engine driven by
//! hand (no engine thread).

use super::*;
use crate::Tuning;
use codenotch_analytics::remote::{Limits, RunOutcome, Transport, TransportError};
use codenotch_core::{
    Env, FakeHttp, MemorySecrets, NoopSystem, Paths, RemoteErrorKind, RemoteMachine, RemoteState,
    RemoteTestState,
};
use std::collections::VecDeque;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

const NOW: i64 = 1_800_000_000; // 2027-01-15T08:00:00Z
const HELLO: &str = r#"H {"v":1,"py":"3.14.4","zstd":"module"}"#;

/// Canned answers, in order; then "nothing new".
#[derive(Default)]
struct Fake {
    answers: Mutex<VecDeque<(Vec<String>, RunOutcome)>>,
    calls: AtomicUsize,
    hosts: Mutex<Vec<String>>,
}

impl Fake {
    fn push(&self, lines: Vec<String>, exit: Option<i32>, stderr: &str) {
        self.answers.lock().unwrap().push_back((
            lines,
            RunOutcome {
                exit_code: exit,
                stderr: stderr.into(),
                ..Default::default()
            },
        ));
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl Transport for Fake {
    fn run(
        &self,
        host: &str,
        _input: &[u8],
        _limits: &Limits,
        _cancel: &AtomicBool,
        on_line: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<RunOutcome, TransportError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.hosts.lock().unwrap().push(host.to_string());
        let (lines, outcome) = self.answers.lock().unwrap().pop_front().unwrap_or_else(|| {
            (
                vec![HELLO.into(), r#"D {"more":false}"#.into()],
                RunOutcome {
                    exit_code: Some(0),
                    ..Default::default()
                },
            )
        });
        for l in &lines {
            if !on_line(l.as_bytes()) {
                break;
            }
        }
        Ok(outcome)
    }
}

fn file_answer(name: &str, output: u64, more: bool) -> Vec<String> {
    let key = format!("claude:.claude/p/{name}.jsonl");
    vec![
        HELLO.into(),
        format!(
            r#"F {{"k":"{key}","cli":"claude","src":"claude:.claude","reset":false,"from":0}}"#
        ),
        format!(
            r#"L {{"type":"assistant","timestamp":"2027-01-15T07:10:00Z","cwd":"/srv/app","message":{{"id":"{name}","model":"claude-opus-5-5","usage":{{"input_tokens":1,"output_tokens":{output}}}}}}}"#
        ),
        format!(r#"E {{"k":"{key}","o":100,"s":100,"m":{NOW},"h":"100:0000000000000000"}}"#),
        format!(r#"D {{"more":{more}}}"#),
    ]
}

fn machine(id: &str, host: &str) -> RemoteMachine {
    let mut m = RemoteMachine::new("dev", host);
    m.id = id.into();
    m
}

fn engine(
    dir: &std::path::Path,
    config: Config,
    transport: Option<Arc<dyn Transport>>,
) -> (Engine, Receiver<Msg>) {
    let opts = EngineOptions {
        paths: Paths::at(dir.join("data")),
        env: Env::for_test(dir).with_var("CODENOTCH_NO_SPAWN", "1"),
        http: Arc::new(FakeHttp::new()),
        system: Arc::new(NoopSystem),
        secrets: Arc::new(MemorySecrets::new()),
        toast: None,
        providers: Some(Arc::new(Vec::new())),
        clock: Some(Arc::new(|| NOW)),
        hook_exe: None,
        storage_error: None,
        tuning: Tuning {
            activity: false,
            analytics_delay: None,
            remote_after_local: Duration::ZERO,
            remote_more_pause: Duration::ZERO,
            remote_every: Duration::from_secs(3600),
            remote_backoff: [Duration::from_secs(3600); 3],
            ..Tuning::default()
        },
        update: crate::UpdateOptions::default(),
        remote_transport: transport,
    };
    let (sink, _events) = EventSink::channel();
    let (tx, rx) = std::sync::mpsc::channel();
    let (commands, _commands_rx) = std::sync::mpsc::channel();
    let e = Engine::new(config, opts, sink, tx, commands, Arc::new(Mutex::new(None)));
    (e, rx)
}

/// Feed messages to the engine until a remote round reported (analytics results included).
fn next_round(e: &mut Engine, rx: &Receiver<Msg>) {
    loop {
        let msg = rx.recv_timeout(Duration::from_secs(20)).expect("a message");
        let remote = matches!(msg, Msg::Remote { .. });
        e.handle(msg);
        if remote {
            return;
        }
    }
}

/// Let any analytics run finish.
fn settle(e: &mut Engine, rx: &Receiver<Msg>) {
    while e.analytics_running {
        let msg = rx.recv_timeout(Duration::from_secs(20)).expect("a message");
        e.handle(msg);
    }
}

fn status(e: &Engine, id: &str) -> codenotch_core::RemoteStatus {
    e.remote
        .statuses(&e.snap.config)
        .into_iter()
        .find(|s| s.id == id)
        .expect("status")
}

#[test]
fn rounds_wait_for_local_figures_continue_while_more_and_merge_new_data() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    fake.push(file_answer("a", 70, true), Some(0), "");
    fake.push(file_answer("b", 30, false), Some(0), "");
    let mut config = Config::default();
    config.settings.remote_machines = vec![machine("m-a", "dev@box")];
    let (mut e, rx) = engine(dir.path(), config, Some(fake.clone()));
    assert_eq!(status(&e, "m-a").state, RemoteState::Never);

    // Nothing before the first local analytics run.
    e.tick();
    assert_eq!(fake.calls(), 0);
    e.command(Command::RefreshAnalytics);
    assert!(e.analytics_running);
    settle(&mut e, &rx);
    // First local figures in: the first read starts (after `remote_after_local` = 0).
    e.tick();
    assert!(e.remote.running("m-a"));
    assert_eq!(
        status(&e, "m-a").state,
        RemoteState::Reading { more: false }
    );
    next_round(&mut e, &rx);
    assert_eq!(fake.calls(), 1);
    assert_eq!(status(&e, "m-a").state, RemoteState::Reading { more: true });
    assert!(e.analytics_running, "new data: merged at once");
    settle(&mut e, &rx);
    let merged = e.snap.analytics.as_ref().unwrap();
    assert_eq!(merged.total_tokens.output, 70);

    // More: the next round follows (pause 0).
    e.tick();
    next_round(&mut e, &rx);
    assert_eq!(fake.calls(), 2);
    let s = status(&e, "m-a");
    assert_eq!(s.state, RemoteState::Ok);
    assert_eq!(s.sessions, 2);
    assert!(s.last_ok_at.is_some());
    assert_eq!(s.error, None);
    settle(&mut e, &rx);
    assert_eq!(e.snap.analytics.as_ref().unwrap().total_tokens.output, 100);
    assert!(dir
        .path()
        .join("data")
        .join("analytics-remote-m-a.json")
        .exists());
    assert_eq!(*fake.hosts.lock().unwrap(), ["dev@box", "dev@box"]);

    // Not due again for an hour; RefreshAnalytics reads now.
    e.tick();
    assert_eq!(fake.calls(), 2);
    e.command(Command::RefreshAnalytics);
    e.tick();
    next_round(&mut e, &rx);
    assert_eq!(fake.calls(), 3);
    settle(&mut e, &rx);

    // A failure backs off and keeps the figures.
    fake.push(
        vec![],
        Some(255),
        "dev@box: Permission denied (publickey).\r\n",
    );
    e.command(Command::RefreshAnalytics);
    e.tick();
    next_round(&mut e, &rx);
    let s = status(&e, "m-a");
    assert_eq!(
        (s.state, s.error),
        (RemoteState::Failed, Some(RemoteErrorKind::AuthFailed))
    );
    assert_eq!(s.sessions, 2);
    settle(&mut e, &rx);
    assert_eq!(e.snap.analytics.as_ref().unwrap().total_tokens.output, 100);
    e.tick();
    assert_eq!(fake.calls(), 4, "backing off");

    // Disabled: no read, figures hidden, file kept.
    let mut config = e.snap.config.clone();
    config.settings.remote_machines[0].enabled = false;
    e.command(Command::SaveConfig(Box::new(config)));
    assert!(e.analytics_running, "merged machines changed");
    settle(&mut e, &rx);
    assert_eq!(e.snap.analytics.as_ref().unwrap().total_tokens.output, 0);
    e.command(Command::RefreshAnalytics);
    e.tick();
    settle(&mut e, &rx);
    assert_eq!(fake.calls(), 4);
    assert_eq!(status(&e, "m-a").state, RemoteState::Never);
    assert!(dir
        .path()
        .join("data")
        .join("analytics-remote-m-a.json")
        .exists());

    // Re-enabled: read at once.
    let mut config = e.snap.config.clone();
    config.settings.remote_machines[0].enabled = true;
    e.command(Command::SaveConfig(Box::new(config)));
    e.tick();
    next_round(&mut e, &rx);
    assert_eq!(fake.calls(), 5);
    settle(&mut e, &rx);
    assert_eq!(e.snap.analytics.as_ref().unwrap().total_tokens.output, 100);

    // Removed through the explicit command: config and file gone.
    e.command(Command::RemoveRemoteMachine("m-a".into()));
    assert!(e.snap.config.settings.remote_machines.is_empty());
    assert!(!dir
        .path()
        .join("data")
        .join("analytics-remote-m-a.json")
        .exists());
    assert!(e.remote.statuses(&e.snap.config).is_empty());
    settle(&mut e, &rx);
    assert_eq!(e.snap.analytics.as_ref().unwrap().total_tokens.output, 0);
    let saved = Config::load(&dir.path().join("data").join("config.gpui.json")).unwrap();
    assert!(saved.settings.remote_machines.is_empty());
}

#[test]
fn dropping_a_machine_from_a_saved_config_keeps_its_file() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    fake.push(file_answer("a", 5, false), Some(0), "");
    let mut config = Config::default();
    config.settings.remote_machines = vec![machine("m-a", "dev@box")];
    let (mut e, rx) = engine(dir.path(), config, Some(fake.clone()));
    e.command(Command::RefreshAnalytics);
    settle(&mut e, &rx);
    e.tick();
    next_round(&mut e, &rx);
    settle(&mut e, &rx);
    let mut config = e.snap.config.clone();
    config.settings.remote_machines.clear();
    e.command(Command::SaveConfig(Box::new(config)));
    settle(&mut e, &rx);
    assert!(dir
        .path()
        .join("data")
        .join("analytics-remote-m-a.json")
        .exists());
    assert!(e.remote.statuses(&e.snap.config).is_empty());
}

#[test]
fn no_spawn_with_the_real_transport_never_starts_a_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.settings.remote_machines = vec![machine("m-a", "dev@box")];
    let (mut e, rx) = engine(dir.path(), config, None);
    let s = status(&e, "m-a");
    assert_eq!(
        (s.state, s.error),
        (RemoteState::Failed, Some(RemoteErrorKind::SpawnDisabled))
    );
    e.command(Command::RefreshAnalytics);
    settle(&mut e, &rx);
    e.tick();
    assert!(!e.remote.running("m-a"));
    e.command(Command::TestRemoteMachine {
        ssh_host: "dev@box".into(),
    });
    assert_eq!(
        e.snap.remote_test.as_ref().map(|t| t.state.clone()),
        Some(RemoteTestState::Failed {
            error: RemoteErrorKind::SpawnDisabled
        })
    );
}

#[test]
fn connection_test_reports_without_saving_anything() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    fake.push(
        vec![
            HELLO.into(),
            r#"T {"claude":554,"codex":654,"zst":29}"#.into(),
            r#"D {"more":false}"#.into(),
        ],
        Some(0),
        "",
    );
    let (mut e, rx) = engine(dir.path(), Config::default(), Some(fake.clone()));
    e.command(Command::TestRemoteMachine {
        ssh_host: "-oProxyCommand=calc".into(),
    });
    assert_eq!(
        e.snap.remote_test.as_ref().map(|t| t.state.clone()),
        Some(RemoteTestState::Failed {
            error: RemoteErrorKind::InvalidHost
        })
    );
    assert_eq!(fake.calls(), 0);
    e.command(Command::TestRemoteMachine {
        ssh_host: "dev@box".into(),
    });
    assert_eq!(
        e.snap.remote_test.as_ref().map(|t| t.state.clone()),
        Some(RemoteTestState::Testing)
    );
    loop {
        let msg = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        let done = matches!(msg, Msg::RemoteTest { .. });
        e.handle(msg);
        if done {
            break;
        }
    }
    let t = e.snap.remote_test.clone().unwrap();
    assert_eq!(t.ssh_host, "dev@box");
    match t.state {
        RemoteTestState::Done { report } => {
            assert_eq!(
                (
                    report.python.as_str(),
                    report.claude_files,
                    report.codex_files,
                    report.zst_files
                ),
                ("3.14.4", 554, 654, 29)
            );
            assert!(report.zst_supported);
        }
        other => panic!("{other:?}"),
    }
    assert!(e.snap.config.settings.remote_machines.is_empty());
    let data = dir.path().join("data");
    let written: Vec<String> = std::fs::read_dir(&data)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        written
            .iter()
            .all(|n| !n.starts_with("analytics-remote") && n != "config.gpui.json"),
        "{written:?}"
    );
}

#[test]
fn invalid_remote_ids_are_refused_and_plan_machines_follow_same_plans() {
    let mut config = Config::default();
    let mut a = machine("m-a", "a");
    let mut b = machine("m-b", "b");
    b.same_plans = false;
    let mut c = machine("m-c", "c");
    c.enabled = false;
    config.settings.remote_machines = vec![a.clone(), b.clone(), c];
    assert_eq!(remote::plan_machines(&config), ["", "m-a"]);
    assert_eq!(
        remote::merge_key(&config),
        [("m-a".to_string(), true), ("m-b".to_string(), false)]
    );
    assert!(validate(&config).is_ok());
    a.id = "../evil".into();
    config.settings.remote_machines = vec![a];
    assert!(validate(&config).is_err());
    b.id = "m-a".into();
    config.settings.remote_machines = vec![machine("m-a", "x"), b];
    assert!(validate(&config).is_err());
}
