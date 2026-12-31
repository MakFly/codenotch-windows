//! System monitor: what the PC is doing, per program and per AI agent.
//!
//! Plain data and pure logic, shared by the platform sampler (`codenotch-platform::monitor`), the
//! made-up [`DemoMonitor`] and the System page:
//!
//! * [`Sample`]: one reading of the whole PC, its processes and its listening TCP ports.
//! * [`group_apps`]: processes grouped by program, by **full path** (case-insensitive), by name only
//!   when the path cannot be read. The Claude desktop app and Claude Code both run as `claude.exe`
//!   and must stay apart.
//! * [`agent_trees`]: CPU and memory per AI agent, counting every process it started. Each process
//!   counts once, for its nearest agent ancestor.
//! * [`may_end`]: whether "End" may be offered for a process (never for core Windows processes or
//!   CodeNotch itself). This rule is only the first protection: the platform also refuses PID 0/4,
//!   its own process and critical processes when asked to end them.
//!
//! Nothing here is saved, logged or sent anywhere: process names, paths and ports stay in memory.

use crate::model::ProviderKind;
use crate::Result;
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------------------------

/// A value that may not be known yet (rates need two samples) or at all (missing counter).
/// Missing data is never shown as zero.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Reading<T> {
    /// Not known yet: shown as a placeholder.
    #[default]
    Pending,
    /// This PC does not offer it: shown as "Not available".
    Unavailable,
    Value(T),
}

impl<T> Reading<T> {
    pub fn value(&self) -> Option<&T> {
        match self {
            Reading::Value(v) => Some(v),
            _ => None,
        }
    }
    pub fn is_pending(&self) -> bool {
        matches!(self, Reading::Pending)
    }
    pub fn is_unavailable(&self) -> bool {
        matches!(self, Reading::Unavailable)
    }
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Reading<U> {
        match self {
            Reading::Pending => Reading::Pending,
            Reading::Unavailable => Reading::Unavailable,
            Reading::Value(v) => Reading::Value(f(v)),
        }
    }
}

/// One process, identified across PID reuse: `started` is its creation time as Windows reports
/// it (100 ns units since 1601). Compare it only for equality and order, never show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProcessKey {
    pub pid: u32,
    pub started: i64,
}

/// One running process.
#[derive(Debug, Clone, PartialEq)]
pub struct Process {
    pub key: ProcessKey,
    /// PID of the process that started it. It may have exited, or its PID may belong to a later
    /// process now: only trust it through [`agent_trees`].
    pub parent_pid: u32,
    /// Executable file name (`claude.exe`), or a kernel name (`System`, `Registry`).
    pub name: String,
    /// Full path of the executable; `None` when it cannot be read (protected, other user).
    pub path: Option<PathBuf>,
    /// Percent of the whole PC (0–100, all cores together). `None` until two samples saw it.
    pub cpu: Option<f32>,
    /// Private working set in bytes (Task Manager's "Memory" column).
    pub memory: u64,
}

/// Physical memory of the PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Memory {
    pub total: u64,
    pub used: u64,
}

impl Memory {
    /// Used share, 0–100.
    pub fn percent(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.used as f64 / self.total as f64 * 100.0).clamp(0.0, 100.0) as f32
        }
    }
}

/// Physical disks: the busiest disk's active time, and bytes per second over all disks.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Disk {
    /// Active time of the busiest disk, 0–100.
    pub busy: f32,
    pub read: u64,
    pub write: u64,
}

/// Hardware network adapters that are up, in bytes per second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Network {
    pub received: u64,
    pub sent: u64,
}

/// Kind of a GPU engine, from the `engtype_` part of its PDH instance name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GpuEngine {
    ThreeD,
    Compute,
    Copy,
    VideoDecode,
    VideoEncode,
    VideoProcessing,
    /// Any other kind, as Windows names it ("Security", "LegacyOverlay", "Video Codec").
    Other(String),
}

impl GpuEngine {
    /// `3D`, `VideoDecode`, `Compute_0`, `High Priority 3D`, … The `_N` index of an engine is
    /// not part of its kind.
    pub fn from_engtype(raw: &str) -> Self {
        let raw = raw.trim();
        let base = match raw.rsplit_once('_') {
            Some((head, tail))
                if !head.is_empty()
                    && !tail.is_empty()
                    && tail.bytes().all(|b| b.is_ascii_digit()) =>
            {
                head
            }
            _ => raw,
        };
        let key: String = base
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        match key.as_str() {
            "3d" | "highpriority3d" | "graphics" => GpuEngine::ThreeD,
            "compute" | "highprioritycompute" | "cuda" => GpuEngine::Compute,
            "copy" => GpuEngine::Copy,
            "videodecode" => GpuEngine::VideoDecode,
            "videoencode" => GpuEngine::VideoEncode,
            "videoprocessing" => GpuEngine::VideoProcessing,
            _ => GpuEngine::Other(base.replace('_', " ").trim().to_owned()),
        }
    }
}

/// The GPU as Task Manager shows it: the busiest engine's load, which kind of engine that is,
/// and the process that uses the GPU most.
#[derive(Debug, Clone, PartialEq)]
pub struct Gpu {
    /// Busiest engine, 0–100.
    pub percent: f32,
    pub engine: GpuEngine,
    /// The process using the GPU most: its PID and its load on its own busiest engine, 0–100.
    /// `None` when no process uses it.
    pub top: Option<(u32, f32)>,
}

/// Who can connect to a listening port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reach {
    /// Bound to a loopback address only: this PC only.
    ThisPc,
    /// Bound to a wildcard or network address: other machines may connect.
    Network,
}

/// A listening TCP port (IPv4 and IPv6 rows of the same port and process are merged).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listener {
    pub port: u16,
    /// The most exposed address it listens on (a wildcard or network address when there is one).
    pub address: IpAddr,
    pub pid: u32,
    pub reach: Reach,
}

/// One reading of the PC.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sample {
    /// Unix seconds.
    pub at: i64,
    /// Whole PC, 0–100.
    pub cpu: Reading<f32>,
    pub memory: Reading<Memory>,
    /// Busiest GPU engine (as Task Manager), its kind and the process using the GPU most.
    pub gpu: Reading<Gpu>,
    pub disk: Reading<Disk>,
    pub network: Reading<Network>,
    /// Every process but the idle one.
    pub processes: Vec<Process>,
    /// Logical processors this process may run on; `None` when unknown.
    pub logical_processors: Option<u32>,
    /// Listening TCP ports, sorted by port then PID. [`Reading::Unavailable`] when the port table
    /// cannot be read, so "no port" is only said when there is none.
    pub listeners: Reading<Vec<Listener>>,
}

