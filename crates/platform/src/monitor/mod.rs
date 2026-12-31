//! The real [`MonitorSource`]: processes, CPU, memory, GPU, disk, network and listening ports of
//! this PC, and ending processes.
//!
//! | part | source | cost |
//! |---|---|---|
//! | processes, CPU, memory | one `NtQuerySystemInformation`; each new process opened once for its path | every sample |
//! | GPU, disk | PDH (`counters`), opened on a helper thread after the first sample | every sample |
//! | network | `GetIfTable2`, hardware adapters that are up | every sample |
//! | ports | `GetExtendedTcpTable`, IPv4 and IPv6 listeners | every sample |
//! | icons | `PrivateExtractIconsW` on the executable (`icons`), else a packaged app's logo from its `AppxManifest.xml` (`store_logo`); local drive paths only | once per program, on request |
//!
//! Nothing is written to disk or logged but API names and error codes. Command lines are never
//! read.

mod counters;
mod end;
mod icons;
mod network;
mod processes;
mod store_logo;

use codenotch_core::monitor::EndOutcome;
use codenotch_core::monitor::{
    downscale_icon, Disk, Gpu, IconPixels, MonitorSession, MonitorSource, ProcessKey, Reading,
    Sample,
};
use codenotch_core::Result;
use counters::Counters;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Samples this PC. Cheap to copy; each [`open`](MonitorSource::open) starts its own session.
#[derive(Debug, Clone, Copy, Default)]
pub struct WinMonitor;

impl MonitorSource for WinMonitor {
    fn open(&self) -> Box<dyn MonitorSession> {
        Box::new(WinSession::new())
    }

    fn end(&self, targets: &[ProcessKey]) -> Vec<(ProcessKey, EndOutcome)> {
        end::end(targets)
    }

    fn icon(&self, path: &Path, size: u32) -> Option<IconPixels> {
        let icon = icons::extract(path)?;
        Some(if icon.size == size {
            icon
        } else {
            downscale_icon(&icon, size)
        })
    }
}

/// How long the parts of the last sample took.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timings {
    /// Process list, paths, CPU and memory.
    pub processes: Duration,
    /// GPU and disk (PDH).
    pub counters: Duration,
    pub network: Duration,
    pub ports: Duration,
}

impl Timings {
    pub fn total(&self) -> Duration {
        self.processes + self.counters + self.network + self.ports
    }
}

enum CounterState {
    /// Not opened yet: opened after the first sample.
    NotStarted,
    Opening(Receiver<Option<Counters>>),
    Ready(Box<Counters>),
    Failed,
}

/// One sampling session. Dropping it closes the PDH query (or lets the helper thread close it).
pub struct WinSession {
    procs: processes::ProcessReader,
    counters: CounterState,
    net: network::NetReader,
    tcp_buf: Vec<u64>,
    timings: Timings,
    /// Read once: it does not change while the session runs.
    logical_processors: Option<u32>,
}

impl Default for WinSession {
    fn default() -> Self {
        Self::new()
    }
}

impl WinSession {
    pub fn new() -> Self {
        Self {
            procs: processes::ProcessReader::default(),
            counters: CounterState::NotStarted,
            net: network::NetReader::default(),
            tcp_buf: Vec::new(),
            timings: Timings::default(),
            logical_processors: std::thread::available_parallelism()
                .ok()
                .and_then(|n| u32::try_from(n.get()).ok()),
        }
    }

    /// Durations of the parts of the last [`sample`](MonitorSession::sample).
    pub fn timings(&self) -> Timings {
        self.timings
    }

    fn counters(&mut self) -> (Reading<Gpu>, Reading<Disk>) {
        if let CounterState::Opening(rx) = &self.counters {
            self.counters = match rx.try_recv() {
                Ok(Some(c)) => CounterState::Ready(Box::new(c)),
                Ok(None) | Err(TryRecvError::Disconnected) => CounterState::Failed,
                Err(TryRecvError::Empty) => return (Reading::Pending, Reading::Pending),
            };
        }
        match &mut self.counters {
            CounterState::Ready(c) => c.sample(),
            CounterState::Failed => (Reading::Unavailable, Reading::Unavailable),
            CounterState::NotStarted | CounterState::Opening(_) => {
                (Reading::Pending, Reading::Pending)
            }
        }
    }

    /// Start opening PDH on a helper thread. If the session is gone by then, the send fails and
    /// the counters are dropped (query closed) on that thread.
    fn start_counters(&mut self) {
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("monitor-pdh".into())
            .spawn(move || {
                let _ = tx.send(Counters::open());
            });
        self.counters = match spawned {
            Ok(_) => CounterState::Opening(rx),
            Err(_) => CounterState::Failed,
        };
    }
}

impl MonitorSession for WinSession {
    fn sample(&mut self) -> Result<Sample> {
        let t = Instant::now();
        let (processes, cpu) = self.procs.sample()?;
        let memory = processes::memory();
        self.timings.processes = t.elapsed();

        let t = Instant::now();
        let (gpu, disk) = self.counters();
        self.timings.counters = t.elapsed();

        let t = Instant::now();
        let network = self.net.sample();
        self.timings.network = t.elapsed();

        let t = Instant::now();
        let listeners = match network::listeners(&mut self.tcp_buf) {
            Some(l) => Reading::Value(l),
            None => Reading::Unavailable,
        };
        self.timings.ports = t.elapsed();

        if matches!(self.counters, CounterState::NotStarted) {
            self.start_counters();
        }
        Ok(Sample {
            at: codenotch_core::now_secs(),
            cpu,
            memory,
            gpu,
            disk,
            network,
            processes,
            logical_processors: self.logical_processors,
            listeners,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codenotch_core::monitor::Reach;

    #[test]
    fn monitor_samples_own_process_and_listener() {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        let mut session = WinMonitor.open();
        let first = session.sample().unwrap();
        assert!(first.cpu.is_pending(), "no false 0 on the first sample");
        assert!(first.gpu.is_pending() && first.disk.is_pending());
        assert!(first.network.is_pending() || first.network.is_unavailable());
        let me = first
            .process_by_pid(std::process::id())
            .expect("own process");
        assert!(me.memory > 0 && me.path.is_some() && me.cpu.is_none());
        let l = first
            .listeners
            .value()
            .expect("port table")
            .iter()
            .find(|l| l.port == port)
            .expect("own listener");
        assert_eq!((l.pid, l.reach), (std::process::id(), Reach::ThisPc));
        assert!(first.memory.value().is_some_and(|m| m.total > 0));
        assert!(first.logical_processors.is_some_and(|n| n >= 1));

        std::thread::sleep(Duration::from_millis(300));
        let second = session.sample().unwrap();
        assert!(second.cpu.value().is_some());
        let me = second.process_by_pid(std::process::id()).unwrap();
        assert!(me.cpu.is_some());
        drop(socket);
    }

    #[test]
    fn counters_arrive_later_and_session_drop_is_clean() {
        let mut session = WinSession::new();
        session.sample().unwrap();
        // Wait for the helper thread, then two samples apart for a rate.
        let deadline = Instant::now() + Duration::from_secs(30);
        while matches!(session.counters, CounterState::Opening(_)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
            let _ = session.counters();
        }
        std::thread::sleep(Duration::from_millis(700));
        let s = session.sample().unwrap();
        assert!(!s.gpu.is_pending() || matches!(session.counters, CounterState::Opening(_)));
        // A session dropped while the helper still opens PDH must not hang or leak a query.
        let mut quick = WinSession::new();
        quick.sample().unwrap();
        drop(quick);
    }
}
