//! Remote machines (Analytics over SSH, see `codenotch_analytics::remote`).
//!
//! The engine thread keeps the schedule and the published status; each read runs on its own
//! short-lived thread (`codenotch-remote`), at most one per machine, never under the analytics
//! run lock and never delaying the local figures. A round reads up to its time budget, folds
//! what it got into `analytics-remote-<id>.json` and reports back; when it brought something
//! new, an analytics run merges the caches of the enabled machines.
//!
//! Schedule per enabled machine: shortly after the first local analytics run
//! ([`Tuning::remote_after_local`]), then every [`Tuning::remote_every`], at once on
//! `Command::RefreshAnalytics`, and again after [`Tuning::remote_more_pause`] while the
//! server says there is more; after failures, back off ([`Tuning::remote_backoff`]). Adding,
//! enabling or changing a machine reads it at once; disabling or dropping it stops a running
//! read (its file stays); `Command::RemoveRemoteMachine` also deletes the file.
//! `CODENOTCH_NO_SPAWN=1` (with the real ssh transport): nothing runs, the status says why.
//!
//! Logs carry the machine id, never the host or a path; ssh's stderr only as a bounded debug
//! line.

use super::{AnalyticsWhy, Engine, Msg};
use crate::Tuning;
use codenotch_analytics::remote::{self, RemoteCache, RoundOptions, Transport};
use codenotch_core::model::Command;
use codenotch_core::{
    Config, Paths, RemoteErrorKind, RemoteMachine, RemoteState, RemoteStatus, RemoteTest,
    RemoteTestReport, RemoteTestState,
};
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Longest wait for running reads at shutdown (their ssh is killed at once).
const STOP_WAIT: Duration = Duration::from_secs(2);

/// What a round thread reports.
#[derive(Debug, Clone, Default)]
pub(crate) struct RoundDone {
    pub(crate) new_data: bool,
    pub(crate) more: bool,
    pub(crate) error: Option<RemoteErrorKind>,
    pub(crate) sessions: u32,
    pub(crate) skipped_zst: u32,
    pub(crate) last_ok_at: Option<i64>,
}

/// One machine's schedule.
#[derive(Default)]
struct Machine {
    status: RemoteStatus,
    /// What the running / last round was started with: (host, enabled).
    host: String,
    /// Set while a round runs: its cancel flag and thread.
    running: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
    /// Bumped when the machine changes; a round report of an older generation is ignored.
    generation: u64,
    next_at: Option<Instant>,
    failures: u32,
}

/// Remote machines state on the engine thread.
pub(crate) struct Remote {
    /// (enabled id, same plans) last merged: a change starts an analytics run.
    pub(crate) merge_key: Vec<(String, bool)>,
    transport: Arc<dyn Transport>,
    /// The real ssh transport with `CODENOTCH_NO_SPAWN=1`: never run.
    spawn_disabled: bool,
    machines: BTreeMap<String, Machine>,
    /// The first local analytics run finished (the first reads wait for it).
    first_local_done: bool,
    /// Machines removed while their round ran: delete the file again when it reports.
    pending_delete: HashSet<String>,
    /// The connection test running: generation and cancel flag.
    test: Option<(u64, Arc<AtomicBool>)>,
    test_generation: u64,
    round: RoundOptions,
}

impl Remote {
    pub(crate) fn new(transport: Arc<dyn Transport>, spawn_disabled: bool) -> Self {
        Self {
            merge_key: Vec::new(),
            transport,
            spawn_disabled,
            machines: BTreeMap::new(),
            first_local_done: false,
            pending_delete: HashSet::new(),
            test: None,
            test_generation: 0,
            round: RoundOptions::default(),
        }
    }

    /// Statuses in config order (one per configured machine).
    pub(crate) fn statuses(&self, config: &Config) -> Vec<RemoteStatus> {
        config
            .settings
            .remote_machines
            .iter()
            .map(|m| {
                self.machines
                    .get(&m.id)
                    .map(|s| s.status.clone())
                    .unwrap_or_else(|| RemoteStatus {
                        id: m.id.clone(),
                        ..Default::default()
                    })
            })
            .collect()
    }

