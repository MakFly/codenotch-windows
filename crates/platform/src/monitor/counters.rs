//! GPU and disk load from PDH, the source Task Manager uses: `\GPU Engine(*)\Utilization
//! Percentage` (busiest engine, summed over processes; its kind; the process using the GPU most)
//! and `\PhysicalDisk(*)` (busiest disk's active time, bytes per second). English counter
//! names, so a French Windows works too.
//!
//! Opening the query can take seconds (hundreds of GPU engine instances): [`Counters::open`] runs
//! on a helper thread, after the first process sample, and the cards show a placeholder until
//! then.
//!
//! Parts adapted from RustWTM (MIT), see THIRD_PARTY_NOTICES.md

use crate::win::wide;
use codenotch_core::monitor::{Disk, Gpu, GpuEngine, Reading};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT,
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
};

const GPU_ENGINE: &str = r"\GPU Engine(*)\Utilization Percentage";
const DISK_IDLE: &str = r"\PhysicalDisk(*)\% Idle Time";
const DISK_READ: &str = r"\PhysicalDisk(*)\Disk Read Bytes/sec";
const DISK_WRITE: &str = r"\PhysicalDisk(*)\Disk Write Bytes/sec";

/// `PDH_FMT_NOCAP100` (pdh.h): values above 100 are not capped. Not projected by windows-sys.
const PDH_FMT_NOCAP100: PDH_FMT = 0x0000_8000;

/// Rates over a shorter interval are noise: the first reading after opening waits this long.
const MIN_INTERVAL: Duration = Duration::from_millis(500);

/// An open PDH query with the GPU and disk counters that exist on this PC. Closed on drop.
pub(crate) struct Counters {
    query: PDH_HQUERY,
    gpu: Option<PDH_HCOUNTER>,
    disk: Option<DiskCounters>,
    reader: ArrayReader,
    gpu_tally: GpuTally,
    last_collect: Instant,
    logged: bool,
}

#[derive(Clone, Copy)]
struct DiskCounters {
    idle: PDH_HCOUNTER,
    read: PDH_HCOUNTER,
    write: PDH_HCOUNTER,
}

// SAFETY: PDH query and counter handles are not tied to the thread that opened them (PDH is
// thread-safe); the query is used by one thread at a time (moved, never shared).
unsafe impl Send for Counters {}