impl Sample {
    pub fn process(&self, key: ProcessKey) -> Option<&Process> {
        self.processes.iter().find(|p| p.key == key)
    }
    /// The process now running under `pid` (owner of a listening port).
    pub fn process_by_pid(&self, pid: u32) -> Option<&Process> {
        self.processes.iter().find(|p| p.key.pid == pid)
    }
}

/// Result of ending one process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndOutcome {
    Ended,
    /// It had already exited, or its PID now belongs to another process (left alone).
    AlreadyGone,
    /// Windows refused (another user's or an elevated process, a protected process).
    AccessDenied,
    /// Windows cannot live without it, or that could not be ruled out.
    Critical,
    /// CodeNotch refuses: PID 0 or 4, CodeNotch itself, a core Windows process.
    Protected,
    /// Any other failure, with the Win32 error code.
    Failed(u32),
}

impl EndOutcome {
    pub fn is_ended(&self) -> bool {
        matches!(self, EndOutcome::Ended)
    }
}

/// A program's icon: `size` × `size` pixels, rows top to bottom, each pixel B, G, R, A with
/// **straight** (not premultiplied) alpha, as gpui's `RenderImage` takes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconPixels {
    pub size: u32,
    pub bgra: Vec<u8>,
}

impl IconPixels {
    /// A pixel's (b, g, r, a), or zeros outside.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y as usize) * (self.size as usize) + x as usize) * 4;
        match self.bgra.get(i..i + 4) {
            Some(p) => [p[0], p[1], p[2], p[3]],
            None => [0; 4],
        }
    }
}

/// For each target pixel along one axis, the source pixels it covers and their share of it
/// (the shares add up to 1).
fn axis_weights(src: usize, dst: usize) -> Vec<Vec<(usize, f32)>> {
    let scale = src as f32 / dst as f32;
    (0..dst)
        .map(|d| {
            let (x0, x1) = (d as f32 * scale, (d + 1) as f32 * scale);
            let mut covered = Vec::new();
            let mut i = x0.floor() as usize;
            while (i as f32) < x1 && i < src {
                let overlap = ((i + 1) as f32).min(x1) - (i as f32).max(x0);
                if overlap > 0.0 {
                    covered.push((i, overlap / scale));
                }
                i += 1;
            }
            covered
        })
        .collect()
}

/// `icon` resized to `size` × `size` by an area average on premultiplied alpha: each target
/// pixel is the mean of the source area it covers, so an opaque icon stays opaque and the colour
/// of a transparent pixel never bleeds into its neighbours. Straight alpha in and out.
pub fn downscale_icon(icon: &IconPixels, size: u32) -> IconPixels {
    let (s, d) = (icon.size as usize, size.max(1) as usize);
    let mut out = vec![0u8; d * d * 4];
    if s == 0 || icon.bgra.len() < s * s * 4 {
        return IconPixels {
            size: d as u32,
            bgra: out,
        };
    }
    let weights = axis_weights(s, d);
    for (dy, wy) in weights.iter().enumerate() {
        for (dx, wx) in weights.iter().enumerate() {
            // Premultiplied b, g, r, then alpha, all 0..1.
            let mut acc = [0f32; 4];
            for &(sy, fy) in wy {
                for &(sx, fx) in wx {
                    let w = fy * fx;
                    let i = (sy * s + sx) * 4;
                    let a = f32::from(icon.bgra[i + 3]) / 255.0;
                    for (c, v) in acc.iter_mut().take(3).enumerate() {
                        *v += w * a * f32::from(icon.bgra[i + c]) / 255.0;
                    }
                    acc[3] += w * a;
                }
            }
            let o = (dy * d + dx) * 4;
            let alpha = (acc[3] * 255.0).round().clamp(0.0, 255.0);
            if alpha > 0.0 {
                for c in 0..3 {
                    out[o + c] = (acc[c] / acc[3] * 255.0).round().clamp(0.0, 255.0) as u8;
                }
                out[o + 3] = alpha as u8;
            }
        }
    }
    IconPixels {
        size: d as u32,
        bgra: out,
    }
}

/// Where samples come from: the real PC (`codenotch-platform`) or [`DemoMonitor`].
pub trait MonitorSource: Send + Sync {
    /// Start sampling. The session holds the previous sample (for rates) and any open counters;
    /// dropping it stops everything.
    fn open(&self) -> Box<dyn MonitorSession>;
    /// End exactly these processes. A process whose PID now belongs to a later process is left
    /// alone ([`EndOutcome::AlreadyGone`]). Child processes are left running.
    fn end(&self, targets: &[ProcessKey]) -> Vec<(ProcessKey, EndOutcome)>;
    /// The icon of the program at `path`, `size` px square (see [`IconPixels`]); `None` when it
    /// has none or cannot be read. May take milliseconds: call it off the UI thread. Nothing is
    /// logged or kept.
    fn icon(&self, path: &Path, size: u32) -> Option<IconPixels> {
        let _ = (path, size);
        None
    }
}

/// An open sampling session. `sample` may block for tens of milliseconds: call it off the UI
/// thread, about once a second.
pub trait MonitorSession: Send {
    fn sample(&mut self) -> Result<Sample>;
}

// ---------------------------------------------------------------------------------------------
// Rules
// ---------------------------------------------------------------------------------------------

/// Core Windows processes and CodeNotch's own executables: "End" is never offered for them.
const PROTECTED_NAMES: &[&str] = &[
    "system",
    "system idle process",
    "secure system",
    "registry",
    "memory compression",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "lsaiso.exe",
    "svchost.exe",
    "dwm.exe",
    "fontdrvhost.exe",
    "codenotch.exe",
    "codenotch-hook.exe",
];

/// `name` (a file name, any case) is a core Windows process or CodeNotch.
pub fn is_protected_name(name: &str) -> bool {
    let name = name.trim();
    PROTECTED_NAMES.iter().any(|p| p.eq_ignore_ascii_case(name))
}

