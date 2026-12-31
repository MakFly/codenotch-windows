# Technical Design - System monitor

- **Slug:** system-monitor
- **Date:** 2026-12-31
- **Status:** Approved (2026-12-31)
- **Spec:** [spec.md](spec.md)

## Impact analysis

| Area | Files / modules | Change |
|------|-----------------|--------|
| Model | `crates/core/src/monitor.rs` | New: types, `MonitorSource` trait, grouping, agent trees, demo source |
| Win32 | `crates/platform/src/monitor/` (`mod`, `processes`, `counters`, `network`, `end`) | New: sampling and ending processes |
| Win32 | `crates/platform/Cargo.toml` | More `windows-sys` features; no new dependency |
| Page | `crates/ui-settings/src/pages_system.rs`, `system.rs` | New: page body, and its pure state (history, sort, search) |
| Page | `crates/ui-settings/src/{lib,view,pages,i18n}.rs` | `Page::System` in `NAV`, sampling task, end-process dialog, French |
| Drawing | `crates/ui-kit/src/sparkline.rs`, one Lucide icon | New: small 60-point graph. `ring.rs` is reused for gauges |
| App | `crates/app/src/{main,gui}.rs` | Injects the real or demo source; `--settings-page=system` |
| Docs | `README.md`, `CHANGELOG.md`, `THIRD_PARTY_NOTICES.md` | Feature, privacy note, RustWTM credit |

Not touched: `engine`, `teams`, `notify`, `activity`, `ui-notch`, and the saved configuration (no new
setting).

## Proposed solution

### Overview

The page samples the PC directly, through a trait implemented in `platform`. Nothing goes through
the engine, so process names never enter `Snapshot`, `Command`, `Event`, the state file or Teams
sync: AC-5.3 holds by construction.

One GPUI task, owned by `SettingsView`, drives sampling: it runs `sample()` on a background thread,
updates the page, waits one second and repeats. Leaving the page or closing the window drops the
task, which ends sampling. While the window is minimised, the task skips the sample.

### Architecture

```mermaid
flowchart LR
    app["app: gui.rs"] -->|"injects source"| page["ui-settings: pages_system.rs"]
    page -->|"open, sample, end"| trait["core: MonitorSource"]
    trait --> real["platform: monitor"]
    trait --> demo["core: DemoMonitor"]
    page -->|"group, agent trees"| model["core: monitor.rs"]
    page --> spark["ui-kit: sparkline.rs"]
    page --> ring["ui-kit: ring.rs"]
    real --> win[("Windows: NT, PDH, IP Helper")]
    engine["engine"] -.->|"no link"| page

    classDef new fill:#d4f8d4,stroke:#2e7d32,color:#000
    class page,trait,real,demo,model,spark new
```

### Components

- **`core::monitor`** - pure and unit tested: groups processes, builds agent trees, sums resources.
- **`platform::monitor::processes`** - one `NtQuerySystemInformation` call lists every process with
  CPU time and private memory, including those of other users, without opening them. A process is
  opened once, when first seen, to read its path.
- **`platform::monitor::counters`** - PDH counters for GPU engines and physical disks, the source
  Task Manager uses. Opened after the first process sample, because Windows can take seconds to
  list them; their cards show a placeholder until then.
- **`platform::monitor::network`** - bytes per hardware network adapter (`GetIfTable2`) and listening
  TCP ports for IPv4 and IPv6 (`GetExtendedTcpTable`).
- **`platform::monitor::end`** - ends processes (see below).
- **`ui-settings::pages_system`** - cards, AI agents, busiest apps (15 first, then "Show all") and
  ports.

### Recognising programs

**Apps are grouped by full path**, by name only when the path cannot be read. Checked on the
development PC: the Claude desktop app and Claude Code both run as `claude.exe`, the first starting
the second. Grouping by name would end both.

**Agents** are matched by file name: `claude.exe`, `codex.exe`, `opencode.exe`, `grok.exe`,
`Cursor.exe`. A `claude.exe` under `WindowsApps` or `AnthropicClaude` is the desktop app, not an
agent. Each process belongs to its nearest agent ancestor. A parent counts only if it started
before its child, since Windows reuses PIDs.

