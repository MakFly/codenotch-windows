//! Pure state of the System page (no gpui): the last sample, 60-second histories per card,
//! the app list's sort, search and expanded rows, the end dialog's frozen target list and the
//! toast that reports how ending went. Rendering is in `pages_system.rs`.
//!
//! Program icons are kept here too ([`IconCache`]), in memory only, as gpui images.
//!
//! Nothing here is logged or saved: process names, paths and ports stay in memory.

use crate::i18n::{t, tf};
use codenotch_core::monitor::{
    agent_trees, group_apps, may_end, AgentTree, AppGroup, EndOutcome, GpuEngine, GroupKey,
    Listener, ProcessKey, Reach, Sample,
};
use codenotch_core::{Lang, ProviderKind};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Component, Path};

/// Samples kept per card: one minute at one sample a second.
pub(crate) const HISTORY: usize = 60;
/// Busiest apps shown before "Show all".
pub(crate) const APPS_SHOWN: usize = 15;

/// The last [`HISTORY`] values of one figure, oldest first. `None` is a gap (no reading that
/// second): it stays a gap, never a 0.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct History(VecDeque<Option<f32>>);

impl History {
    pub fn push(&mut self, v: Option<f32>) {
        if self.0.len() == HISTORY {
            self.0.pop_front();
        }
        self.0.push_back(v.filter(|v| v.is_finite()));
    }
    pub fn values(&self) -> Vec<Option<f32>> {
        self.0.iter().copied().collect()
    }
    /// The highest value kept (the last minute's peak); `None` while there is none.
    pub fn peak(&self) -> Option<f32> {
        self.0.iter().flatten().copied().reduce(f32::max)
    }
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// Icons kept at most: those of programs no longer running go first, then any above this.
pub(crate) const ICONS_KEPT: usize = 256;
/// Icons asked for in one background batch.
pub(crate) const ICON_BATCH: usize = 24;

/// Where a program's icon stands.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum IconState<T> {
    /// Asked for; a background batch is reading it.
    Loading,
    Ready(T),
    /// It has none, or it cannot be read: the fallback shows, and it is not asked again.
    Missing,
}

/// Program icons by program (only programs with a path have one), made at one device size.
/// `T` is the image (gpui's `Arc<RenderImage>` on the page); every image leaving the cache is
/// handed back so its texture can be released.
#[derive(Debug)]
pub(crate) struct IconCache<T> {
    entries: HashMap<GroupKey, IconState<T>>,
    /// Device pixels the icons are made at (0 until the page sets it).
    size: u32,
    /// Bumped whenever everything goes, so a batch started before is not stored.
    generation: u64,
}

impl<T> Default for IconCache<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            size: 0,
            generation: 0,
        }
    }
}

impl<T> IconCache<T> {
    pub fn get(&self, key: &GroupKey) -> Option<&IconState<T>> {
        self.entries.get(key)
    }
    pub fn size(&self) -> u32 {
        self.size
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Everything goes (page left, scale changed); the images are returned.
    pub fn clear(&mut self) -> Vec<T> {
        self.generation += 1;
        self.entries
            .drain()
            .filter_map(|(_, s)| match s {
                IconState::Ready(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    /// Icons made at `size` device pixels from now on; a new size drops every icon.
    pub fn set_size(&mut self, size: u32) -> Vec<T> {
        if size == self.size {
            return Vec::new();
        }
        self.size = size;
        self.clear()
    }

    /// Of the programs listed now, those never asked for (programs with a path only), at most
    /// [`ICON_BATCH`], marked as loading: the batch to read.
    pub fn start<'a>(&mut self, keys: impl IntoIterator<Item = &'a GroupKey>) -> Vec<GroupKey> {
        let mut batch = Vec::new();
        for key in keys {
            if batch.len() == ICON_BATCH {
                break;
            }
            if matches!(key, GroupKey::Path(_)) && !self.entries.contains_key(key) {
                self.entries.insert(key.clone(), IconState::Loading);
                batch.push(key.clone());
            }
        }
        batch
    }

    /// A batch came back: each icon, or `None` for none. A batch from before a [`clear`]
    /// (another generation) or for programs pruned meanwhile is not stored; those images are
    /// returned.
    ///
    /// [`clear`]: Self::clear
    pub fn finish(&mut self, generation: u64, results: Vec<(GroupKey, Option<T>)>) -> Vec<T> {
        let mut unused = Vec::new();
        for (key, icon) in results {
            let wanted = generation == self.generation
                && matches!(self.entries.get(&key), Some(IconState::Loading));
            match (wanted, icon) {
                (true, Some(t)) => {
                    self.entries.insert(key, IconState::Ready(t));
                }
                (true, None) => {
                    self.entries.insert(key, IconState::Missing);
                }
                (false, Some(t)) => unused.push(t),
                (false, None) => {}
            }
        }
        unused
    }

    /// Keep only programs still running, then at most [`ICONS_KEPT`]; the images dropped are
    /// returned. Loading entries of programs gone are dropped too (their batch is not stored).
    pub fn prune(&mut self, running: &HashSet<&GroupKey>) -> Vec<T> {
        let gone: Vec<GroupKey> = self
            .entries
            .keys()
            .filter(|k| !running.contains(k))
            .cloned()
            .collect();
        let mut dropped = Vec::new();
        let mut take = |entries: &mut HashMap<GroupKey, IconState<T>>, k: &GroupKey| {
            if let Some(IconState::Ready(t)) = entries.remove(k) {
                dropped.push(t);
            }
        };
        for k in &gone {
            take(&mut self.entries, k);
        }
        if self.entries.len() > ICONS_KEPT {
            let extra: Vec<GroupKey> = self
                .entries
                .iter()
                .filter(|(_, s)| !matches!(s, IconState::Loading))
                .map(|(k, _)| k.clone())
                .take(self.entries.len() - ICONS_KEPT)
                .collect();
            for k in &extra {
                take(&mut self.entries, k);
            }
        }
        dropped
    }
}

/// Order of the busiest apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SortBy {
    #[default]
    Cpu,
    Memory,
}

/// What "End" was chosen on, frozen when the dialog opens.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EndRequest {
    /// The program as the row named it.
    pub name: String,
    /// Exactly the processes the dialog counts; a process started later is not in it.
    pub targets: Vec<ProcessKey>,
    /// The end of its folder when another program has the same file name (the Claude desktop
    /// app and Claude Code are both `claude.exe`), as the row shows it.
    pub folder: Option<String>,
    /// The PID when the dialog ends one process.
    pub pid: Option<u32>,
}

/// What the end dialog says: the title, what ending does, the lines that say which program
/// it is (folder, PID; shown in full, wrapped), and the note on child processes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EndDialogText {
    pub title: String,
    pub body: String,
    pub details: Vec<String>,
    pub note: String,
}

/// State of the page. Lives in the settings view; reset when the page is left.
#[derive(Debug, Default)]
pub(crate) struct SystemState {
    /// The last sample (none yet: placeholders).
    pub sample: Option<Sample>,
    /// The last sample failed: an error line, sampling retries each second.
    pub failed: bool,
    /// No source was set by the app: "Not available".
    pub unavailable: bool,
    pub cpu: History,
    pub memory: History,
    pub gpu: History,
    pub disk: History,
    pub net_down: History,
    pub net_up: History,
    /// Derived from `sample` once per sample.
    pub groups: Vec<AppGroup>,
    pub agents: Vec<AgentTree>,
    /// Folder hints of apps sharing a file name (see [`path_hints`]).
    pub hints: HashMap<GroupKey, String>,
    pub sort: SortBy,
    pub show_all: bool,
    pub expanded_apps: HashSet<GroupKey>,
    pub expanded_agents: HashSet<ProviderKind>,
    /// The end dialog is open on this.
    pub confirm: Option<EndRequest>,
    /// An end request is running (no second one until it answers).
    pub ending: bool,
    /// Program icons of the rows listed; emptied (textures released) when the page is left.
    pub icons: IconCache<std::sync::Arc<gpui::RenderImage>>,
}

impl SystemState {
    /// A new sample: histories move on one step, groups and agent rows are rebuilt. The icons of
    /// programs no longer running are returned, for their textures to be released.
    pub fn update(
        &mut self,
        sample: Sample,
        own_pid: u32,
    ) -> Vec<std::sync::Arc<gpui::RenderImage>> {
        self.failed = false;
        self.cpu.push(sample.cpu.value().copied());
        self.memory.push(sample.memory.value().map(|m| m.percent()));
        self.gpu.push(sample.gpu.value().map(|g| g.percent));
        self.disk.push(sample.disk.value().map(|d| d.busy));
        self.net_down
            .push(sample.network.value().map(|n| n.received as f32));
        self.net_up
            .push(sample.network.value().map(|n| n.sent as f32));
        self.groups = group_apps(&sample.processes, own_pid);
        self.agents = agent_trees(&sample.processes);
        self.hints = path_hints(&self.groups);
        self.sample = Some(sample);
        let running: HashSet<&GroupKey> = self.groups.iter().map(|g| &g.key).collect();
        self.icons.prune(&running)
    }