/// Whether "End" may be offered for `p`. `own_pid` is CodeNotch's process id
/// (`std::process::id()`).
pub fn may_end(p: &Process, own_pid: u32) -> bool {
    let pid = p.key.pid;
    if pid == 0 || pid == 4 || pid == own_pid || is_protected_name(&p.name) {
        return false;
    }
    // The file name of the path too, in case the kernel name differs.
    !p.path
        .as_deref()
        .and_then(Path::file_name)
        .is_some_and(|f| is_protected_name(&f.to_string_lossy()))
}

/// Executable file names of the AI agents, and their provider.
const AGENTS: &[(&str, ProviderKind)] = &[
    ("claude.exe", ProviderKind::Claude),
    ("codex.exe", ProviderKind::Codex),
    ("opencode.exe", ProviderKind::OpenCode),
    ("grok.exe", ProviderKind::Grok),
    ("cursor.exe", ProviderKind::Cursor),
];

/// The agent this process is, if any. A `claude.exe` is Claude Code only when its path is known
/// and is not the Claude desktop app's (under `WindowsApps` or `AnthropicClaude`).
pub fn agent_kind(p: &Process) -> Option<ProviderKind> {
    let name = p.name.trim();
    let (_, kind) = AGENTS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name))?;
    if *kind == ProviderKind::Claude {
        let path = p.path.as_deref()?;
        let desktop = path.components().any(|c| {
            let c = c.as_os_str().to_string_lossy();
            c.eq_ignore_ascii_case("WindowsApps") || c.eq_ignore_ascii_case("AnthropicClaude")
        });
        if desktop {
            return None;
        }
    }
    Some(kind.clone())
}

/// Product name of an agent row ("Claude Code" for Claude, else the provider's name).
pub fn agent_name(kind: &ProviderKind) -> &str {
    match kind {
        ProviderKind::Claude => "Claude Code",
        other => other.display_name(),
    }
}

// ---------------------------------------------------------------------------------------------
// Grouping by program
// ---------------------------------------------------------------------------------------------

/// What processes of one program share.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GroupKey {
    /// Lowercased full path.
    Path(String),
    /// Lowercased name, for processes whose path cannot be read.
    Name(String),
}

impl GroupKey {
    pub fn of(p: &Process) -> Self {
        match &p.path {
            Some(path) => GroupKey::Path(path.to_string_lossy().to_lowercase()),
            None => GroupKey::Name(p.name.trim().to_lowercase()),
        }
    }
}

/// The processes of one program.
#[derive(Debug, Clone, PartialEq)]
pub struct AppGroup {
    pub key: GroupKey,
    /// File name of the executable (of the first process).
    pub name: String,
    pub path: Option<PathBuf>,
    /// Sum over its processes, percent of the whole PC; `None` while none has a value.
    pub cpu: Option<f32>,
    pub memory: u64,
    /// Its processes, oldest first. Ending the group ends exactly these.
    pub processes: Vec<ProcessKey>,
    /// "End" may be offered: [`may_end`] holds for every process.
    pub can_end: bool,
}

/// Group processes by program (full path, else name), sorted by name then path.
pub fn group_apps(processes: &[Process], own_pid: u32) -> Vec<AppGroup> {
    let mut index: HashMap<GroupKey, usize> = HashMap::new();
    let mut groups: Vec<AppGroup> = Vec::new();
    for p in processes {
        let key = GroupKey::of(p);
        let i = *index.entry(key.clone()).or_insert_with(|| {
            groups.push(AppGroup {
                key,
                name: p.name.clone(),
                path: p.path.clone(),
                cpu: None,
                memory: 0,
                processes: Vec::new(),
                can_end: true,
            });
            groups.len() - 1
        });
        let g = &mut groups[i];
        g.cpu = add_cpu(g.cpu, p.cpu);
        g.memory = g.memory.saturating_add(p.memory);
        g.processes.push(p.key);
        g.can_end &= may_end(p, own_pid);
    }
    for g in &mut groups {
        g.processes.sort_by_key(|k| (k.started, k.pid));
    }
    groups.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.key.cmp(&b.key))
    });
    groups
}

fn add_cpu(total: Option<f32>, cpu: Option<f32>) -> Option<f32> {
    match (total, cpu) {
        (Some(a), Some(b)) => Some((a + b).min(100.0)),
        (a, b) => a.or(b),
    }
}

// ---------------------------------------------------------------------------------------------
// Agent trees
// ---------------------------------------------------------------------------------------------

/// One process of an agent row, in tree order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentMember {
    pub key: ProcessKey,
    /// 0 for an agent process the row starts from, 1 for its children, …
    pub depth: u16,
}

/// Everything one kind of agent is running, with the processes it started.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentTree {
    /// For the provider mark; [`agent_name`] gives the row title.
    pub provider: ProviderKind,
    /// Sum over [`members`](Self::members), percent of the whole PC; `None` while none has a value.
    pub cpu: Option<f32>,
    pub memory: u64,
    /// Depth-first, oldest root first.
    pub members: Vec<AgentMember>,
    /// Agent processes the row starts from (several terminals running Claude Code: several).
    pub instances: usize,
}