**Limit:** an agent that runs as a script inside `node.exe` appears as Node.js under apps, not as an
agent. Telling them apart needs the command line, which the spec rules out because it can hold
secrets.

### Data model

In memory only, nothing saved:

```rust
pub struct ProcessKey { pub pid: u32, pub started: i64 }      // survives PID reuse
pub struct Process { key, parent_pid, name, path: Option<PathBuf>, cpu: Option<f32>, memory: u64 }
pub struct Sample { at, cpu, memory, gpu, disk, network, processes, listeners }
pub enum Reading<T> { Pending, Unavailable, Value(T) }        // AC-1.2, AC-1.3
```

### API / interfaces

```rust
pub trait MonitorSource: Send + Sync {
    fn open(&self) -> Box<dyn MonitorSession>;
    fn end(&self, targets: &[ProcessKey]) -> Vec<(ProcessKey, EndOutcome)>;
}
pub trait MonitorSession: Send {
    fn sample(&mut self) -> Result<Sample>;
}
pub enum EndOutcome { Ended, AlreadyGone, AccessDenied, Critical, Failed(u32) }
```

### Main flows

```mermaid
sequenceDiagram
    actor User
    participant View as SettingsView
    participant Src as MonitorSource
    participant Win as Windows

    User->>View: opens System
    View->>Src: open()
    loop every second, while the page is visible
        View->>Src: sample() on a background thread
        Src->>Win: processes, counters, ports
        Win-->>View: Sample
    end
    User->>View: End, then confirms
    View->>Src: end(processes listed in the dialog)
    Src->>Win: open, check start time and critical flag
    alt same process, not critical
        Src->>Win: TerminateProcess
        View-->>User: success toast
    else refused
        View-->>User: error toast with the reason
    end
    User->>View: leaves the page
    View->>View: drops the task, sampling stops
```

Ending a process, in order:

1. The dialog freezes the list of `ProcessKey` it names. A process started later is not ended.
2. The process is opened, then its start time is compared through that same handle, so the PID
   cannot be reused in between.
3. `IsProcessCritical` refuses anything Windows cannot live without. "End" is also hidden for core
   Windows processes and for CodeNotch itself.
4. Child processes are left running, as with Task Manager's "End task" on a single process.

## Alternatives considered

| Option | Why rejected |
|--------|--------------|
| Depend on RustWTM's `wtm-sys` and `wtm-core` | Not made to be used as libraries, pull in the `windows` crate broadly, and carry far more than needed |
| The `sysinfo` crate | A new dependency that covers neither ports nor GPU, so the Win32 code would still be needed |
| Sampling in the engine, results in `Snapshot` | Process names would reach code that saves and syncs; sampling would outlive the page |
| A separate window | Duplicates the title bar, theme and toasts for one page |

## Risks and mitigations

| Risk | Impact | Mitigation |
|------|--------|------------|
| Ending the wrong process loses work | High | Confirmation, frozen list, start-time check, grouping by path, critical processes refused |
| `NtQuerySystemInformation`'s layout is only partly documented | Medium | Stable for years and used by RustWTM; sizes and bounds checked; a test finds the test process in it |
| GPU counters are numerous (631 on the development PC) | Medium | Buffer reused; cost measured in the first task. If it breaks the 1 % budget, GPU refreshes every 2 s, after telling you |
| CPU figure differs slightly from Task Manager | Low | Time-based, whereas Windows 11 also weighs clock speed; stated in the README |
| Redrawing the settings window each second | Low | Only while the page is visible; at most 15 app rows by default |

Code adapted from RustWTM keeps its MIT notice (Copyright (c) 2026 Ersin KOÇ) in
`THIRD_PARTY_NOTICES.md`.

## Test strategy

- **Unit (`core`, `ui-settings`):** grouping by path, agent trees, nested agents, reused parent PID,
  placeholders, history length, sort and search, French strings.
- **Integration (`platform`):** the test process appears in the sample; a listener opened by the test
  is found with its PID; a child process started by the test is ended; the same PID with another start
  time is refused; a critical process is refused by the check, without trying to end it.
- **Cost:** `cargo run --release --example monitor_cost -p codenotch-platform` measures the sampler's
  CPU use over a minute.
- **Manual:** the page in both themes and languages, with your agreement before anything is launched
  or captured on your desktop.