    /// The sample failed: one gap in every history; the last figures stay on screen.
    pub fn fail(&mut self) {
        self.failed = true;
        self.gap();
    }

    /// One missing second in every history (a failure, or sampling resumed after a pause, so
    /// the line is not drawn across the time nothing was measured).
    pub fn gap(&mut self) {
        for h in [
            &mut self.cpu,
            &mut self.memory,
            &mut self.gpu,
            &mut self.disk,
            &mut self.net_down,
            &mut self.net_up,
        ] {
            h.push(None);
        }
    }

    /// The busiest apps matching `query`, in the chosen order, and how many more "Show all"
    /// would add (0 when every match is shown).
    pub fn visible_apps(&self, query: &str) -> (Vec<&AppGroup>, usize) {
        let mut rows: Vec<&AppGroup> = self
            .groups
            .iter()
            .filter(|g| app_matches(g, query))
            .collect();
        sort_apps(&mut rows, self.sort);
        let hidden = if self.show_all {
            0
        } else {
            rows.len().saturating_sub(APPS_SHOWN)
        };
        rows.truncate(rows.len() - hidden);
        (rows, hidden)
    }

    pub fn toggle_app(&mut self, key: &GroupKey) {
        if !self.expanded_apps.remove(key) {
            self.expanded_apps.insert(key.clone());
        }
    }

    pub fn toggle_agent(&mut self, kind: &ProviderKind) {
        if !self.expanded_agents.remove(kind) {
            self.expanded_agents.insert(kind.clone());
        }
    }

    /// Freeze what "End" on a group ends: its processes as they are now.
    pub fn end_group(&self, key: &GroupKey) -> Option<EndRequest> {
        let g = self.groups.iter().find(|g| &g.key == key)?;
        g.can_end.then(|| EndRequest {
            name: g.name.clone(),
            targets: g.processes.clone(),
            folder: self.hints.get(key).cloned(),
            pid: (g.processes.len() == 1).then(|| g.processes[0].pid),
        })
    }

    /// Freeze "End" on one process (an expanded app row, a port row).
    pub fn end_process(&self, key: ProcessKey, own_pid: u32) -> Option<EndRequest> {
        let p = self.sample.as_ref()?.process(key)?;
        may_end(p, own_pid).then(|| EndRequest {
            name: p.name.clone(),
            targets: vec![key],
            folder: self.hint_of(key).cloned(),
            pid: Some(key.pid),
        })
    }

    /// The program the process `key` belongs to.
    pub fn group_of(&self, key: ProcessKey) -> Option<&AppGroup> {
        self.groups.iter().find(|g| g.processes.contains(&key))
    }

