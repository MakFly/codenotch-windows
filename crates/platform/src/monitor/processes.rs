//! Every process with its CPU time and private memory, from one `NtQuerySystemInformation` call
//! (other users' processes included, without opening them), plus whole-PC CPU and memory.
//!
//! Parts adapted from RustWTM (MIT), see THIRD_PARTY_NOTICES.md

use crate::win::{from_wide, last_error, OwnedHandle};
use codenotch_core::monitor::{Memory, Process, ProcessKey, Reading};
use codenotch_core::{Error, Result};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessInformation,
};
use windows_sys::Win32::Foundation::{FILETIME, NTSTATUS, STATUS_INFO_LENGTH_MISMATCH};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    GetSystemTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

/// `UNICODE_STRING`.
#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

/// `SYSTEM_PROCESS_INFORMATION`: the documented head of each entry (layout as RustWTM's
/// `ntapi.rs`). Followed by one `SYSTEM_THREAD_INFORMATION` per thread, which we skip.
#[repr(C)]
#[allow(dead_code)]
struct SystemProcessInfo {
    next_entry_offset: u32,
    number_of_threads: u32,
    working_set_private_size: i64,
    hard_fault_count: u32,
    number_of_threads_high_watermark: u32,
    cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    image_name: UnicodeString,
    base_priority: i32,
    unique_process_id: *mut c_void,
    inherited_from_unique_process_id: *mut c_void,
    handle_count: u32,
    session_id: u32,
    unique_process_key: usize,
    peak_virtual_size: usize,
    virtual_size: usize,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
    private_page_count: usize,
    read_operation_count: i64,
    write_operation_count: i64,
    other_operation_count: i64,
    read_transfer_count: i64,
    write_transfer_count: i64,
    other_transfer_count: i64,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<SystemProcessInfo>() == 0x100);

/// One entry of the list, before rates.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RawProcess {
    pub key: ProcessKey,
    pub parent_pid: u32,
    pub name: String,
    /// User + kernel time, 100 ns units.
    pub cpu_time: u64,
    pub private_working_set: u64,
}

const INITIAL_BYTES: usize = 512 * 1024;
const SLACK_BYTES: usize = 64 * 1024;
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_ATTEMPTS: usize = 8;

/// Fill `buf` (grown as needed, never past [`MAX_BYTES`]) through `query` and return the number
/// of valid bytes.
fn query_into(
    buf: &mut Vec<u64>,
    mut query: impl FnMut(*mut c_void, u32, &mut u32) -> NTSTATUS,
) -> Result<usize> {
    if buf.is_empty() {
        buf.resize(INITIAL_BYTES / 8, 0);
    }
    let fail = |status: NTSTATUS| {
        Error::other(format!(
            "NtQuerySystemInformation failed (NTSTATUS 0x{:08X})",
            status as u32
        ))
    };
    for _ in 0..MAX_ATTEMPTS {
        let capacity = buf.len() * 8;
        let mut needed = 0u32;
        let status = query(
            buf.as_mut_ptr().cast(),
            u32::try_from(capacity).unwrap_or(u32::MAX),
            &mut needed,
        );
        if status == STATUS_INFO_LENGTH_MISMATCH {
            // The list grows between calls: ask for more than reported.
            let wanted = (needed as usize)
                .max(capacity.saturating_mul(3) / 2)
                .saturating_add(SLACK_BYTES);
            if wanted > MAX_BYTES {
                return Err(fail(status));
            }
            buf.resize(wanted.div_ceil(8), 0);
            continue;
        }
        if status < 0 {
            return Err(fail(status));
        }
        // `needed` is the bytes written; 0 from some versions means "the whole buffer".
        let len = if needed == 0 {
            capacity
        } else {
            needed as usize
        };
        return Ok(len.min(capacity));
    }
    Err(fail(STATUS_INFO_LENGTH_MISMATCH))
}

/// Walk the entries in the first `len` bytes of `buf`, bounds-checked.
fn parse(buf: &[u64], len: usize, out: &mut Vec<RawProcess>) {
    let entry = std::mem::size_of::<SystemProcessInfo>();
    let len = len.min(buf.len() * 8);
    let base = buf.as_ptr().cast::<u8>();
    let mut offset = 0usize;
    loop {
        if offset.checked_add(entry).is_none_or(|end| end > len) || !offset.is_multiple_of(8) {
            break;
        }
        // SAFETY: `offset + entry <= len <= buf bytes` (checked above) and `offset` is 8-aligned,
        // as the struct needs; `buf` is borrowed for the whole read.
        let info = unsafe { &*base.add(offset).cast::<SystemProcessInfo>() };
        let pid = info.unique_process_id as usize as u32;
        if pid != 0 {
            out.push(RawProcess {
                key: ProcessKey {
                    pid,
                    started: info.create_time,
                },
                parent_pid: info.inherited_from_unique_process_id as usize as u32,
                name: image_name(&info.image_name, base, len),
                cpu_time: (info.user_time.max(0) as u64)
                    .saturating_add(info.kernel_time.max(0) as u64),
                private_working_set: info.working_set_private_size.max(0) as u64,
            });
        }
        let next = info.next_entry_offset as usize;
        if next == 0 {
            break;
        }
        // Each entry is at least its head long; anything else is a list we do not understand.
        if next < entry {
            break;
        }
        offset += next;
    }
}