/// One row per running kind of agent, in the providers' usual order. Each process counts once,
/// for its nearest agent ancestor (itself when it is an agent). A parent link is trusted only if
/// the parent started no later than the child (Windows reuses PIDs); loops are ignored.
pub fn agent_trees(processes: &[Process]) -> Vec<AgentTree> {
    let n = processes.len();
    let mut by_pid: HashMap<u32, usize> = HashMap::with_capacity(n);
    for (i, p) in processes.iter().enumerate() {
        by_pid.entry(p.key.pid).or_insert(i);
    }
    let parent = |i: usize| -> Option<usize> {
        let p = &processes[i];
        let j = *by_pid.get(&p.parent_pid)?;
        (j != i && processes[j].key.started <= p.key.started).then_some(j)
    };
    let kinds: Vec<Option<ProviderKind>> = processes.iter().map(agent_kind).collect();

    // Nearest agent (index) of every process; resolved walks are cached.
    let mut owner: Vec<Option<Option<usize>>> = vec![None; n];
    let mut stamp: Vec<usize> = vec![0; n];
    let mut path: Vec<usize> = Vec::new();
    for start in 0..n {
        path.clear();
        let mut cur = Some(start);
        let mut found = None;
        while let Some(c) = cur {
            if let Some(known) = owner[c] {
                found = known;
                break;
            }
            if kinds[c].is_some() {
                found = Some(c);
                break;
            }
            if stamp[c] == start + 1 {
                break; // a loop: no agent
            }
            stamp[c] = start + 1;
            path.push(c);
            cur = parent(c);
        }
        if let Some(a) = found {
            if kinds[a].is_some() && owner[a].is_none() {
                owner[a] = Some(Some(a));
            }
        }
        for &c in &path {
            owner[c] = Some(found);
        }
    }

    // Rows per kind.
    let mut rows: Vec<(ProviderKind, Vec<usize>)> = Vec::new();
    for (i, own) in owner.iter().enumerate() {
        let Some(Some(a)) = *own else { continue };
        let Some(kind) = kinds[a].clone() else {
            continue;
        };
        match rows.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, members)) => members.push(i),
            None => rows.push((kind, vec![i])),
        }
    }
    let order = |k: &ProviderKind| {
        ProviderKind::CANONICAL_ORDER
            .iter()
            .position(|c| c == k)
            .unwrap_or(usize::MAX)
    };
    rows.sort_by_key(|(k, _)| order(k));

    rows.into_iter()
        .map(|(provider, members)| {
            let in_row: HashSet<usize> = members.iter().copied().collect();
            let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
            let mut roots = Vec::new();
            for &i in &members {
                match parent(i).filter(|p| in_row.contains(p)) {
                    Some(p) => children.entry(p).or_default().push(i),
                    None => roots.push(i),
                }
            }
            let by_age = |a: &usize, b: &usize| {
                let (ka, kb) = (processes[*a].key, processes[*b].key);
                (ka.started, ka.pid).cmp(&(kb.started, kb.pid))
            };
            roots.sort_by(by_age);
            for list in children.values_mut() {
                list.sort_by(by_age);
            }
            // Members on a loop have no root: they start a tree of their own, oldest first.
            let mut rest = members.clone();
            rest.sort_by(by_age);
            let mut tree = AgentTree {
                provider,
                cpu: None,
                memory: 0,
                members: Vec::with_capacity(members.len()),
                instances: 0,
            };
            let mut visited: HashSet<usize> = HashSet::with_capacity(members.len());
            for start in roots.into_iter().chain(rest) {
                if visited.contains(&start) {
                    continue;
                }
                tree.instances += 1;
                let mut stack = vec![(start, 0u16)];
                while let Some((i, depth)) = stack.pop() {
                    if !visited.insert(i) {
                        continue;
                    }
                    let p = &processes[i];
                    tree.cpu = add_cpu(tree.cpu, p.cpu);
                    tree.memory = tree.memory.saturating_add(p.memory);
                    tree.members.push(AgentMember { key: p.key, depth });
                    if let Some(list) = children.get(&i) {
                        stack.extend(list.iter().rev().map(|&c| (c, depth.saturating_add(1))));
                    }
                }
            }
            tree
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Demo source
// ---------------------------------------------------------------------------------------------

/// Made-up processes for `--demo` and screenshots. Values move a little between samples.
/// [`end`](MonitorSource::end) only removes demo rows: it never touches a real process.
#[derive(Debug, Clone, Default)]
pub struct DemoMonitor {
    ended: Arc<Mutex<HashSet<ProcessKey>>>,
}

impl DemoMonitor {
    pub fn new() -> Self {
        Self::default()
    }
}

/// (pid, parent pid, name, path, base CPU %, base memory MiB)
type DemoRow = (u32, u32, &'static str, Option<&'static str>, f32, u64);

const DESKTOP_CLAUDE: &str =
    r"C:\Program Files\WindowsApps\Claude_1.0.0.0_x64__0demo0000000\app\Claude.exe";
const CLAUDE_CODE: &str = r"C:\Users\demo\AppData\Roaming\Claude\claude-code\2.1.0\claude.exe";
const NODE: &str = r"C:\Program Files\nodejs\node.exe";
const CARGO: &str = r"C:\Users\demo\.cargo\bin\cargo.exe";
const RUSTC: &str = r"C:\Users\demo\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin\rustc.exe";
const SVCHOST: &str = r"C:\Windows\System32\svchost.exe";
const BROWSER: &str = r"C:\Program Files\Demo Browser\browser.exe";
const EDITOR: &str = r"C:\Users\demo\AppData\Local\Programs\Demo Editor\editor.exe";

const DEMO_ROWS: &[DemoRow] = &[
    (4, 0, "System", None, 0.3, 0),
    (148, 4, "Registry", None, 0.0, 9),
    (620, 4, "smss.exe", None, 0.0, 1),
    (912, 880, "csrss.exe", None, 0.1, 2),
    (1104, 1020, "services.exe", None, 0.0, 6),
    (1236, 1104, "svchost.exe", Some(SVCHOST), 0.2, 14),
    (1288, 1104, "svchost.exe", Some(SVCHOST), 0.1, 22),
    (1342, 1104, "svchost.exe", Some(SVCHOST), 0.0, 9),
    (2210, 1990, "dwm.exe", None, 1.1, 96),
    (
        3120,
        3080,
        "explorer.exe",
        Some(r"C:\Windows\explorer.exe"),
        0.4,
        142,
    ),
    // Claude desktop app, which starts Claude Code: two programs named claude.exe.
    (40100, 3120, "Claude.exe", Some(DESKTOP_CLAUDE), 0.6, 210),
    (40104, 40100, "Claude.exe", Some(DESKTOP_CLAUDE), 0.2, 96),
    (40120, 40100, "claude.exe", Some(CLAUDE_CODE), 1.8, 188),
    (40160, 40120, "node.exe", Some(NODE), 2.4, 132),
    (40180, 40120, "cargo.exe", Some(CARGO), 0.3, 18),
    (40184, 40180, "rustc.exe", Some(RUSTC), 9.5, 820),
    (40188, 40180, "rustc.exe", Some(RUSTC), 6.2, 540),
    // A second Claude Code in a terminal: same row.
    (
        41200,
        3120,
        "claude.exe",
        Some(r"C:\Users\demo\.local\bin\claude.exe"),
        0.7,
        150,
    ),
    // Codex, which started git: git counts for Codex.
    (
        42100,
        3120,
        "codex.exe",
        Some(r"C:\Users\demo\AppData\Local\Programs\codex\codex.exe"),
        1.2,
        64,
    ),
    (
        42110,
        42100,
        "git.exe",
        Some(r"C:\Program Files\Git\cmd\git.exe"),
        0.1,
        7,
    ),
    // A forgotten dev server on port 3000.
    (43000, 3120, "node.exe", Some(NODE), 0.5, 88),
    (44000, 3120, "browser.exe", Some(BROWSER), 3.1, 420),
    (44010, 44000, "browser.exe", Some(BROWSER), 1.4, 260),
    (44020, 44000, "browser.exe", Some(BROWSER), 0.8, 180),
    (44030, 44000, "browser.exe", Some(BROWSER), 0.2, 75),
    (45000, 3120, "editor.exe", Some(EDITOR), 1.6, 380),
    (45010, 45000, "editor.exe", Some(EDITOR), 0.6, 210),
    (
        46000,
        3120,
        "codenotch.exe",
        Some(r"C:\Users\demo\AppData\Local\Programs\CodeNotch\codenotch.exe"),
        0.2,
        70,
    ),
    (47000, 1288, "protected.exe", None, 0.0, 12),
];

/// (port, address, pid)
const DEMO_LISTENERS: &[(u16, [u8; 4], u32)] = &[
    (135, [0, 0, 0, 0], 1288),
    (445, [0, 0, 0, 0], 4),
    (3000, [0, 0, 0, 0], 43000),
    (5173, [127, 0, 0, 1], 40160),
    (8787, [127, 0, 0, 1], 42100),
];

/// A fixed made-up start time (100 ns since 1601), older for lower PIDs.
fn demo_started(pid: u32) -> i64 {
    134_000_000_000_000_000 + i64::from(pid) * 10_000
}

struct DemoSession {
    ended: Arc<Mutex<HashSet<ProcessKey>>>,
    tick: u64,
}

/// Small deterministic wobble in -1..1 for `(tick, salt)`.
fn wobble(tick: u64, salt: u64) -> f32 {
    let mut x = tick
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(salt.wrapping_mul(0xC2B2_AE3D_27D4_EB4F));
    x ^= x >> 29;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 32;
    (x % 2001) as f32 / 1000.0 - 1.0
}

impl MonitorSession for DemoSession {
    fn sample(&mut self) -> Result<Sample> {
        let ended = self.ended.lock().map(|e| e.clone()).unwrap_or_default();
        let first = self.tick == 0;
        let t = self.tick;
        self.tick += 1;
        const MIB: u64 = 1024 * 1024;
        let processes: Vec<Process> = DEMO_ROWS
            .iter()
            .map(|&(pid, parent_pid, name, path, cpu, mem)| {
                let key = ProcessKey {
                    pid,
                    started: demo_started(pid),
                };
                let w = wobble(t, u64::from(pid));
                Process {
                    key,
                    parent_pid,
                    name: name.to_owned(),
                    path: path.map(PathBuf::from),
                    cpu: (!first).then(|| (cpu * (1.0 + 0.35 * w)).max(0.0)),
                    memory: ((mem as f64) * (1.0 + 0.02 * f64::from(w))) as u64 * MIB,
                }
            })
            .filter(|p| !ended.contains(&p.key))
            .collect();
        let busy: f32 = processes.iter().filter_map(|p| p.cpu).sum();
        let total = 32 * 1024 * MIB;
        let used: u64 = processes.iter().map(|p| p.memory).sum::<u64>() + 6 * 1024 * MIB;
        let listeners: Vec<Listener> = DEMO_LISTENERS
            .iter()
            .filter(|(_, _, pid)| processes.iter().any(|p| p.key.pid == *pid))
            .map(|&(port, addr, pid)| {
                let address = IpAddr::from(addr);
                Listener {
                    port,
                    address,
                    pid,
                    reach: if address.is_loopback() {
                        Reach::ThisPc
                    } else {
                        Reach::Network
                    },
                }
            })
            .collect();
        let rate = |v: Reading<f32>| if first { Reading::Pending } else { v };
        Ok(Sample {
            at: crate::now_secs(),
            cpu: rate(Reading::Value((busy + 2.0).min(100.0))),
            memory: Reading::Value(Memory {
                total,
                used: used.min(total),
            }),
            gpu: if first {
                Reading::Pending
            } else {
                let percent = (12.0 + 6.0 * wobble(t, 1)).max(0.0);
                // The browser draws most of it, while it runs.
                let top = processes
                    .iter()
                    .any(|p| p.key.pid == 44000)
                    .then_some((44000, percent * 0.8));
                Reading::Value(Gpu {
                    percent,
                    engine: GpuEngine::ThreeD,
                    top,
                })
            },
            disk: if first {
                Reading::Pending
            } else {
                Reading::Value(Disk {
                    busy: (8.0 + 5.0 * wobble(t, 2)).max(0.0),
                    read: (2_400_000.0 * (1.0 + wobble(t, 3))) as u64,
                    write: (900_000.0 * (1.0 + wobble(t, 4))) as u64,
                })
            },
            network: if first {
                Reading::Pending
            } else {
                Reading::Value(Network {
                    received: (180_000.0 * (1.0 + 0.8 * wobble(t, 5))) as u64,
                    sent: (40_000.0 * (1.0 + 0.8 * wobble(t, 6))) as u64,
                })
            },
            processes,
            logical_processors: Some(16),
            listeners: Reading::Value(listeners),
        })
    }
}

/// A made-up icon for a demo program: a rounded square in a colour of its own (from its path),
/// with a lighter centre. `svchost.exe` and `git.exe` have none, so the fallback shows too.
fn demo_icon(path: &Path, size: u32) -> Option<IconPixels> {
    let key = path.to_string_lossy().to_lowercase();
    if key.ends_with("svchost.exe") || key.ends_with("git.exe") {
        return None;
    }
    let hash = key.bytes().fold(2_166_136_261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16_777_619)
    });
    let hue = (hash % 360) as f32;
    let rgb = |h: f32, s: f32, l: f32| -> [f32; 3] {
        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
        let (r, g, b) = match (h / 60.0) as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = l - c / 2.0;
        [r + m, g + m, b + m]
    };
    let (outer, inner) = (rgb(hue, 0.55, 0.48), rgb(hue, 0.55, 0.78));
    let n = size.max(1);
    let f = n as f32;
    let radius = f * 0.22;
    let mut bgra = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            // Distance outside the rounded square, for an antialiased edge.
            let qx = (px - f / 2.0).abs() - (f / 2.0 - radius);
            let qy = (py - f / 2.0).abs() - (f / 2.0 - radius);
            let outside = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius;
            let alpha = (0.5 - outside).clamp(0.0, 1.0);
            let centre = (px - f / 2.0).abs().max((py - f / 2.0).abs()) < f * 0.2;
            let c = if centre { inner } else { outer };
            bgra.extend_from_slice(&[
                (c[2] * 255.0).round() as u8,
                (c[1] * 255.0).round() as u8,
                (c[0] * 255.0).round() as u8,
                (alpha * 255.0).round() as u8,
            ]);
        }
    }
    Some(IconPixels { size: n, bgra })
}

