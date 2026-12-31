//! What the system monitor costs: samples once per second (as the System page does) and prints
//! this process's own CPU use as a share of the whole PC, from the sampler's own figures.
//! Prints numbers only, never process names, paths or ports.
//!
//! `cargo run --release --example monitor_cost -p codenotch-platform -- --secs 60`

use codenotch_core::monitor::{agent_trees, group_apps, MonitorSession, Reading};
use codenotch_platform::monitor::{Timings, WinSession};
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let mut secs: u64 = 60;
    while let Some(a) = args.next() {
        if a == "--secs" {
            secs = args.next().and_then(|v| v.parse().ok()).unwrap_or(secs);
        } else if let Some(v) = a.strip_prefix("--secs=") {
            secs = v.parse().unwrap_or(secs);
        }
    }
    let own = std::process::id();
    let mut session = WinSession::new();
    let mut own_cpu = Vec::new();
    let mut worst = Duration::ZERO;
    let mut worst_parts = Timings::default();
    let mut sum = Timings::default();
    let mut samples = 0u32;
    let mut first_gpu_at = None;
    let mut last = None;
    let start = Instant::now();
    for i in 0..secs.max(2) {
        let tick = Instant::now();
        let sample = match session.sample() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("sample failed: {e}");
                return;
            }
        };
        let took = tick.elapsed();
        let t = session.timings();
        samples += 1;
        sum.processes += t.processes;
        sum.counters += t.counters;
        sum.network += t.network;
        sum.ports += t.ports;
        if took > worst {
            worst = took;
            worst_parts = t;
        }
        if first_gpu_at.is_none() && !sample.gpu.is_pending() {
            first_gpu_at = Some(i);
        }
        if let Some(cpu) = sample.process_by_pid(own).and_then(|p| p.cpu) {
            own_cpu.push(cpu);
        }
        last = Some(sample);
        if let Some(rest) = Duration::from_secs(1).checked_sub(tick.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    let elapsed = start.elapsed().as_secs_f64();
    let avg = |d: Duration| d.as_secs_f64() * 1000.0 / f64::from(samples.max(1));
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let own_avg = own_cpu.iter().sum::<f32>() / own_cpu.len().max(1) as f32;
    let own_max = own_cpu.iter().copied().fold(0.0f32, f32::max);
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    println!("samples: {samples} over {elapsed:.1} s, logical processors: {cores}");
    println!("own CPU (% of whole PC): avg {own_avg:.3}, max {own_max:.3}");
    println!(
        "sample duration (ms): worst {:.1} [processes {:.1}, gpu+disk {:.1}, network {:.1}, ports {:.1}]",
        ms(worst),
        ms(worst_parts.processes),
        ms(worst_parts.counters),
        ms(worst_parts.network),
        ms(worst_parts.ports)
    );
    println!(
        "average per part (ms): processes {:.2}, gpu+disk {:.2}, network {:.2}, ports {:.2}",
        avg(sum.processes),
        avg(sum.counters),
        avg(sum.network),
        avg(sum.ports)
    );
    if let Some(s) = last {
        let own_mem = s.process_by_pid(own).map_or(0, |p| p.memory);
        let fmt = |r: &Reading<f32>| match r {
            Reading::Value(v) => format!("{v:.1}"),
            Reading::Pending => "pending".into(),
            Reading::Unavailable => "n/a".into(),
        };
        let groups = group_apps(&s.processes, own);
        let claude_groups = groups
            .iter()
            .filter(|g| g.name.eq_ignore_ascii_case("claude.exe"))
            .count();
        println!(
            "processes: {}, app groups: {}, agent rows: {}, claude.exe groups: {}, listeners: {}",
            s.processes.len(),
            groups.len(),
            agent_trees(&s.processes).len(),
            claude_groups,
            s.listeners
                .value()
                .map_or("n/a".to_string(), |l| l.len().to_string())
        );
        println!(
            "own memory (private working set): {:.1} MiB",
            own_mem as f64 / 1048576.0
        );
        let mem = s.memory.value().map_or(0.0, |m| m.percent());
        let disk = s.disk.map(|d| d.busy);
        println!(
            "last: cpu {} %, memory {mem:.1} %, gpu {} %, disk {} %, network {}",
            fmt(&s.cpu),
            fmt(&s.gpu.clone().map(|g| g.percent)),
            fmt(&disk),
            match s.network {
                Reading::Value(n) => format!("{} B/s in, {} B/s out", n.received, n.sent),
                Reading::Pending => "pending".into(),
                Reading::Unavailable => "n/a".into(),
            }
        );
        println!(
            "gpu/disk first non-pending at sample: {}",
            first_gpu_at.map_or("never".into(), |i| i.to_string())
        );
    }
}