    /// A round is running for some machine.
    #[cfg(test)]
    pub(crate) fn running(&self, id: &str) -> bool {
        self.machines.get(id).is_some_and(|m| m.running.is_some())
    }
}

/// The analytics horizon: what the remote reads ask for (same as the local index).
fn horizon(config: &Config, now: i64) -> i64 {
    let days = codenotch_analytics::report::period_days(&config.settings);
    now - (i64::from(codenotch_core::analytics::fact_days(days)) + 1) * 86_400
}

/// The enabled machines of a config that can be read (safe, distinct ids).
fn enabled(config: &Config) -> Vec<&RemoteMachine> {
    let mut seen = HashSet::new();
    config
        .settings
        .remote_machines
        .iter()
        .filter(|m| m.enabled && codenotch_core::is_safe_remote_id(&m.id))
        .filter(|m| seen.insert(m.id.as_str()))
        .collect()
}

/// Ids whose usage counts in the plans (and the forecasts' profile): this PC and the enabled
/// machines set to the same plans.
pub(crate) fn plan_machines(config: &Config) -> Vec<String> {
    std::iter::once(String::new())
        .chain(
            enabled(config)
                .into_iter()
                .filter(|m| m.same_plans)
                .map(|m| m.id.clone()),
        )
        .collect()
}

/// What changes the merged figures: (enabled id, same plans) pairs.
pub(crate) fn merge_key(config: &Config) -> Vec<(String, bool)> {
    enabled(config)
        .into_iter()
        .map(|m| (m.id.clone(), m.same_plans))
        .collect()
}

/// One round of one machine (on its thread): load, read, prune, save.
#[allow(clippy::too_many_arguments)]
fn round_job(
    transport: &dyn Transport,
    paths: &Paths,
    id: &str,
    host: &str,
    since: i64,
    now: i64,
    options: &RoundOptions,
    cancel: &AtomicBool,
) -> RoundDone {
    let Some(path) = paths.remote_cache(id) else {
        return RoundDone {
            error: Some(RemoteErrorKind::InvalidHost),
            ..Default::default()
        };
    };
    let (mut cache, aside) = RemoteCache::load_for_update(&path, id, now);
    if aside.is_some() {
        log::warn!("remote {id}: unreadable cache file moved aside");
    }
    let round = remote::read_round(transport, host, &mut cache, since, options, cancel);
    let r = &round.report;
    match &round.error {
        None => {
            cache.last_ok_at = Some(codenotch_core::now_secs().max(now));
            log::info!(
                "remote {id}: {} file(s) read, {} KiB, {} ms{}",
                r.committed,
                r.bytes / 1024,
                r.elapsed_ms,
                if r.more { ", more to read" } else { "" }
            );
        }
        Some(e) => {
            log::warn!(
                "remote {id}: read failed ({}), {} file(s) kept",
                e.kind.id(),
                r.committed
            );
            log::debug!("remote {id}: {}", e.detail);
        }
    }
    cache.prune(since);
    if round.error.is_none() || r.committed > 0 || aside.is_some() {
        if let Err(e) = cache.save(&path) {
            log::warn!("remote {id}: cache not saved ({})", e.kind());
        }
    }
    RoundDone {
        new_data: r.new_data,
        more: round.error.is_none() && r.more,
        error: round.error.map(|e| e.kind),
        sessions: cache.sessions(),
        skipped_zst: cache.skipped_zst,
        last_ok_at: cache.last_ok_at,
    }
}

impl Engine {
    fn backoff(tuning: &Tuning, failures: u32) -> Duration {
        let i = (failures.max(1) as usize - 1).min(tuning.remote_backoff.len().saturating_sub(1));
        tuning
            .remote_backoff
            .get(i)
            .copied()
            .unwrap_or(Duration::from_secs(900))
    }