    /// The folder hint of the program `key` belongs to (see [`path_hints`]).
    pub fn hint_of(&self, key: ProcessKey) -> Option<&String> {
        let g = self.groups.iter().find(|g| g.processes.contains(&key))?;
        self.hints.get(&g.key)
    }
}

/// The program using the most CPU, for the CPU card: groups without a CPU figure, or under
/// 0.05 % (shown as 0 %), are left out; the name breaks ties.
pub(crate) fn top_cpu(groups: &[AppGroup]) -> Option<&AppGroup> {
    groups
        .iter()
        .filter_map(|g| {
            g.cpu
                .filter(|c| c.is_finite() && *c >= 0.05)
                .map(|c| (g, c))
        })
        .max_by(|(a, x), (b, y)| x.total_cmp(y).then_with(|| by_name(b, a)))
        .map(|(g, _)| g)
}

/// The program using the most memory, for the memory card (none when nothing uses any).
pub(crate) fn top_memory(groups: &[AppGroup]) -> Option<&AppGroup> {
    groups
        .iter()
        .filter(|g| g.memory > 0)
        .max_by(|a, b| a.memory.cmp(&b.memory).then_with(|| by_name(b, a)))
}

fn by_name(a: &AppGroup, b: &AppGroup) -> std::cmp::Ordering {
    a.name
        .to_lowercase()
        .cmp(&b.name.to_lowercase())
        .then_with(|| a.key.cmp(&b.key))
}

/// The program using the GPU most, for the GPU card: the name of the program its process
/// belongs to (`None` when that process is not in the sample), its PID and its load.
pub(crate) fn top_gpu<'a>(
    sample: &'a Sample,
    groups: &'a [AppGroup],
) -> Option<(Option<&'a str>, u32, f32)> {
    let (pid, load) = sample.gpu.value()?.top?;
    let name = sample.process_by_pid(pid).map(|p| {
        groups
            .iter()
            .find(|g| g.processes.contains(&p.key))
            .map_or(p.name.as_str(), |g| g.name.as_str())
    });
    Some((name, pid, load))
}

/// The English name of a known GPU engine kind (translated where it is shown); `None` for the
/// others, shown as Windows names them.
pub(crate) fn engine_label(e: &GpuEngine) -> Option<&'static str> {
    Some(match e {
        GpuEngine::ThreeD => "3D",
        GpuEngine::Compute => "Compute",
        GpuEngine::Copy => "Copy",
        GpuEngine::VideoDecode => "Video decode",
        GpuEngine::VideoEncode => "Video encode",
        GpuEngine::VideoProcessing => "Video processing",
        GpuEngine::Other(_) => return None,
    })
}

/// Busiest first by CPU (unknown last) then memory, or by memory then CPU; name breaks ties.
pub(crate) fn sort_apps(rows: &mut [&AppGroup], sort: SortBy) {
    let cpu = |g: &AppGroup| g.cpu.unwrap_or(-1.0);
    rows.sort_by(|a, b| {
        let by_cpu = cpu(b).total_cmp(&cpu(a));
        let by_mem = b.memory.cmp(&a.memory);
        let first = match sort {
            SortBy::Cpu => by_cpu.then(by_mem),
            SortBy::Memory => by_mem.then(by_cpu),
        };
        first
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.key.cmp(&b.key))
    });
}

/// `query` (trimmed, any case) is part of the app's name, or its digits are part of one of its
/// PIDs. An empty query matches everything.
pub(crate) fn app_matches(g: &AppGroup, query: &str) -> bool {
    let q = query.trim();
    if q.is_empty() {
        return true;
    }
    if g.name.to_lowercase().contains(&q.to_lowercase()) {
        return true;
    }
    q.chars().all(|c| c.is_ascii_digit()) && g.processes.iter().any(|k| pid_matches(k.pid, q))
}

fn pid_matches(pid: u32, digits: &str) -> bool {
    pid.to_string().contains(digits)
}

/// For apps that share a file name but not a path (the Claude desktop app and Claude Code both
/// run as `claude.exe`): the end of their folder, as many trailing folders as it takes (two at
/// least) to tell them apart, after "…\". Apps with a unique name get no hint.
pub(crate) fn path_hints(groups: &[AppGroup]) -> HashMap<GroupKey, String> {
    let mut by_name: HashMap<String, Vec<&AppGroup>> = HashMap::new();
    for g in groups {
        by_name.entry(g.name.to_lowercase()).or_default().push(g);
    }
    let mut out = HashMap::new();
    for same in by_name.values().filter(|v| v.len() > 1) {
        let folders: Vec<Vec<String>> = same
            .iter()
            .map(|g| g.path.as_deref().map(folders_of).unwrap_or_default())
            .collect();
        let deepest = folders.iter().map(Vec::len).max().unwrap_or(0);
        let mut k = 2.min(deepest).max(1);
        let tail = |f: &Vec<String>, k: usize| f[f.len().saturating_sub(k)..].join("\\");
        while k < deepest {
            let tails: HashSet<String> =
                folders.iter().map(|f| tail(f, k).to_lowercase()).collect();
            if tails.len() == folders.len() {
                break;
            }
            k += 1;
        }
        for (g, f) in same.iter().zip(&folders) {
            if f.is_empty() {
                continue;
            }
            let shown = tail(f, k);
            let prefix = if f.len() > k { "…\\" } else { "" };
            out.insert(g.key.clone(), format!("{prefix}{shown}"));
        }
    }
    out
}

/// Folder names of a file's path, without the drive and the file itself.
fn folders_of(path: &Path) -> Vec<String> {
    let parent = path.parent().unwrap_or(Path::new(""));
    parent
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// One row of the port list.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PortRow {
    pub listener: Listener,
    /// The owner's name; `None` when it cannot be read (PID alone).
    pub name: Option<String>,
    /// The owner, for "End".
    pub key: Option<ProcessKey>,
    pub can_end: bool,
}