/// The name text, only if it lies inside the valid bytes of the buffer.
fn image_name(name: &UnicodeString, base: *const u8, len: usize) -> String {
    let bytes = usize::from(name.length);
    if name.buffer.is_null() || bytes == 0 {
        return String::new();
    }
    let start = (name.buffer as usize).wrapping_sub(base as usize);
    let inside = start.is_multiple_of(2) && start.checked_add(bytes).is_some_and(|end| end <= len);
    if !inside {
        return String::new();
    }
    // SAFETY: the text lies inside the valid bytes of the buffer (checked above), is 2-aligned,
    // and `length` is in bytes.
    let chars = unsafe { std::slice::from_raw_parts(base.add(start).cast::<u16>(), bytes / 2) };
    String::from_utf16_lossy(chars)
}

fn filetime(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

#[derive(Debug, Clone, Copy)]
struct SystemTimes {
    idle: u64,
    /// Kernel (idle included) + user, all processors: the capacity of the interval.
    total: u64,
}

fn system_times() -> Option<SystemTimes> {
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: three valid out-pointers to FILETIME on our stack.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        log::debug!("monitor: GetSystemTimes failed ({})", last_error());
        return None;
    }
    Some(SystemTimes {
        idle: filetime(idle),
        total: filetime(kernel).saturating_add(filetime(user)),
    })
}

pub(crate) fn memory() -> Reading<Memory> {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a valid MEMORYSTATUSEX with dwLength set, as the call requires.
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        log::debug!("monitor: GlobalMemoryStatusEx failed ({})", last_error());
        return Reading::Unavailable;
    }
    Reading::Value(Memory {
        total: status.ullTotalPhys,
        used: status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
    })
}

/// Full path of the executable, through a query-only handle. Never reads the command line.
fn image_path(pid: u32) -> Option<PathBuf> {
    if pid == 0 || pid == 4 {
        return None;
    }
    // SAFETY: plain open for a query-only handle; null when refused or gone.
    let handle =
        OwnedHandle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
    query_image_path(&handle)
}

/// Full path of the executable of an open process handle.
pub(crate) fn query_image_path(handle: &OwnedHandle) -> Option<PathBuf> {
    for capacity in [1024usize, 32 * 1024] {
        let mut buf = vec![0u16; capacity];
        let mut size = capacity as u32;
        // SAFETY: valid handle; `buf` holds `size` u16s and outlives the call.
        let ok = unsafe {
            QueryFullProcessImageNameW(
                handle.raw(),
                PROCESS_NAME_WIN32,
                buf.as_mut_ptr(),
                &mut size,
            )
        };
        if ok != 0 {
            let len = (size as usize).min(buf.len());
            let path = from_wide(&buf[..len]);
            return (!path.is_empty()).then(|| PathBuf::from(path));
        }
        // Too small: try once with the longest path Windows allows.
        if last_error() != windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER {
            return None;
        }
    }
    None
}

/// Lists processes and turns CPU times into percentages between calls.
#[derive(Default)]
pub(crate) struct ProcessReader {
    // u64 elements keep the buffer 8-byte aligned for the entries.
    buf: Vec<u64>,
    raw: Vec<RawProcess>,
    /// Paths read once per process (failures too); dead processes are evicted.
    paths: HashMap<ProcessKey, Option<PathBuf>>,
    prev_cpu: HashMap<ProcessKey, u64>,
    prev_system: Option<SystemTimes>,
}

impl ProcessReader {
    /// The raw list (no rates, no paths).
    pub(crate) fn list(&mut self) -> Result<&[RawProcess]> {
        let len = query_into(&mut self.buf, |ptr, len, needed| {
            // SAFETY: `ptr` is valid for `len` bytes and outlives the call; `needed` is a valid
            // out-pointer.
            unsafe { NtQuerySystemInformation(SystemProcessInformation, ptr, len, needed) }
        })?;
        self.raw.clear();
        parse(&self.buf, len, &mut self.raw);
        if self.raw.is_empty() {
            return Err(Error::other("NtQuerySystemInformation returned no process"));
        }
        Ok(&self.raw)
    }