    /// Bring the machines in line with the config (on start and after every config change).
    pub(super) fn remote_sync_config(&mut self) {
        let config = self.snap.config.clone();
        let wanted: BTreeMap<String, &RemoteMachine> = enabled(&config)
            .into_iter()
            .map(|m| (m.id.clone(), m))
            .collect();
        let configured: HashSet<&str> = config
            .settings
            .remote_machines
            .iter()
            .map(|m| m.id.as_str())
            .collect();
        let spawn_disabled = self.remote.spawn_disabled;
        let now = Instant::now();
        // Gone from the config: stop; forget unless still configured (disabled).
        let ids: Vec<String> = self.remote.machines.keys().cloned().collect();
        for id in ids {
            if wanted.contains_key(&id) {
                continue;
            }
            if let Some(m) = self.remote.machines.get_mut(&id) {
                if let Some((cancel, _)) = &m.running {
                    cancel.store(true, Ordering::SeqCst);
                }
                m.generation += 1;
                m.next_at = None;
                m.failures = 0;
                m.status.state = RemoteState::Never;
                m.status.error = None;
            }
            if !configured.contains(id.as_str()) {
                // Keep a running entry until its thread reports (it may still save).
                let idle = self
                    .remote
                    .machines
                    .get(&id)
                    .is_some_and(|m| m.running.is_none());
                if idle {
                    self.remote.machines.remove(&id);
                }
            }
        }
        for (id, m) in wanted {
            let entry = self
                .remote
                .machines
                .entry(id.clone())
                .or_insert_with(|| Machine {
                    status: RemoteStatus {
                        id: id.clone(),
                        ..Default::default()
                    },
                    ..Default::default()
                });
            let changed = entry.host != m.ssh_host || entry.next_at.is_none();
            if spawn_disabled {
                entry.status.state = RemoteState::Failed;
                entry.status.error = Some(RemoteErrorKind::SpawnDisabled);
                entry.next_at = None;
                entry.host = m.ssh_host.clone();
                continue;
            }
            if entry.host != m.ssh_host {
                if let Some((cancel, _)) = &entry.running {
                    cancel.store(true, Ordering::SeqCst);
                }
                entry.generation += 1;
                entry.failures = 0;
            }
            entry.host = m.ssh_host.clone();
            // New, re-enabled or changed: read at once (the first reads of a session still
            // wait for the first local run, see `remote_tick`).
            if changed && entry.running.is_none() {
                entry.next_at = Some(now);
            }
        }
    }

    /// The first local analytics run finished: schedule the first reads.
    pub(super) fn remote_after_first_local(&mut self) {
        if self.remote.first_local_done {
            return;
        }
        self.remote.first_local_done = true;
        let at = Instant::now() + self.tuning.remote_after_local;
        for m in self.remote.machines.values_mut() {
            if m.next_at.is_some() {
                m.next_at = Some(at);
            }
        }
    }

    /// `RefreshAnalytics`: read every enabled machine now (those not already reading).
    pub(super) fn remote_refresh_all(&mut self) {
        let now = Instant::now();
        for m in self.remote.machines.values_mut() {
            if m.next_at.is_some() && m.running.is_none() {
                m.next_at = Some(now);
            }
        }
    }

    /// Start the rounds that are due.
    pub(super) fn remote_tick(&mut self, now_secs: i64) {
        if self.remote.spawn_disabled || !self.remote.first_local_done {
            return;
        }
        let now = Instant::now();
        let due: Vec<String> = self
            .remote
            .machines
            .iter()
            .filter(|(_, m)| m.running.is_none() && m.next_at.is_some_and(|at| now >= at))
            .map(|(id, _)| id.clone())
            .collect();
        if due.is_empty() {
            return;
        }
        let since = horizon(&self.snap.config, now_secs);
        for id in due {
            self.remote_start(&id, since, now_secs);
        }
    }