/// Listening ports matching `query`: part of the port number, of the PID, of the program's
/// name or of the address. `None` when the port table could not be read.
pub(crate) fn port_rows(sample: &Sample, query: &str, own_pid: u32) -> Option<Vec<PortRow>> {
    let listeners = sample.listeners.value()?;
    let q = query.trim().to_lowercase();
    Some(
        listeners
            .iter()
            .map(|l| {
                let owner = sample.process_by_pid(l.pid);
                PortRow {
                    listener: *l,
                    name: owner.map(|p| p.name.clone()),
                    key: owner.map(|p| p.key),
                    can_end: owner.is_some_and(|p| may_end(p, own_pid)),
                }
            })
            .filter(|r| {
                q.is_empty()
                    || r.listener.port.to_string().contains(&q)
                    || r.listener.pid.to_string().contains(&q)
                    || r.listener.address.to_string().contains(&q)
                    || r.name
                        .as_ref()
                        .is_some_and(|n| n.to_lowercase().contains(&q))
            })
            .collect(),
    )
}

/// "This PC only" / "Reachable from the network".
pub(crate) fn reach_label(reach: Reach) -> &'static str {
    match reach {
        Reach::ThisPc => "This PC only",
        Reach::Network => "Reachable from the network",
    }
}

// ---------------------------------------------------------------------------------------------
// Figures
// ---------------------------------------------------------------------------------------------

fn decimal(lang: Lang, s: String) -> String {
    if lang == Lang::Fr {
        s.replace('.', ",")
    } else {
        s
    }
}

fn pct_sign(lang: Lang) -> &'static str {
    if lang == Lang::Fr {
        " %"
    } else {
        "%"
    }
}

/// A card's percentage as a whole number, without its sign ("59"): the card sets the "%"
/// apart.
pub(crate) fn percent_number(v: f32) -> String {
    format!("{:.0}", v.clamp(0.0, 100.0).round())
}

/// A row's CPU share, one decimal ("12.3%", "0%"), "—" while unknown.
pub(crate) fn cpu_text(lang: Lang, v: Option<f32>) -> String {
    match v.filter(|v| v.is_finite()) {
        None => codenotch_core::format::DASH.to_string(),
        Some(v) if v < 0.05 => format!("0{}", pct_sign(lang)),
        Some(v) => decimal(lang, format!("{:.1}{}", v.min(100.0), pct_sign(lang))),
    }
}

/// Bytes as Task Manager shows them (1024-based): "812 KB", "15.3 MB", "1.3 GB"; French
/// "Ko", "Mo", "Go" with a decimal comma.
pub(crate) fn bytes_text(lang: Lang, bytes: u64) -> String {
    let (number, unit) = bytes_parts(lang, bytes);
    format!("{number} {unit}")
}

/// [`bytes_text`] as its number and its unit, for a figure that sets them apart.
pub(crate) fn bytes_parts(lang: Lang, bytes: u64) -> (String, &'static str) {
    const K: f64 = 1024.0;
    let fr = lang == Lang::Fr;
    let (b, kb, mb, gb, tb) = if fr {
        ("o", "Ko", "Mo", "Go", "To")
    } else {
        ("B", "KB", "MB", "GB", "TB")
    };
    let v = bytes as f64;
    let (s, unit) = if v < K {
        (bytes.to_string(), b)
    } else if v < K * K {
        (format!("{:.0}", v / K), kb)
    } else if v < K * K * K {
        let m = v / (K * K);
        if m < 100.0 {
            (format!("{m:.1}"), mb)
        } else {
            (format!("{m:.0}"), mb)
        }
    } else if v < K * K * K * K {
        (format!("{:.1}", v / (K * K * K)), gb)
    } else {
        (format!("{:.1}", v / (K * K * K * K)), tb)
    };
    (decimal(lang, s), unit)
}

/// A rate: "1.2 MB/s".
pub(crate) fn rate_text(lang: Lang, bytes_per_sec: u64) -> String {
    format!("{}/s", bytes_text(lang, bytes_per_sec))
}

// ---------------------------------------------------------------------------------------------
// End dialog and outcome
// ---------------------------------------------------------------------------------------------

/// The end dialog's text.
pub(crate) fn end_dialog_text(lang: Lang, req: &EndRequest) -> EndDialogText {
    let name = req.name.as_str();
    let title = tf(lang, "End “{name}”?", &[("name", name)]);
    let body = if req.targets.len() == 1 {
        tf(
            lang,
            "{name} is closed at once, as Task Manager's End task does. Unsaved work in it is lost.",
            &[("name", name)],
        )
    } else {
        let n = req.targets.len().to_string();
        tf(
            lang,
            "Its {n} processes are closed at once, as Task Manager's End task does. Unsaved work in them is lost.",
            &[("n", &n)],
        )
    };
    let mut details = Vec::new();
    if let Some(folder) = &req.folder {
        details.push(tf(lang, "Folder: {folder}", &[("folder", folder)]));
    }
    if let Some(pid) = req.pid {
        details.push(tf(lang, "PID {pid}", &[("pid", &pid.to_string())]));
    }
    let note = t(lang, "Processes it started keep running.").to_string();
    EndDialogText {
        title,
        body,
        details,
        note,
    }
}

/// The reason one process was not ended, in plain words.
fn reason(lang: Lang, outcome: EndOutcome) -> Option<String> {
    let key = match outcome {
        EndOutcome::Ended => return None,
        EndOutcome::AlreadyGone => "already closed",
        EndOutcome::AccessDenied => "needs administrator rights",
        EndOutcome::Critical => "critical to Windows",
        EndOutcome::Protected => "a core Windows process or CodeNotch",
        EndOutcome::Failed(code) => {
            return Some(tf(lang, "error {code}", &[("code", &code.to_string())]))
        }
    };
    Some(t(lang, key).to_string())
}