impl Counters {
    /// Open the query, add the counters that exist and take the first reading. `None` when PDH
    /// itself cannot be opened. Slow: call it off the sampling path.
    pub(crate) fn open() -> Option<Self> {
        let mut query: PDH_HQUERY = std::ptr::null_mut();
        // SAFETY: null data source (live data) and a valid out-pointer.
        let status = unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) };
        if status != 0 || query.is_null() {
            log::warn!("monitor: PdhOpenQueryW failed (0x{status:08X})");
            return None;
        }
        let mut counters = Counters {
            query,
            gpu: None,
            disk: None,
            reader: ArrayReader::default(),
            gpu_tally: GpuTally::default(),
            last_collect: Instant::now(),
            logged: false,
        };
        counters.gpu = counters.add(GPU_ENGINE);
        if let (Some(idle), Some(read), Some(write)) = (
            counters.add(DISK_IDLE),
            counters.add(DISK_READ),
            counters.add(DISK_WRITE),
        ) {
            counters.disk = Some(DiskCounters { idle, read, write });
        }
        // SAFETY: the query is open and owned by `counters`.
        let status = unsafe { PdhCollectQueryData(counters.query) };
        if status != 0 {
            log::debug!("monitor: PdhCollectQueryData failed (0x{status:08X})");
        }
        counters.last_collect = Instant::now();
        Some(counters)
    }

    fn add(&self, path: &str) -> Option<PDH_HCOUNTER> {
        let wpath = wide(path);
        let mut counter: PDH_HCOUNTER = std::ptr::null_mut();
        // SAFETY: open query, NUL-terminated path that outlives the call, valid out-pointer.
        let status = unsafe { PdhAddEnglishCounterW(self.query, wpath.as_ptr(), 0, &mut counter) };
        if status != 0 || counter.is_null() {
            // Only the API and the code: the counter path is not personal, but keep logs lean.
            log::info!("monitor: PdhAddEnglishCounterW failed (0x{status:08X})");
            return None;
        }
        Some(counter)
    }

    /// Collect and read GPU and disk.
    pub(crate) fn sample(&mut self) -> (Reading<Gpu>, Reading<Disk>) {
        let too_soon = self.last_collect.elapsed() < MIN_INTERVAL;
        // SAFETY: the query is open and owned by `self`.
        let status = unsafe { PdhCollectQueryData(self.query) };
        self.last_collect = Instant::now();
        let gpu_missing = if self.gpu.is_none() {
            Reading::Unavailable
        } else {
            Reading::Pending
        };
        let disk_missing = if self.disk.is_none() {
            Reading::Unavailable
        } else {
            Reading::Pending
        };
        if status != 0 {
            self.log_once("PdhCollectQueryData", status);
            return (gpu_missing, disk_missing);
        }
        if too_soon {
            return (gpu_missing, disk_missing);
        }
        let gpu = match self.gpu {
            None => Reading::Unavailable,
            Some(c) => self.read_gpu(c),
        };
        let disk = match self.disk {
            None => Reading::Unavailable,
            Some(d) => self.read_disk(d),
        };
        (gpu, disk)
    }

    fn log_once(&mut self, api: &str, status: u32) {
        if !self.logged {
            self.logged = true;
            log::info!("monitor: {api} failed (0x{status:08X})");
        }
    }

    fn read_gpu(&mut self, counter: PDH_HCOUNTER) -> Reading<Gpu> {
        let tally = &mut self.gpu_tally;
        tally.clear();
        let r = self.reader.read(counter, |name, v| tally.add(name, v));
        match r {
            // No engine instance at all: no GPU counters to read, not an idle GPU.
            Ok(()) => match tally.result() {
                Some(gpu) => Reading::Value(gpu),
                None => Reading::Unavailable,
            },
            Err(status) => {
                self.log_once("PdhGetFormattedCounterArrayW", status);
                Reading::Unavailable
            }
        }
    }

    fn read_disk(&mut self, d: DiskCounters) -> Reading<Disk> {
        let mut busy: Option<f64> = None;
        let r = self.reader.read(d.idle, |name, v| {
            if name != "_Total" && v.is_finite() {
                let b = (100.0 - v).clamp(0.0, 100.0);
                busy = Some(busy.map_or(b, |m: f64| m.max(b)));
            }
        });
        if let Err(status) = r {
            self.log_once("PdhGetFormattedCounterArrayW", status);
            return Reading::Unavailable;
        }
        let mut sum = |counter| {
            let mut total = 0.0f64;
            let r = self.reader.read(counter, |name, v| {
                if name != "_Total" && v.is_finite() && v > 0.0 {
                    total += v;
                }
            });
            r.map(|()| total as u64)
        };
        match (busy, sum(d.read), sum(d.write)) {
            (Some(busy), Ok(read), Ok(write)) => Reading::Value(Disk {
                busy: busy as f32,
                read,
                write,
            }),
            // No physical disk instance at all.
            (None, Ok(_), Ok(_)) => Reading::Unavailable,
            _ => Reading::Unavailable,
        }
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: we own the query; closing it frees its counters too. Closed exactly once.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// One engine of one adapter: (luid high, luid low, phys, eng).
type EngineId = (u32, u32, u32, u32);

/// One `\GPU Engine` instance: the process, the engine and the engine's kind as Windows names
/// it (`3D`, `VideoDecode`, `Compute_0`; empty when the name has none).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EngineInstance<'a> {
    pid: u32,
    id: EngineId,
    engtype: &'a str,
}