    /// Processes with paths and CPU, and the whole-PC CPU (both `None`/Pending on the first
    /// call).
    pub(crate) fn sample(&mut self) -> Result<(Vec<Process>, Reading<f32>)> {
        self.list()?;
        let now = system_times();
        let capacity = match (self.prev_system, now) {
            (Some(a), Some(b)) => Some((b.total.saturating_sub(a.total), a, b)),
            _ => None,
        }
        .filter(|(c, _, _)| *c > 0);
        let pc_cpu = match (capacity, now) {
            (Some((cap, a, b)), _) => {
                let idle = b.idle.saturating_sub(a.idle).min(cap);
                Reading::Value(((cap - idle) as f64 / cap as f64 * 100.0).clamp(0.0, 100.0) as f32)
            }
            (None, None) => Reading::Unavailable,
            (None, Some(_)) => Reading::Pending,
        };

        let mut cpu_now = HashMap::with_capacity(self.raw.len());
        let mut out = Vec::with_capacity(self.raw.len());
        for r in &self.raw {
            let cpu = match (capacity, self.prev_cpu.get(&r.key)) {
                (Some((cap, _, _)), Some(&before)) => Some(
                    (r.cpu_time.saturating_sub(before) as f64 / cap as f64 * 100.0)
                        .clamp(0.0, 100.0) as f32,
                ),
                _ => None,
            };
            cpu_now.insert(r.key, r.cpu_time);
            let path = self
                .paths
                .entry(r.key)
                .or_insert_with(|| image_path(r.key.pid))
                .clone();
            out.push(Process {
                key: r.key,
                parent_pid: r.parent_pid,
                name: r.name.clone(),
                path,
                cpu,
                memory: r.private_working_set,
            });
        }
        self.paths.retain(|k, _| cpu_now.contains_key(k));
        self.prev_cpu = cpu_now;
        if now.is_some() {
            self.prev_system = now;
        }
        Ok((out, pc_cpu))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_a_small_buffer_and_bounds_retries() {
        let mut buf = vec![0u64; 1];
        let mut calls = 0;
        let n = query_into(&mut buf, |_, len, needed| {
            calls += 1;
            if len < 4096 {
                *needed = 4096;
                STATUS_INFO_LENGTH_MISMATCH
            } else {
                *needed = 100;
                0
            }
        })
        .unwrap();
        assert_eq!((calls, n), (2, 100));

        let mut buf = Vec::new();
        let mut calls = 0;
        let err = query_into(&mut buf, |_, _, needed| {
            calls += 1;
            *needed = 0;
            STATUS_INFO_LENGTH_MISMATCH
        });
        assert!(err.is_err());
        assert!(calls <= MAX_ATTEMPTS);
        assert!(buf.len() * 8 <= MAX_BYTES + SLACK_BYTES);
    }

    #[test]
    fn parse_stops_on_truncated_or_bad_lists() {
        let mut out = Vec::new();
        // Shorter than one entry: nothing read.
        parse(&[0u64; 4], 32, &mut out);
        assert!(out.is_empty());
        // One entry whose next offset points past the end, and a name outside the buffer.
        let mut buf = vec![0u64; 0x100 / 8];
        // SAFETY: the buffer is exactly one entry long and 8-aligned.
        let info = unsafe { &mut *buf.as_mut_ptr().cast::<SystemProcessInfo>() };
        info.next_entry_offset = 0x100;
        info.unique_process_id = 1234usize as *mut c_void;
        info.create_time = 42;
        info.working_set_private_size = 4096;
        info.image_name.length = 8;
        info.image_name.buffer = 0x10usize as *mut u16;
        parse(&buf, 0x100, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].key,
            ProcessKey {
                pid: 1234,
                started: 42
            }
        );
        assert_eq!(out[0].name, "", "name outside the buffer is not read");
        assert_eq!(out[0].private_working_set, 4096);
    }

    #[test]
    fn lists_own_process_with_memory_and_path() {
        let mut reader = ProcessReader::default();
        let (procs, cpu) = reader.sample().unwrap();
        assert!(cpu.is_pending(), "no false 0 on the first sample");
        let me = procs
            .iter()
            .find(|p| p.key.pid == std::process::id())
            .expect("own process listed");
        assert!(me.memory > 0);
        assert!(me.cpu.is_none());
        assert!(!me.name.is_empty());
        let path = me.path.as_ref().expect("own path readable");
        assert!(path.is_absolute());
        assert!(procs.iter().any(|p| p.key.pid == 4));
        assert!(!procs.iter().any(|p| p.key.pid == 0), "idle is left out");

        // Burn a little CPU so the second sample has something to show.
        let t = std::time::Instant::now();
        let mut x = 0u64;
        while t.elapsed() < std::time::Duration::from_millis(200) {
            x = x.wrapping_mul(31).wrapping_add(7);
        }
        std::hint::black_box(x);
        let (procs, cpu) = reader.sample().unwrap();
        assert!(cpu.value().is_some_and(|v| (0.0..=100.0).contains(v)));
        let me = procs
            .iter()
            .find(|p| p.key.pid == std::process::id())
            .unwrap();
        assert!(me.cpu.is_some_and(|v| v > 0.0 && v <= 100.0));
        assert!(procs.iter().filter(|p| p.cpu.is_some()).count() > 10);
    }

    #[test]
    fn memory_totals() {
        let m = memory();
        let m = m.value().expect("GlobalMemoryStatusEx");
        assert!(m.total > 0 && m.used > 0 && m.used <= m.total);
    }
}