/// What the toast says after ending `name`: `(success, text)`. Success when nothing refused
/// (processes already closed count as done).
pub(crate) fn end_summary(
    lang: Lang,
    name: &str,
    results: &[(ProcessKey, EndOutcome)],
) -> (bool, String) {
    let total = results.len();
    let ended = results.iter().filter(|(_, o)| o.is_ended()).count();
    let gone = results
        .iter()
        .filter(|(_, o)| *o == EndOutcome::AlreadyGone)
        .count();
    let refused = total - ended - gone;
    // Reasons in first-seen order, with a count when there are several processes.
    let mut reasons: Vec<(String, usize)> = Vec::new();
    for (_, o) in results {
        if let Some(r) = reason(lang, *o) {
            match reasons.iter_mut().find(|(k, _)| *k == r) {
                Some((_, n)) => *n += 1,
                None => reasons.push((r, 1)),
            }
        }
    }
    let why = reasons
        .iter()
        .map(|(r, n)| {
            if total > 1 {
                format!("{r} ({n})")
            } else {
                r.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    if total == 0 {
        return (
            true,
            tf(lang, "{name} had already closed", &[("name", name)]),
        );
    }
    if refused == 0 {
        let text = if ended == 0 {
            tf(lang, "{name} had already closed", &[("name", name)])
        } else if gone > 0 {
            tf(
                lang,
                "{name} ended. Some processes had already closed.",
                &[("name", name)],
            )
        } else {
            tf(lang, "{name} ended", &[("name", name)])
        };
        return (true, text);
    }
    let text = if ended == 0 {
        tf(
            lang,
            "{name} was not ended: {why}",
            &[("name", name), ("why", &why)],
        )
    } else {
        tf(
            lang,
            "{ended} of {total} processes of {name} ended. Not ended: {why}",
            &[
                ("ended", &ended.to_string()),
                ("total", &total.to_string()),
                ("name", name),
                ("why", &why),
            ],
        )
    };
    (false, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use codenotch_core::monitor::{
        DemoMonitor, Gpu, Memory, MonitorSource, Network, Process, Reading,
    };
    use std::net::IpAddr;
    use std::path::PathBuf;

    fn proc(pid: u32, name: &str, path: Option<&str>, cpu: Option<f32>, mem: u64) -> Process {
        Process {
            key: ProcessKey {
                pid,
                started: i64::from(pid),
            },
            parent_pid: 1,
            name: name.into(),
            path: path.map(PathBuf::from),
            cpu,
            memory: mem,
        }
    }

    fn sample(processes: Vec<Process>) -> Sample {
        Sample {
            at: 0,
            cpu: Reading::Value(10.0),
            memory: Reading::Value(Memory {
                total: 100,
                used: 25,
            }),
            gpu: Reading::Unavailable,
            disk: Reading::Pending,
            network: Reading::Value(Network {
                received: 2048,
                sent: 10,
            }),
            processes,
            logical_processors: None,
            listeners: Reading::Value(Vec::new()),
        }
    }

    #[test]
    fn history_keeps_sixty_and_gaps_stay_gaps() {
        let mut s = SystemState::default();
        for _ in 0..70 {
            s.update(sample(vec![]), 1);
        }
        assert_eq!(s.cpu.len(), HISTORY);
        s.fail();
        assert!(s.failed);
        assert_eq!(s.cpu.values().last(), Some(&None), "a gap, not 0");
        assert_eq!(s.cpu.len(), HISTORY);
        // Pending and unavailable readings are gaps too.
        s.update(sample(vec![]), 1);
        assert!(!s.failed);
        assert_eq!(s.gpu.values().last(), Some(&None));
        assert_eq!(s.disk.values().last(), Some(&None));
        assert_eq!(s.memory.values().last(), Some(&Some(25.0)));
        assert_eq!(s.net_down.values().last(), Some(&Some(2048.0)));
        let mut h = History::default();
        h.push(Some(f32::NAN));
        assert_eq!(h.values(), vec![None]);
        assert_eq!(h.peak(), None, "no figure, no peak");
        for v in [Some(3.0), None, Some(9.0), Some(4.0)] {
            h.push(v);
        }
        assert_eq!(h.peak(), Some(9.0));
    }

    #[test]
    fn icon_cache_asks_once_keeps_failures_and_bounds_itself() {
        let path = |i: usize| GroupKey::Path(format!("c:\\p\\{i}.exe"));
        let mut c: IconCache<u32> = IconCache::default();
        assert!(c.set_size(20).is_empty());
        // Programs without a path have no icon to ask for; a batch is bounded.
        let name = GroupKey::Name("system".into());
        let keys: Vec<GroupKey> = (0..30).map(path).chain([name.clone()]).collect();
        let batch = c.start(&keys);
        assert_eq!(batch.len(), ICON_BATCH);
        assert!(!batch.contains(&name));
        assert_eq!(c.get(&path(0)), Some(&IconState::Loading));
        // Asked once: the same rows ask only for the rest.
        assert_eq!(c.start(&keys).len(), 30 - ICON_BATCH);
        // A batch comes back: icons stored, a failure remembered (not asked again).
        let g = c.generation();
        let unused = c.finish(g, vec![(path(0), Some(7)), (path(1), None)]);
        assert!(unused.is_empty());
        assert_eq!(c.get(&path(0)), Some(&IconState::Ready(7)));
        assert_eq!(c.get(&path(1)), Some(&IconState::Missing));
        assert!(c.start(&[path(1)]).is_empty());
        // Programs gone: dropped, their images handed back.
        let alive = [path(1), path(2)];
        let running: HashSet<&GroupKey> = alive.iter().collect();
        assert_eq!(c.prune(&running), vec![7]);
        assert_eq!(c.len(), 2);
        // A late answer for a program pruned meanwhile is handed back, not stored.
        assert_eq!(c.finish(g, vec![(path(5), Some(9))]), vec![9]);
        assert_eq!(c.get(&path(5)), None);
        // A new scale drops everything; a batch from before it is not stored.
        c.finish(g, vec![(path(2), Some(3))]);
        assert_eq!(c.set_size(25), vec![3]);
        assert_eq!(c.start(&[path(2)]).len(), 1);
        assert_eq!(
            c.finish(g, vec![(path(2), Some(4))]),
            vec![4],
            "old generation"
        );
        assert_eq!(c.get(&path(2)), Some(&IconState::Loading));
        assert!(c.set_size(25).is_empty(), "same size: nothing goes");
        // Never more than ICONS_KEPT.
        let many: Vec<GroupKey> = (0..400).map(path).collect();
        let g = c.generation();
        while !c.start(&many).is_empty() {}
        c.finish(g, many.iter().map(|k| (k.clone(), Some(1))).collect());
        let all: HashSet<&GroupKey> = many.iter().collect();
        assert_eq!(c.prune(&all).len(), 400 - ICONS_KEPT);
        assert_eq!(c.len(), ICONS_KEPT);
        assert_eq!(c.clear().len(), ICONS_KEPT);
        assert_eq!(c.len(), 0);
    }

    #[test]
    fn top_programs_for_the_cards() {
        let ps = vec![
            proc(10, "busy.exe", Some(r"C:\a\busy.exe"), Some(7.0), 10),
            proc(11, "busy.exe", Some(r"C:\a\busy.exe"), Some(5.0), 10),
            proc(12, "big.exe", Some(r"C:\a\big.exe"), Some(9.0), 900),
            proc(13, "new.exe", None, None, 5000),
            proc(14, "idle.exe", None, Some(0.01), 1),
        ];
        let groups = group_apps(&ps, 1);
        // The group's sum counts: busy.exe 12 % beats big.exe 9 %.
        assert_eq!(top_cpu(&groups).unwrap().name, "busy.exe");
        // A process without a CPU figure yet can still lead memory.
        assert_eq!(top_memory(&groups).unwrap().name, "new.exe");
        // Nothing with a figure: nobody on top, rather than a 0 %.
        let quiet = group_apps(&[ps[3].clone(), ps[4].clone()], 1);
        assert!(top_cpu(&quiet).is_none());
        assert!(top_memory(&[]).is_none());
        // Ties go to the name, so the line does not flicker.
        let tie = group_apps(
            &[
                proc(20, "b.exe", None, Some(2.0), 8),
                proc(21, "a.exe", None, Some(2.0), 8),
            ],
            1,
        );
        assert_eq!(top_cpu(&tie).unwrap().name, "a.exe");
        assert_eq!(top_memory(&tie).unwrap().name, "a.exe");

        // GPU: the PID from the counters, named after its program.
        let mut s = sample(ps.clone());
        let gpu = |top| {
            Reading::Value(Gpu {
                percent: 40.0,
                engine: GpuEngine::ThreeD,
                top,
            })
        };
        s.gpu = gpu(Some((11, 30.0)));
        assert_eq!(top_gpu(&s, &groups), Some((Some("busy.exe"), 11, 30.0)));
        // A PID that is not in the sample (it just started): named by its PID on screen.
        s.gpu = gpu(Some((999, 5.0)));
        assert_eq!(top_gpu(&s, &groups), Some((None, 999, 5.0)));
        s.gpu = gpu(None);
        assert_eq!(top_gpu(&s, &groups), None);
        s.gpu = Reading::Pending;
        assert_eq!(top_gpu(&s, &groups), None);
        assert_eq!(engine_label(&GpuEngine::VideoDecode), Some("Video decode"));
        assert_eq!(engine_label(&GpuEngine::Other("Security".into())), None);
    }

    #[test]
    fn sort_search_and_show_all() {
        let mut ps = vec![
            proc(10, "busy.exe", Some(r"C:\a\busy.exe"), Some(30.0), 10),
            proc(11, "big.exe", Some(r"C:\a\big.exe"), Some(1.0), 900),
            proc(12, "new.exe", Some(r"C:\a\new.exe"), None, 50),
        ];
        for i in 0..20 {
            ps.push(proc(100 + i, &format!("n{i}.exe"), None, Some(0.0), 1));
        }
        let mut s = SystemState::default();
        s.update(sample(ps), 1);
        let (rows, hidden) = s.visible_apps("");
        assert_eq!(rows.len(), APPS_SHOWN);
        assert_eq!(hidden, 23 - APPS_SHOWN);
        assert_eq!(rows[0].name, "busy.exe");
        assert_eq!(rows[1].name, "big.exe");
        assert_eq!(
            rows.last().unwrap().name.chars().next(),
            Some('n'),
            "unknown CPU sorts after 0 %"
        );
        s.sort = SortBy::Memory;
        let (rows, _) = s.visible_apps("");
        assert_eq!(rows[0].name, "big.exe");
        assert_eq!(rows[1].name, "new.exe");
        // Search by name (any case) or by PID.
        assert_eq!(s.visible_apps("BIG").0.len(), 1);
        assert_eq!(s.visible_apps("  big ").0.len(), 1);
        assert_eq!(s.visible_apps("12").0[0].name, "new.exe");
        assert_eq!(s.visible_apps("118").0[0].name, "n18.exe");
        assert!(s.visible_apps("zzz").0.is_empty());
        s.show_all = true;
        assert_eq!(s.visible_apps(""), (s.visible_apps("").0, 0));
        assert_eq!(s.visible_apps("").0.len(), 23);
    }

    #[test]
    fn expanded_rows_toggle() {
        let mut s = SystemState::default();
        let k = GroupKey::Name("a.exe".into());
        s.toggle_app(&k);
        assert!(s.expanded_apps.contains(&k));
        s.toggle_app(&k);
        assert!(s.expanded_apps.is_empty());
        s.toggle_agent(&ProviderKind::Codex);
        assert!(s.expanded_agents.contains(&ProviderKind::Codex));
        s.toggle_agent(&ProviderKind::Codex);
        assert!(s.expanded_agents.is_empty());
    }

    #[test]
    fn hints_tell_same_named_apps_apart() {
        let ps = vec![
            proc(
                10,
                "Claude.exe",
                Some(r"C:\Program Files\WindowsApps\Claude_1.0_x64__abc\app\Claude.exe"),
                None,
                1,
            ),
            proc(
                20,
                "claude.exe",
                Some(r"C:\Users\u\AppData\Roaming\Claude\claude-code\2.1.0\claude.exe"),
                None,
                1,
            ),
            proc(
                30,
                "claude.exe",
                Some(r"C:\Users\u\.local\bin\claude.exe"),
                None,
                1,
            ),
            proc(40, "node.exe", Some(r"C:\n\node.exe"), None, 1),
            proc(50, "x.exe", Some(r"C:\one\app\x.exe"), None, 1),
            proc(51, "x.exe", Some(r"C:\two\app\x.exe"), None, 1),
        ];
        let groups = group_apps(&ps, 1);
        let hints = path_hints(&groups);
        let hint = |pid: u32| {
            let g = groups.iter().find(|g| g.processes[0].pid == pid).unwrap();
            hints.get(&g.key).cloned()
        };
        assert_eq!(hint(10).as_deref(), Some(r"…\Claude_1.0_x64__abc\app"));
        assert_eq!(hint(20).as_deref(), Some(r"…\claude-code\2.1.0"));
        assert_eq!(hint(30).as_deref(), Some(r"…\.local\bin"));
        assert_eq!(hint(40), None, "a unique name needs no hint");
        // Same last two folders: one more is shown.
        assert_eq!(hint(50).as_deref(), Some(r"one\app"));
        assert_eq!(hint(51).as_deref(), Some(r"two\app"));
    }

    #[test]
    fn end_requests_are_frozen_and_respect_the_rule() {
        let own = 4242;
        let ps = vec![
            proc(10, "node.exe", Some(r"C:\n\node.exe"), None, 1),
            proc(11, "node.exe", Some(r"C:\n\node.exe"), None, 1),
            proc(12, "csrss.exe", None, None, 1),
            proc(own, "codenotch.exe", None, None, 1),
        ];
        let mut s = SystemState::default();
        s.update(sample(ps.clone()), own);
        let node = s.groups.iter().find(|g| g.name == "node.exe").unwrap();
        let req = s.end_group(&node.key.clone()).unwrap();
        assert_eq!(req.name, "node.exe");
        assert_eq!(req.targets.len(), 2);
        // A later sample with a third node process does not change the frozen request.
        let mut more = ps.clone();
        more.push(proc(13, "node.exe", Some(r"C:\n\node.exe"), None, 1));
        s.update(sample(more), own);
        assert_eq!(req.targets.len(), 2);
        let csrss = s.groups.iter().find(|g| g.name == "csrss.exe").unwrap();
        assert!(s.end_group(&csrss.key.clone()).is_none());
        assert!(s.end_process(ps[3].key, own).is_none(), "CodeNotch itself");
        assert_eq!(
            s.end_process(ps[0].key, own).unwrap().targets,
            vec![ps[0].key]
        );
        // A process that is gone cannot be asked for.
        let gone = ProcessKey {
            pid: 999,
            started: 1,
        };
        assert!(s.end_process(gone, own).is_none());
    }

    #[test]
    fn ports_search_reach_and_unknown_owner() {
        let mut s = sample(vec![proc(
            43000,
            "node.exe",
            Some(r"C:\n\node.exe"),
            None,
            1,
        )]);
        let addr = |a: &str| a.parse::<IpAddr>().unwrap();
        s.listeners = Reading::Value(vec![
            Listener {
                port: 3000,
                address: addr("0.0.0.0"),
                pid: 43000,
                reach: Reach::Network,
            },
            Listener {
                port: 5173,
                address: addr("127.0.0.1"),
                pid: 777,
                reach: Reach::ThisPc,
            },
        ]);
        let all = port_rows(&s, "", 1).unwrap();
        assert_eq!(all.len(), 2);
        let r = port_rows(&s, "3000", 1).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name.as_deref(), Some("node.exe"));
        assert!(r[0].can_end && r[0].key.is_some());
        assert_eq!(
            reach_label(r[0].listener.reach),
            "Reachable from the network"
        );
        let r = port_rows(&s, "5173", 1).unwrap();
        assert_eq!(r[0].name, None, "PID alone");
        assert!(!r[0].can_end && r[0].key.is_none());
        assert_eq!(reach_label(r[0].listener.reach), "This PC only");
        assert_eq!(port_rows(&s, "NODE", 1).unwrap().len(), 1);
        assert_eq!(port_rows(&s, "127.0", 1).unwrap().len(), 1);
        s.listeners = Reading::Unavailable;
        assert!(
            port_rows(&s, "", 1).is_none(),
            "cannot be read is not no port"
        );
    }

    #[test]
    fn figures_in_both_languages() {
        assert_eq!(percent_number(59.4), "59");
        assert_eq!(percent_number(59.6), "60");
        assert_eq!(percent_number(140.0), "100");
        assert_eq!(cpu_text(Lang::En, Some(12.34)), "12.3%");
        assert_eq!(cpu_text(Lang::Fr, Some(12.34)), "12,3 %");
        assert_eq!(cpu_text(Lang::En, Some(0.01)), "0%");
        assert_eq!(cpu_text(Lang::En, None), "—");
        assert_eq!(bytes_text(Lang::En, 512), "512 B");
        assert_eq!(bytes_text(Lang::En, 812 * 1024), "812 KB");
        assert_eq!(bytes_text(Lang::En, 15_728_640 + 314_573), "15.3 MB");
        assert_eq!(bytes_text(Lang::Fr, 15_728_640 + 314_573), "15,3 Mo");
        assert_eq!(bytes_text(Lang::En, 300 * 1024 * 1024), "300 MB");
        assert_eq!(bytes_text(Lang::Fr, 32 * 1024 * 1024 * 1024), "32,0 Go");
        assert_eq!(rate_text(Lang::En, 2048), "2 KB/s");
        assert_eq!(rate_text(Lang::Fr, 2048), "2 Ko/s");
    }

    #[test]
    fn dialog_names_the_program_and_count() {
        let k = |pid| ProcessKey { pid, started: 1 };
        let one = EndRequest {
            name: "node.exe".into(),
            targets: vec![k(1)],
            folder: None,
            pid: Some(1),
        };
        let d = end_dialog_text(Lang::En, &one);
        assert_eq!(d.title, "End “node.exe”?");
        assert!(d.body.contains("node.exe") && d.body.contains("Unsaved work"));
        assert!(d.note.contains("keep running"));
        assert_eq!(d.details, vec!["PID 1".to_string()]);
        let three = EndRequest {
            name: "browser.exe".into(),
            targets: vec![k(1), k(2), k(3)],
            folder: None,
            pid: None,
        };
        let d = end_dialog_text(Lang::En, &three);
        assert!(d.body.contains("3 processes") && d.details.is_empty());
        let d = end_dialog_text(Lang::Fr, &three);
        assert!(d.title.contains("Terminer") && d.body.contains("3"));
    }

    /// Two programs named claude.exe: their dialogs say which is which (folder, and the PID
    /// for one process); a program with a unique name gets no folder line.
    #[test]
    fn dialogs_tell_same_named_programs_apart() {
        let desktop = r"C:\Program Files\WindowsApps\Claude_1.0_x64__abc\app\claude.exe";
        let code = r"C:\Users\u\AppData\Roaming\Claude\claude-code\2.1.358\claude.exe";
        let mut node = proc(30, "node.exe", Some(r"C:\n\node.exe"), None, 1);
        node.parent_pid = 20;
        let ps = vec![
            proc(10, "claude.exe", Some(desktop), None, 1),
            proc(11, "claude.exe", Some(desktop), None, 1),
            proc(20, "claude.exe", Some(code), None, 1),
            node,
        ];
        let mut s = SystemState::default();
        s.update(sample(ps.clone()), 1);
        let group_of = |pid: u32| {
            s.groups
                .iter()
                .find(|g| g.processes.iter().any(|k| k.pid == pid))
                .unwrap()
                .key
                .clone()
        };
        let a = end_dialog_text(Lang::En, &s.end_group(&group_of(10)).unwrap());
        let b = end_dialog_text(Lang::En, &s.end_group(&group_of(20)).unwrap());
        assert_eq!(a.title, b.title, "the same file name");
        assert_ne!(a, b);
        assert_eq!(
            a.details,
            vec![r"Folder: …\Claude_1.0_x64__abc\app".to_string()]
        );
        assert_eq!(
            b.details,
            vec![
                r"Folder: …\claude-code\2.1.358".to_string(),
                "PID 20".to_string()
            ]
        );
        // One process of the desktop app (expanded row, or its port): folder and PID.
        let one = end_dialog_text(Lang::En, &s.end_process(ps[1].key, 1).unwrap());
        assert_eq!(
            one.details,
            vec![
                r"Folder: …\Claude_1.0_x64__abc\app".to_string(),
                "PID 11".to_string()
            ]
        );
        assert_eq!(
            s.hint_of(ps[2].key).map(String::as_str),
            Some(r"…\claude-code\2.1.358")
        );
        // A unique name: no folder line.
        let n = end_dialog_text(Lang::Fr, &s.end_process(ps[3].key, 1).unwrap());
        assert_eq!(n.details, vec!["PID 30".to_string()]);
        assert!(s.end_group(&group_of(30)).unwrap().folder.is_none());
    }

    #[test]
    fn outcome_summaries() {
        let k = |pid| ProcessKey { pid, started: 1 };
        assert_eq!(bytes_parts(Lang::Fr, 2048), ("2".to_string(), "Ko"));
        assert_eq!(
            bytes_parts(Lang::En, 15_728_640 + 314_573),
            ("15.3".to_string(), "MB")
        );
        let (ok, text) = end_summary(Lang::En, "node.exe", &[(k(1), EndOutcome::Ended)]);
        assert!(ok);
        assert_eq!(text, "node.exe ended");
        let (ok, text) = end_summary(
            Lang::En,
            "node.exe",
            &[(k(1), EndOutcome::Ended), (k(2), EndOutcome::AlreadyGone)],
        );
        assert!(ok && text.contains("already closed"));
        let (ok, text) = end_summary(Lang::En, "x.exe", &[(k(1), EndOutcome::AccessDenied)]);
        assert!(!ok);
        assert_eq!(text, "x.exe was not ended: needs administrator rights");
        let (ok, text) = end_summary(
            Lang::En,
            "x.exe",
            &[
                (k(1), EndOutcome::Ended),
                (k(2), EndOutcome::Critical),
                (k(3), EndOutcome::Failed(5)),
                (k(4), EndOutcome::Failed(5)),
            ],
        );
        assert!(!ok);
        assert_eq!(
            text,
            "1 of 4 processes of x.exe ended. Not ended: critical to Windows (1), error 5 (2)"
        );
        let (ok, text) = end_summary(Lang::En, "x.exe", &[(k(1), EndOutcome::AlreadyGone)]);
        assert!(ok && text == "x.exe had already closed");
        let (_, text) = end_summary(Lang::Fr, "x.exe", &[(k(1), EndOutcome::Protected)]);
        assert!(text.contains("x.exe") && !text.contains("was not ended"));
    }

    /// The demo source through the page state: agents, apps and ports, and ending a demo row.
    #[test]
    fn demo_source_feeds_the_page() {
        let demo = DemoMonitor::new();
        let mut session = demo.open();
        let mut s = SystemState::default();
        s.update(session.sample().unwrap(), std::process::id());
        assert!(s.sample.as_ref().unwrap().cpu.is_pending());
        assert_eq!(
            s.cpu.values(),
            vec![None],
            "first sample: placeholder, no 0"
        );
        s.update(session.sample().unwrap(), std::process::id());
        assert!(s.cpu.values()[1].is_some());
        assert!(s.agents.iter().any(|a| a.provider == ProviderKind::Claude));
        let rows = port_rows(s.sample.as_ref().unwrap(), "3000", std::process::id()).unwrap();
        let key = rows[0].key.unwrap();
        let req = s.end_process(key, std::process::id()).unwrap();
        let out = demo.end(&req.targets);
        assert!(end_summary(Lang::En, &req.name, &out).0);
        s.update(session.sample().unwrap(), std::process::id());
        assert!(
            port_rows(s.sample.as_ref().unwrap(), "3000", std::process::id())
                .unwrap()
                .is_empty()
        );
    }
}