/// `pid_1234_luid_0x00000000_0x0000C9D3_phys_0_eng_0_engtype_3D` → PID 1234, engine
/// (0, 0xC9D3, 0, 0), kind `3D`. Instances without these fields are skipped.
fn parse_engine(name: &str) -> Option<EngineInstance<'_>> {
    let rest = name.strip_prefix("pid_")?;
    let (pid, rest) = rest.split_once('_')?;
    let pid = pid.parse::<u32>().ok()?;
    let rest = rest.strip_prefix("luid_")?;
    // The kind may hold underscores and spaces ("Compute_0", "High Priority 3D"): split it off
    // first.
    let (fields, engtype) = match rest.split_once("_engtype_") {
        Some((fields, engtype)) => (fields, engtype),
        None => (rest, ""),
    };
    let mut parts = fields.split('_');
    let hex = |p: Option<&str>| u32::from_str_radix(p?.strip_prefix("0x")?, 16).ok();
    let (high, low) = (hex(parts.next())?, hex(parts.next())?);
    let mut field = |label: &str| match parts.next() {
        Some(l) if l == label => parts.next()?.parse::<u32>().ok(),
        _ => None,
    };
    let phys = field("phys")?;
    let eng = field("eng")?;
    Some(EngineInstance {
        pid,
        id: (high, low, phys, eng),
        engtype,
    })
}

/// The GPU instances of one reading, summed per engine and per process. Kept between readings
/// so its maps keep their room.
#[derive(Debug, Default)]
struct GpuTally {
    /// Load of each engine over every process, and its kind.
    engines: HashMap<EngineId, (f64, GpuEngine)>,
    /// Load of each process on each engine.
    per_pid: HashMap<(u32, EngineId), f64>,
    /// At least one engine instance was listed.
    seen: bool,
}

impl GpuTally {
    fn clear(&mut self) {
        self.engines.clear();
        self.per_pid.clear();
        self.seen = false;
    }

    fn add(&mut self, name: &str, v: f64) {
        let Some(e) = parse_engine(name) else { return };
        self.seen = true;
        if !(v.is_finite() && v >= 0.0) {
            return;
        }
        self.engines
            .entry(e.id)
            .or_insert_with(|| (0.0, GpuEngine::from_engtype(e.engtype)))
            .0 += v;
        if e.pid != 0 {
            *self.per_pid.entry((e.pid, e.id)).or_insert(0.0) += v;
        }
    }

    /// The busiest engine's load, capped at 100 (Task Manager's GPU figure), its kind, and the
    /// process whose own busiest engine is the busiest. `None` when no engine was listed.
    fn result(&self) -> Option<Gpu> {
        if !self.seen {
            return None;
        }
        // Ties go to the lowest engine id, so the kind shown does not flicker.
        let busiest = self
            .engines
            .iter()
            .max_by(|(ia, (a, _)), (ib, (b, _))| a.total_cmp(b).then(ib.cmp(ia)));
        let (percent, engine) = match busiest {
            Some((_, (load, kind))) => (*load, kind.clone()),
            None => (0.0, GpuEngine::ThreeD),
        };
        let mut by_pid: HashMap<u32, f64> = HashMap::new();
        for (&(pid, _), &load) in &self.per_pid {
            let e = by_pid.entry(pid).or_insert(0.0);
            *e = e.max(load);
        }
        let top = by_pid
            .into_iter()
            .filter(|(_, load)| *load > 0.0)
            .max_by(|(pa, a), (pb, b)| a.total_cmp(b).then(pb.cmp(pa)))
            .map(|(pid, load)| (pid, load.clamp(0.0, 100.0) as f32));
        Some(Gpu {
            percent: percent.clamp(0.0, 100.0) as f32,
            engine,
            top,
        })
    }
}