    fn remote_start(&mut self, id: &str, since: i64, now_secs: i64) {
        let transport = self.remote.transport.clone();
        let paths = self.opts.paths.clone();
        let options = self.remote.round;
        let tx = self.tx.clone();
        let Some(m) = self.remote.machines.get_mut(id) else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let generation = m.generation;
        let host = m.host.clone();
        let more = matches!(m.status.state, RemoteState::Reading { more: true });
        let job_id = id.to_string();
        let flag = cancel.clone();
        let spawned = std::thread::Builder::new()
            .name("codenotch-remote".into())
            .spawn(move || {
                let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    round_job(
                        &*transport,
                        &paths,
                        &job_id,
                        &host,
                        since,
                        now_secs,
                        &options,
                        &flag,
                    )
                }))
                .unwrap_or_else(|_| RoundDone {
                    error: Some(RemoteErrorKind::UnexpectedAnswer),
                    ..Default::default()
                });
                let _ = tx.send(Msg::Remote {
                    id: job_id,
                    generation,
                    done: Box::new(done),
                });
            });
        match spawned {
            Ok(handle) => {
                m.running = Some((cancel, handle));
                m.next_at = None;
                m.status.state = RemoteState::Reading { more };
            }
            Err(err) => {
                log::error!("cannot start a remote read: {err}");
                m.failures += 1;
                m.next_at = Some(Instant::now() + Self::backoff(&self.tuning, m.failures));
            }
        }
    }

    /// A round thread reported.
    pub(super) fn on_remote(&mut self, id: &str, generation: u64, done: RoundDone) {
        if self.remote.pending_delete.remove(id) {
            // Removed while it ran: the thread may have saved again.
            self.remote_delete_file(id);
        }
        let config = self.snap.config.clone();
        let still_enabled = enabled(&config).iter().any(|m| m.id == id);
        let Some(m) = self.remote.machines.get_mut(id) else {
            return;
        };
        m.running = None;
        let now = Instant::now();
        if !still_enabled {
            if !config.settings.remote_machines.iter().any(|r| r.id == id) {
                self.remote.machines.remove(id);
            }
            return;
        }
        if generation != m.generation {
            // Changed while it ran (other host): read again now with the new settings.
            m.next_at = Some(now);
            return;
        }
        m.status.sessions = done.sessions;
        m.status.skipped_zst = done.skipped_zst;
        m.status.last_ok_at = done.last_ok_at.or(m.status.last_ok_at);
        match done.error {
            None => {
                m.failures = 0;
                m.status.error = None;
                if done.more {
                    m.status.state = RemoteState::Reading { more: true };
                    m.next_at = Some(now + self.tuning.remote_more_pause);
                } else {
                    m.status.state = RemoteState::Ok;
                    m.next_at = Some(now + self.tuning.remote_every);
                }
            }
            Some(kind) => {
                m.failures += 1;
                m.status.state = RemoteState::Failed;
                m.status.error = Some(kind);
                m.next_at = Some(now + Self::backoff(&self.tuning, m.failures));
            }
        }
        if done.new_data {
            self.start_analytics(AnalyticsWhy::Remote);
        }
    }

    /// Statuses known from the caches the analytics run merged (before any round of this
    /// session: last success, sessions).
    pub(super) fn remote_from_report(&mut self, report: &codenotch_analytics::AnalyticsReport) {
        for c in &report.remote_caches {
            if let Some(m) = self.remote.machines.get_mut(&c.machine) {
                if m.status.last_ok_at.is_none() && m.status.state == RemoteState::Never {
                    m.status.last_ok_at = c.last_ok_at;
                    m.status.sessions = c.sessions;
                    m.status.skipped_zst = c.skipped_zst;
                    if c.last_ok_at.is_some() {
                        m.status.state = RemoteState::Ok;
                    }
                }
            }
        }
    }

    fn remote_delete_file(&self, id: &str) {
        if let Some(path) = self.opts.paths.remote_cache(id) {
            match std::fs::remove_file(&path) {
                Ok(()) => log::info!("remote {id}: cache file deleted"),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => log::warn!("remote {id}: cache file not deleted ({})", e.kind()),
            }
        }
    }

    pub(super) fn remote_command(&mut self, command: Command) {
        match command {
            Command::TestRemoteMachine { ssh_host } => self.remote_test(ssh_host),
            Command::RemoveRemoteMachine(id) => {
                let before = self.snap.config.settings.remote_machines.len();
                self.snap
                    .config
                    .settings
                    .remote_machines
                    .retain(|m| m.id != id);
                if let Some(m) = self.remote.machines.get(&id) {
                    if let Some((cancel, _)) = &m.running {
                        cancel.store(true, Ordering::SeqCst);
                        self.remote.pending_delete.insert(id.clone());
                    }
                }
                self.remote_delete_file(&id);
                if self.snap.config.settings.remote_machines.len() != before {
                    self.save_config();
                    self.config_changed();
                }
            }
            _ => {}
        }
    }

    fn remote_test(&mut self, ssh_host: String) {
        if let Some((_, cancel)) = self.remote.test.take() {
            cancel.store(true, Ordering::SeqCst);
        }
        self.remote.test_generation += 1;
        let generation = self.remote.test_generation;
        let fail = |error| RemoteTest {
            ssh_host: ssh_host.clone(),
            state: RemoteTestState::Failed { error },
        };
        if codenotch_core::validate_ssh_host(&ssh_host).is_err() {
            self.snap.remote_test = Some(fail(RemoteErrorKind::InvalidHost));
            return;
        }
        if self.remote.spawn_disabled {
            self.snap.remote_test = Some(fail(RemoteErrorKind::SpawnDisabled));
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let transport = self.remote.transport.clone();
        let tx = self.tx.clone();
        let host = ssh_host.clone();
        let spawned = std::thread::Builder::new()
            .name("codenotch-remote-test".into())
            .spawn(move || {
                let result = remote::test_machine(&*transport, &host, &flag).map_err(|e| {
                    log::debug!("remote test: {} ({})", e.kind.id(), e.detail);
                    e.kind
                });
                let _ = tx.send(Msg::RemoteTest {
                    generation,
                    result: Box::new(result),
                });
            });
        match spawned {
            Ok(_) => {
                self.remote.test = Some((generation, cancel));
                self.snap.remote_test = Some(RemoteTest {
                    ssh_host,
                    state: RemoteTestState::Testing,
                });
            }
            Err(err) => {
                log::error!("cannot start a remote test: {err}");
                self.snap.remote_test = Some(fail(RemoteErrorKind::UnexpectedAnswer));
            }
        }
    }

    pub(super) fn on_remote_test(
        &mut self,
        generation: u64,
        result: Result<RemoteTestReport, RemoteErrorKind>,
    ) {
        if self.remote.test.as_ref().map(|(g, _)| *g) != Some(generation) {
            return;
        }
        self.remote.test = None;
        if let Some(t) = self.snap.remote_test.as_mut() {
            t.state = match result {
                Ok(report) => RemoteTestState::Done { report },
                Err(error) => RemoteTestState::Failed { error },
            };
        }
    }

    /// App shutdown: kill every running read and test, wait a little for their threads.
    pub(super) fn remote_shutdown(&mut self) {
        if let Some((_, cancel)) = self.remote.test.take() {
            cancel.store(true, Ordering::SeqCst);
        }
        let mut handles = Vec::new();
        for m in self.remote.machines.values_mut() {
            if let Some((cancel, handle)) = m.running.take() {
                cancel.store(true, Ordering::SeqCst);
                handles.push(handle);
            }
        }
        let deadline = Instant::now() + STOP_WAIT;
        while handles.iter().any(|h| !h.is_finished()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