impl MonitorSource for DemoMonitor {
    fn icon(&self, path: &Path, size: u32) -> Option<IconPixels> {
        demo_icon(path, size)
    }

    fn open(&self) -> Box<dyn MonitorSession> {
        Box::new(DemoSession {
            ended: self.ended.clone(),
            tick: 0,
        })
    }

    fn end(&self, targets: &[ProcessKey]) -> Vec<(ProcessKey, EndOutcome)> {
        let Ok(mut ended) = self.ended.lock() else {
            return targets
                .iter()
                .map(|k| (*k, EndOutcome::Failed(0)))
                .collect();
        };
        targets
            .iter()
            .map(|&k| {
                let row = DEMO_ROWS
                    .iter()
                    .find(|r| r.0 == k.pid && demo_started(r.0) == k.started);
                let outcome = match row {
                    None => EndOutcome::AlreadyGone,
                    Some(_) if ended.contains(&k) => EndOutcome::AlreadyGone,
                    Some(&(pid, _, name, path, _, _)) => {
                        let p = Process {
                            key: k,
                            parent_pid: 0,
                            name: name.to_owned(),
                            path: path.map(PathBuf::from),
                            cpu: None,
                            memory: 0,
                        };
                        if !may_end(&p, 0) {
                            EndOutcome::Protected
                        } else if pid == 47000 {
                            EndOutcome::AccessDenied
                        } else {
                            ended.insert(k);
                            EndOutcome::Ended
                        }
                    }
                };
                (k, outcome)
            })
            .collect()
    }
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, parent: u32, started: i64, name: &str, path: Option<&str>) -> Process {
        Process {
            key: ProcessKey { pid, started },
            parent_pid: parent,
            name: name.to_owned(),
            path: path.map(PathBuf::from),
            cpu: Some(1.0),
            memory: 100,
        }
    }

    const DESKTOP: &str = r"C:\Program Files\WindowsApps\Claude_1.2.3.0_x64__abc\app\Claude.exe";
    const CODE: &str = r"C:\Users\u\AppData\Roaming\Claude\claude-code\2.0.1\claude.exe";

    #[test]
    fn grouping_by_path_separates_desktop_app_and_claude_code() {
        let ps = vec![
            proc(10, 1, 1, "Claude.exe", Some(DESKTOP)),
            proc(11, 10, 2, "Claude.exe", Some(&DESKTOP.to_uppercase())),
            proc(20, 10, 3, "claude.exe", Some(CODE)),
        ];
        let groups = group_apps(&ps, 999);
        assert_eq!(groups.len(), 2);
        let desktop = groups
            .iter()
            .find(|g| g.processes.len() == 2)
            .expect("desktop group (case-insensitive path)");
        assert_eq!(desktop.memory, 200);
        assert_eq!(desktop.cpu, Some(2.0));
        let code = groups.iter().find(|g| g.processes.len() == 1).unwrap();
        assert_eq!(code.processes[0].pid, 20);
    }

    #[test]
    fn unknown_path_falls_back_to_name() {
        let ps = vec![
            proc(10, 1, 1, "Helper.EXE", None),
            proc(11, 1, 2, "helper.exe", None),
            proc(12, 1, 3, "helper.exe", Some(r"C:\x\helper.exe")),
        ];
        let groups = group_apps(&ps, 999);
        assert_eq!(groups.len(), 2);
        assert!(groups
            .iter()
            .any(|g| g.key == GroupKey::Name("helper.exe".into()) && g.processes.len() == 2));
    }

    #[test]
    fn group_cpu_is_none_until_a_value_exists() {
        let mut a = proc(10, 1, 1, "a.exe", None);
        a.cpu = None;
        let mut b = proc(11, 1, 2, "a.exe", None);
        b.cpu = None;
        let g = group_apps(&[a.clone(), b], 999);
        assert_eq!(g[0].cpu, None);
        let mut c = proc(12, 1, 3, "a.exe", None);
        c.cpu = Some(0.5);
        let g = group_apps(&[a, c], 999);
        assert_eq!(g[0].cpu, Some(0.5));
    }

    #[test]
    fn agent_recognition() {
        assert_eq!(
            agent_kind(&proc(1, 0, 0, "claude.exe", Some(CODE))),
            Some(ProviderKind::Claude)
        );
        assert_eq!(
            agent_kind(&proc(1, 0, 0, "Claude.exe", Some(DESKTOP))),
            None
        );
        assert_eq!(
            agent_kind(&proc(
                1,
                0,
                0,
                "claude.exe",
                Some(r"C:\Users\u\AppData\Local\AnthropicClaude\app-1.0\claude.exe")
            )),
            None
        );
        assert_eq!(agent_kind(&proc(1, 0, 0, "claude.exe", None)), None);
        assert_eq!(
            agent_kind(&proc(1, 0, 0, "CODEX.EXE", None)),
            Some(ProviderKind::Codex)
        );
        assert_eq!(
            agent_kind(&proc(1, 0, 0, "Cursor.exe", Some(r"C:\c\Cursor.exe"))),
            Some(ProviderKind::Cursor)
        );
        assert_eq!(
            agent_kind(&proc(1, 0, 0, "opencode.exe", None)),
            Some(ProviderKind::OpenCode)
        );
        assert_eq!(
            agent_kind(&proc(1, 0, 0, "grok.exe", None)),
            Some(ProviderKind::Grok)
        );
        assert_eq!(agent_kind(&proc(1, 0, 0, "node.exe", None)), None);
        assert_eq!(agent_name(&ProviderKind::Claude), "Claude Code");
        assert_eq!(agent_name(&ProviderKind::Codex), "Codex");
    }

    #[test]
    fn agent_tree_sums_children_and_excludes_desktop_parent() {
        let ps = vec![
            proc(10, 1, 1, "Claude.exe", Some(DESKTOP)),
            proc(20, 10, 2, "claude.exe", Some(CODE)),
            proc(30, 20, 3, "node.exe", None),
            proc(40, 20, 4, "cargo.exe", None),
            proc(50, 40, 5, "rustc.exe", None),
            proc(60, 1, 6, "other.exe", None),
        ];
        let trees = agent_trees(&ps);
        assert_eq!(trees.len(), 1);
        let t = &trees[0];
        assert_eq!(t.provider, ProviderKind::Claude);
        assert_eq!(t.members.len(), 4);
        assert_eq!(t.memory, 400);
        assert_eq!(t.cpu, Some(4.0));
        assert_eq!(t.instances, 1);
        let order: Vec<(u32, u16)> = t.members.iter().map(|m| (m.key.pid, m.depth)).collect();
        assert_eq!(order, vec![(20, 0), (30, 1), (40, 1), (50, 2)]);
    }

    #[test]
    fn nested_agents_count_once_for_the_nearest() {
        let ps = vec![
            proc(20, 1, 1, "claude.exe", Some(CODE)),
            proc(21, 20, 2, "node.exe", None),
            proc(30, 20, 3, "codex.exe", None),
            proc(31, 30, 4, "git.exe", None),
            proc(32, 31, 5, "ssh.exe", None),
        ];
        let trees = agent_trees(&ps);
        assert_eq!(trees.len(), 2);
        let claude = trees
            .iter()
            .find(|t| t.provider == ProviderKind::Claude)
            .unwrap();
        let codex = trees
            .iter()
            .find(|t| t.provider == ProviderKind::Codex)
            .unwrap();
        assert_eq!(claude.members.len(), 2);
        assert_eq!(codex.members.len(), 3);
        let total: usize = trees.iter().map(|t| t.members.len()).sum();
        assert_eq!(total, 5);
    }

    #[test]
    fn several_roots_of_one_agent_make_one_row() {
        let ps = vec![
            proc(20, 1, 1, "claude.exe", Some(CODE)),
            proc(21, 20, 2, "node.exe", None),
            proc(
                40,
                2,
                3,
                "claude.exe",
                Some(r"C:\Users\u\.local\bin\claude.exe"),
            ),
        ];
        let trees = agent_trees(&ps);
        assert_eq!(trees.len(), 1);
        assert_eq!(trees[0].instances, 2);
        assert_eq!(trees[0].members.len(), 3);
    }

    #[test]
    fn reused_parent_pid_is_ignored() {
        // node (started 5) claims parent 20, but pid 20 now belongs to a claude started later.
        let ps = vec![
            proc(30, 20, 5, "node.exe", None),
            proc(20, 1, 9, "claude.exe", Some(CODE)),
        ];
        let trees = agent_trees(&ps);
        assert_eq!(trees.len(), 1);
        assert_eq!(trees[0].members.len(), 1);
        assert_eq!(trees[0].members[0].key.pid, 20);
    }

    #[test]
    fn cycles_do_not_hang_or_count() {
        // Same start time lets the links stand: 1 -> 2 -> 3 -> 1.
        let ps = vec![
            proc(1, 3, 7, "a.exe", None),
            proc(2, 1, 7, "b.exe", None),
            proc(3, 2, 7, "c.exe", None),
            proc(4, 4, 7, "self.exe", None),
        ];
        assert!(agent_trees(&ps).is_empty());
        // A loop above an agent does not matter to its children.
        let ps = vec![
            proc(1, 2, 7, "claude.exe", Some(CODE)),
            proc(2, 1, 7, "x.exe", None),
            proc(5, 1, 8, "node.exe", None),
        ];
        let trees = agent_trees(&ps);
        assert_eq!(trees.len(), 1);
        // x.exe's parent is the agent too (loop), so it counts for it once.
        assert_eq!(trees[0].members.len(), 3);
    }

    #[test]
    fn end_rule() {
        let own = 777;
        assert!(may_end(&proc(100, 1, 1, "node.exe", None), own));
        assert!(!may_end(&proc(own, 1, 1, "node.exe", None), own));
        assert!(!may_end(&proc(4, 0, 1, "System", None), own));
        assert!(!may_end(&proc(0, 0, 0, "x", None), own));
        for name in [
            "csrss.exe",
            "SVCHOST.EXE",
            "lsass.exe",
            "dwm.exe",
            "Memory Compression",
        ] {
            assert!(!may_end(&proc(100, 1, 1, name, None), own), "{name}");
        }
        assert!(!may_end(&proc(100, 1, 1, "CodeNotch.exe", None), own));
        assert!(!may_end(
            &proc(100, 1, 1, "x", Some(r"C:\Windows\System32\winlogon.exe")),
            own
        ));
        let groups = group_apps(
            &[
                proc(100, 1, 1, "node.exe", Some(r"C:\n\node.exe")),
                proc(own, 1, 2, "node.exe", Some(r"C:\n\node.exe")),
            ],
            own,
        );
        assert!(!groups[0].can_end, "one protected process blocks the group");
    }

    #[test]
    fn demo_source_moves_and_starts_pending() {
        let demo = DemoMonitor::new();
        let mut s = demo.open();
        let a = s.sample().unwrap();
        assert!(a.cpu.is_pending());
        assert!(a.processes.iter().all(|p| p.cpu.is_none()));
        assert!(a.memory.value().is_some());
        let b = s.sample().unwrap();
        let c = s.sample().unwrap();
        assert!(b.cpu.value().is_some() && b.gpu.value().is_some());
        assert!(a.gpu.is_pending());
        let gpu = b.gpu.value().unwrap();
        assert_eq!(gpu.engine, GpuEngine::ThreeD);
        assert_eq!(gpu.top.map(|t| t.0), Some(44000));
        assert_eq!(b.logical_processors, Some(16));
        assert_ne!(b.cpu, c.cpu, "values move between samples");
        assert!(b.listeners.value().unwrap().iter().any(|l| l.port == 3000));
        // The demo has Claude Code (with children), Codex and a nested agent layout.
        let trees = agent_trees(&b.processes);
        let claude = trees
            .iter()
            .find(|t| t.provider == ProviderKind::Claude)
            .unwrap();
        assert!(claude.members.len() >= 5 && claude.instances == 2);
        assert!(trees.iter().any(|t| t.provider == ProviderKind::Codex));
        // The desktop app is its own group, not part of Claude Code.
        let groups = group_apps(&b.processes, std::process::id());
        let named: Vec<_> = groups
            .iter()
            .filter(|g| g.name.eq_ignore_ascii_case("claude.exe"))
            .collect();
        assert_eq!(named.len(), 3);
    }

    #[test]
    fn demo_end_removes_only_demo_rows() {
        let demo = DemoMonitor::new();
        let mut s = demo.open();
        let before = s.sample().unwrap();
        let server = before
            .processes
            .iter()
            .find(|p| p.key.pid == 43000)
            .unwrap()
            .key;
        let own = ProcessKey {
            pid: std::process::id(),
            started: 1,
        };
        let system = before.process_by_pid(4).unwrap().key;
        let out = demo.end(&[server, own, system]);
        assert_eq!(out[0], (server, EndOutcome::Ended));
        assert_eq!(out[1], (own, EndOutcome::AlreadyGone));
        assert_eq!(out[2], (system, EndOutcome::Protected));
        let after = s.sample().unwrap();
        assert!(after.process(server).is_none());
        assert!(!after
            .listeners
            .value()
            .unwrap()
            .iter()
            .any(|l| l.port == 3000));
        assert_eq!(after.processes.len(), before.processes.len() - 1);
        // Seen by a new session too, and a second end is AlreadyGone.
        assert!(demo.open().sample().unwrap().process(server).is_none());
        assert_eq!(demo.end(&[server])[0].1, EndOutcome::AlreadyGone);
    }

    fn solid(size: u32, px: [u8; 4]) -> IconPixels {
        IconPixels {
            size,
            bgra: px.repeat((size * size) as usize),
        }
    }

    #[test]
    fn area_average_keeps_opacity_size_and_colours_apart() {
        // Exact size, and an opaque icon stays opaque at any size.
        for (from, to) in [(64, 20), (64, 25), (64, 40), (64, 64), (16, 20)] {
            let out = downscale_icon(&solid(from, [10, 20, 30, 255]), to);
            assert_eq!(out.size, to);
            assert_eq!(out.bgra.len(), (to * to * 4) as usize);
            assert!(
                out.bgra.chunks(4).all(|p| p == [10, 20, 30, 255]),
                "{from} -> {to}"
            );
        }
        // Left half opaque red, right half transparent green: the green never shows.
        let mut icon = solid(4, [0, 0, 255, 255]);
        for y in 0..4 {
            for x in 2..4 {
                let i = (y * 4 + x) * 4;
                icon.bgra[i..i + 4].copy_from_slice(&[0, 255, 0, 0]);
            }
        }
        let out = downscale_icon(&icon, 2);
        assert_eq!(out.pixel(0, 0), [0, 0, 255, 255]);
        assert_eq!(
            out.pixel(1, 0),
            [0, 0, 0, 0],
            "fully transparent stays clear"
        );
        // 4 -> 3: the middle column covers both halves: red at half opacity, no green in it.
        let out = downscale_icon(&icon, 3);
        let [b, g, r, a] = out.pixel(1, 1);
        assert_eq!((b, g, r), (0, 0, 255), "straight colour unchanged");
        assert!((120..=135).contains(&a), "about half: {a}");
        // A broken source gives a clear icon of the right size, never a panic.
        let broken = IconPixels {
            size: 8,
            bgra: vec![1, 2, 3],
        };
        assert_eq!(downscale_icon(&broken, 5).bgra, vec![0; 100]);
    }

    #[test]
    fn demo_icons_are_stable_per_program_and_some_are_missing() {
        let demo = DemoMonitor::new();
        let a = demo.icon(Path::new(NODE), 20).unwrap();
        assert_eq!(a, demo.icon(Path::new(NODE), 20).unwrap(), "deterministic");
        assert_eq!((a.size, a.bgra.len()), (20, 20 * 20 * 4));
        assert_ne!(a, demo.icon(Path::new(BROWSER), 20).unwrap());
        assert_eq!(a.pixel(10, 10)[3], 255, "opaque middle");
        assert_eq!(a.pixel(0, 0)[3], 0, "rounded corner");
        assert_eq!(demo.icon(Path::new(NODE), 40).unwrap().size, 40);
        // No icon for some, so the page's fallback shows in the demo.
        assert!(demo.icon(Path::new(SVCHOST), 20).is_none());
        assert!(demo
            .icon(Path::new(r"C:\Program Files\Git\cmd\git.exe"), 20)
            .is_none());
    }

    #[test]
    fn gpu_engine_kinds() {
        use GpuEngine::*;
        for (raw, kind) in [
            ("3D", ThreeD),
            ("High Priority 3D", ThreeD),
            ("Graphics_1", ThreeD),
            ("VideoDecode", VideoDecode),
            ("VideoEncode", VideoEncode),
            ("VideoProcessing", VideoProcessing),
            ("Copy", Copy),
            ("Compute_0", Compute),
            ("Compute_12", Compute),
            ("Cuda", Compute),
            ("Security", Other("Security".into())),
            ("Video Codec_0", Other("Video Codec".into())),
            ("LegacyOverlay", Other("LegacyOverlay".into())),
            ("_3", Other("3".into())),
        ] {
            assert_eq!(GpuEngine::from_engtype(raw), kind, "{raw}");
        }
    }

    #[test]
    fn reading_helpers() {
        let r: Reading<f32> = Reading::Value(2.0);
        assert_eq!(r.map(|v| v * 2.0), Reading::Value(4.0));
        assert!(Reading::<f32>::Pending.map(|v| v).is_pending());
        assert!(Reading::<f32>::Unavailable.is_unavailable());
        assert_eq!(
            Memory {
                total: 200,
                used: 50
            }
            .percent(),
            25.0
        );
    }
}