/// Reads wildcard counter arrays into a buffer kept between calls.
#[derive(Default)]
struct ArrayReader {
    // u64 elements keep the item array aligned; PDH puts the names in the same buffer.
    buf: Vec<u64>,
}

const ARRAY_SLACK_BYTES: usize = 16 * 1024;
const ARRAY_MAX_BYTES: usize = 16 * 1024 * 1024;

impl ArrayReader {
    /// Call `f(instance name, value)` for every valid instance. `Err(status)` on a PDH error.
    fn read(&mut self, counter: PDH_HCOUNTER, mut f: impl FnMut(&str, f64)) -> Result<(), u32> {
        let mut grown = 0;
        let (count, bytes) = loop {
            let mut size = u32::try_from(self.buf.len() * 8).unwrap_or(u32::MAX);
            let mut count = 0u32;
            let items = if self.buf.is_empty() {
                std::ptr::null_mut()
            } else {
                self.buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>()
            };
            // SAFETY: `items` is null with a zero size, or points to `buf`, which holds `size`
            // bytes and outlives the call.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(
                    counter,
                    PDH_FMT_DOUBLE | PDH_FMT_NOCAP100,
                    &mut size,
                    &mut count,
                    items,
                )
            };
            if status == PDH_MORE_DATA && grown < 4 {
                grown += 1;
                let wanted = (size as usize).saturating_add(ARRAY_SLACK_BYTES);
                if wanted > ARRAY_MAX_BYTES {
                    return Err(status);
                }
                self.buf.resize(wanted.div_ceil(8), 0);
                continue;
            }
            if status != 0 {
                return Err(status);
            }
            if items.is_null() {
                return Ok(()); // no instance at all
            }
            break (count as usize, (size as usize).min(self.buf.len() * 8));
        };
        let base = self.buf.as_ptr().cast::<u8>();
        let item_size = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let count = count.min(bytes / item_size);
        let end = self.buf.len() * 8;
        for i in 0..count {
            // SAFETY: `count` items fit in the bytes PDH wrote into `buf` (checked above); the
            // buffer is 8-aligned, as the item is.
            let item = unsafe {
                &*base
                    .add(i * item_size)
                    .cast::<PDH_FMT_COUNTERVALUE_ITEM_W>()
            };
            if !matches!(
                item.FmtValue.CStatus,
                PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
            ) {
                continue;
            }
            let Some(name) = name_in(item.szName, base, end) else {
                continue;
            };
            // SAFETY: requested as PDH_FMT_DOUBLE, so the union holds a double.
            let v = unsafe { item.FmtValue.Anonymous.doubleValue };
            f(&name, v);
        }
        Ok(())
    }
}

/// The NUL-terminated instance name, only if it lies inside the buffer.
fn name_in(ptr: *const u16, base: *const u8, end: usize) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let start = (ptr as usize).wrapping_sub(base as usize);
    if start >= end || !start.is_multiple_of(2) {
        return None;
    }
    let max = (end - start) / 2;
    // SAFETY: `max` u16s from `start` lie inside the buffer (checked above), 2-aligned.
    let chars = unsafe { std::slice::from_raw_parts(base.add(start).cast::<u16>(), max) };
    let len = chars.iter().position(|&c| c == 0)?;
    Some(String::from_utf16_lossy(&chars[..len]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_engine_instances() {
        let e =
            parse_engine("pid_1234_luid_0x00000000_0x0000C9D3_phys_0_eng_3_engtype_3D").unwrap();
        assert_eq!((e.pid, e.id, e.engtype), (1234, (0, 0xC9D3, 0, 3), "3D"));
        let e = parse_engine("pid_7_luid_0x0_0x1_phys_1_eng_5_engtype_VideoDecode").unwrap();
        assert_eq!((e.pid, e.id, e.engtype), (7, (0, 1, 1, 5), "VideoDecode"));
        // Kinds with underscores and spaces stay whole.
        let e = parse_engine("pid_9_luid_0x0_0x1_phys_0_eng_7_engtype_Compute_1").unwrap();
        assert_eq!((e.id, e.engtype), ((0, 1, 0, 7), "Compute_1"));
        let e = parse_engine("pid_9_luid_0x0_0x1_phys_0_eng_8_engtype_High Priority 3D").unwrap();
        assert_eq!(e.engtype, "High Priority 3D");
        let e = parse_engine("pid_9_luid_0x0_0x1_phys_0_eng_8").unwrap();
        assert_eq!(e.engtype, "");
        for bad in [
            "pid_7_luid_0x0_phys_0_eng_5_engtype_3D",
            "pid_7_luid_0x0_0x1_eng_0_phys_5_engtype_3D",
            "pid_7_luid_zz_0x1_phys_0_eng_5_engtype_3D",
            "pid_x_luid_0x0_0x1_phys_0_eng_5_engtype_3D",
            "_Total",
        ] {
            assert_eq!(parse_engine(bad), None, "{bad}");
        }
    }

    fn tally(items: &[(&str, f64)]) -> Option<Gpu> {
        let mut t = GpuTally::default();
        for (name, v) in items {
            t.add(name, *v);
        }
        t.result()
    }

    #[test]
    fn busiest_engine_sums_processes_and_names_the_top_one() {
        let items = [
            ("pid_1_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 30.0),
            ("pid_2_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 25.0),
            ("pid_1_luid_0x0_0xA_phys_0_eng_1_engtype_Copy", 40.0),
            ("pid_3_luid_0x0_0xA_phys_0_eng_2_engtype_VideoDecode", 90.0),
            ("pid_4_luid_0x0_0xA_phys_0_eng_2_engtype_VideoDecode", 30.0),
        ];
        let g = tally(&items).unwrap();
        assert_eq!(g.percent, 100.0, "capped");
        assert_eq!(g.engine, GpuEngine::VideoDecode);
        assert_eq!(
            g.top,
            Some((3, 90.0)),
            "each process by its own busiest engine"
        );
        // Without the video engine: 3D (55) beats Copy (40); process 1 is at 40 on Copy and
        // 30 on 3D, so 40.
        let g = tally(&items[..3]).unwrap();
        assert_eq!((g.percent, g.engine.clone()), (55.0, GpuEngine::ThreeD));
        assert_eq!(g.top, Some((1, 40.0)));
        // Engines listed but idle: 0 %, nobody on top (not "Not available").
        let g = tally(&[("pid_1_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 0.0)]).unwrap();
        assert_eq!((g.percent, g.top), (0.0, None));
        // PID 0 is not a program.
        let g = tally(&[("pid_0_luid_0x0_0xA_phys_0_eng_0_engtype_3D", 20.0)]).unwrap();
        assert_eq!((g.percent, g.top), (20.0, None));
        // No engine at all: no GPU counters.
        assert_eq!(tally(&[("_Total", 5.0)]), None);
        assert_eq!(tally(&[]), None);
    }

    #[test]
    fn opens_and_reads_without_false_zero() {
        let Some(mut c) = Counters::open() else {
            return; // PDH unavailable on this machine: nothing to check.
        };
        // Right after opening: too soon for a rate.
        let (gpu, disk) = c.sample();
        assert!(!matches!(gpu, Reading::Value(_)));
        assert!(!matches!(disk, Reading::Value(_)));
        std::thread::sleep(MIN_INTERVAL + Duration::from_millis(100));
        let (gpu, disk) = c.sample();
        if let Reading::Value(g) = gpu {
            assert!((0.0..=100.0).contains(&g.percent));
            assert!(g.top.is_none_or(|(_, v)| (0.0..=100.0).contains(&v)));
        }
        if let Reading::Value(d) = disk {
            assert!((0.0..=100.0).contains(&d.busy));
        }
    }
}
