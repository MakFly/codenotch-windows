//! Bytes per second over the hardware network adapters (`GetIfTable2`) and listening TCP ports
//! for IPv4 and IPv6 (`GetExtendedTcpTable`).
//!
//! Parts adapted from RustWTM (MIT), see THIRD_PARTY_NOTICES.md

use codenotch_core::monitor::{Listener, Network, Reach, Reading};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Instant;
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetExtendedTcpTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2,
    MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
    TCP_TABLE_OWNER_PID_LISTENER,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;
/// `InterfaceAndOperStatusFlags` bits.
const HARDWARE_INTERFACE: u8 = 0x01;
const FILTER_INTERFACE: u8 = 0x02;

/// Received and sent byte counters per adapter (by LUID) of the hardware adapters that are up.
fn adapter_counters(out: &mut HashMap<u64, (u64, u64)>) -> bool {
    out.clear();
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: valid out-pointer; on success the table is freed below with FreeMibTable.
    let status = unsafe { GetIfTable2(&mut table) };
    if status != NO_ERROR || table.is_null() {
        log::debug!("monitor: GetIfTable2 failed ({status})");
        return false;
    }
    // SAFETY: GetIfTable2 succeeded: `table` points to NumEntries rows laid out from `Table`.
    // The rows are only read before FreeMibTable.
    unsafe {
        let count = (*table).NumEntries as usize;
        let rows = std::ptr::addr_of!((*table).Table).cast::<MIB_IF_ROW2>();
        for i in 0..count {
            let row = &*rows.add(i);
            let flags = row.InterfaceAndOperStatusFlags._bitfield;
            if flags & HARDWARE_INTERFACE == 0
                || flags & FILTER_INTERFACE != 0
                || row.OperStatus != IfOperStatusUp
            {
                continue;
            }
            out.insert(row.InterfaceLuid.Value, (row.InOctets, row.OutOctets));
        }
        FreeMibTable(table.cast());
    }
    true
}

/// Bytes moved since `before`, per adapter, saturating. An adapter that just appeared counts
/// nothing (its counters run since boot); one that went away counts nothing either.
fn moved(before: &HashMap<u64, (u64, u64)>, now: &HashMap<u64, (u64, u64)>) -> (u64, u64) {
    now.iter()
        .filter_map(|(luid, &(rx, tx))| {
            let &(rx0, tx0) = before.get(luid)?;
            Some((rx.saturating_sub(rx0), tx.saturating_sub(tx0)))
        })
        .fold((0u64, 0u64), |(a, b), (rx, tx)| {
            (a.saturating_add(rx), b.saturating_add(tx))
        })
}

/// Received and sent bytes per adapter LUID.
type AdapterBytes = HashMap<u64, (u64, u64)>;

/// Network rates between calls.
#[derive(Default)]
pub(crate) struct NetReader {
    prev: Option<(Instant, AdapterBytes)>,
    spare: AdapterBytes,
}

impl NetReader {
    pub(crate) fn sample(&mut self) -> Reading<Network> {
        let mut now = std::mem::take(&mut self.spare);
        if !adapter_counters(&mut now) {
            self.prev = None;
            return Reading::Unavailable;
        }
        let at = Instant::now();
        let reading = match &self.prev {
            Some((t0, before)) => {
                let secs = at.duration_since(*t0).as_secs_f64();
                if secs > 0.0 {
                    let (rx, tx) = moved(before, &now);
                    Reading::Value(Network {
                        received: (rx as f64 / secs) as u64,
                        sent: (tx as f64 / secs) as u64,
                    })
                } else {
                    Reading::Pending
                }
            }
            None => Reading::Pending,
        };
        if let Some((_, old)) = self.prev.replace((at, now)) {
            self.spare = old;
        }
        reading
    }
}

/// Read a TCP listener table of `family` into `buf`; returns the valid bytes.
fn tcp_table(family: u32, buf: &mut Vec<u64>) -> Option<usize> {
    let mut size = u32::try_from(buf.len() * 8).unwrap_or(u32::MAX);
    // The table can grow between the size query and the read: retry a few times.
    for _ in 0..4 {
        let ptr = if buf.is_empty() {
            std::ptr::null_mut()
        } else {
            buf.as_mut_ptr().cast()
        };
        // SAFETY: `ptr` is null with `size` 0, or `buf` holding `size` bytes.
        let ret = unsafe {
            GetExtendedTcpTable(ptr, &mut size, 0, family, TCP_TABLE_OWNER_PID_LISTENER, 0)
        };
        match ret {
            NO_ERROR if !buf.is_empty() => return Some((size as usize).min(buf.len() * 8)),
            NO_ERROR => return Some(0),
            ERROR_INSUFFICIENT_BUFFER => {
                let want = (size as usize).saturating_add(4096);
                if want > 16 * 1024 * 1024 {
                    return None;
                }
                buf.resize(want.div_ceil(8), 0);
                size = (buf.len() * 8) as u32;
            }
            other => {
                log::debug!("monitor: GetExtendedTcpTable failed ({other})");
                return None;
            }
        }
    }
    None
}

/// `count` rows of `R` after a u32 count at `head`, bounded by `len` valid bytes.
fn rows<R: Copy>(buf: &[u64], len: usize, head: usize) -> Vec<R> {
    let len = len.min(buf.len() * 8);
    if len < 4 {
        return Vec::new();
    }
    let declared = (buf[0] & 0xFFFF_FFFF) as u32 as usize;
    let row = std::mem::size_of::<R>();
    let count = declared.min(len.saturating_sub(head) / row);
    // SAFETY: `count` rows fit in the valid bytes after `head`; `buf` is 8-aligned and `head` is
    // the field offset of the row array, so rows are aligned as the table lays them out.
    unsafe {
        std::slice::from_raw_parts(buf.as_ptr().cast::<u8>().add(head).cast::<R>(), count).to_vec()
    }
}

/// Listening TCP ports for IPv4 and IPv6, merged and sorted. `None` when neither table could be
/// read.
pub(crate) fn listeners(buf: &mut Vec<u64>) -> Option<Vec<Listener>> {
    let mut raw: Vec<(u16, IpAddr, u32)> = Vec::new();
    let mut any = false;
    if let Some(len) = tcp_table(AF_INET, buf) {
        any = true;
        let head = std::mem::offset_of!(MIB_TCPTABLE_OWNER_PID, table);
        for r in rows::<MIB_TCPROW_OWNER_PID>(buf, len, head) {
            // Port: network byte order in the low 16 bits. Address: network order bytes.
            let port = u16::from_be(r.dwLocalPort as u16);
            let addr = IpAddr::V4(Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()));
            raw.push((port, addr, r.dwOwningPid));
        }
    }
    if let Some(len) = tcp_table(AF_INET6, buf) {
        any = true;
        let head = std::mem::offset_of!(MIB_TCP6TABLE_OWNER_PID, table);
        for r in rows::<MIB_TCP6ROW_OWNER_PID>(buf, len, head) {
            let port = u16::from_be(r.dwLocalPort as u16);
            let addr = IpAddr::V6(Ipv6Addr::from(r.ucLocalAddr));
            raw.push((port, addr, r.dwOwningPid));
        }
    }
    any.then(|| merge(raw))
}

fn is_loopback(addr: &IpAddr) -> bool {
    match addr {
        IpAddr::V4(a) => a.is_loopback(),
        IpAddr::V6(a) => a.is_loopback() || a.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
    }
}

/// How exposed an address is, for picking the one a merged row shows.
fn exposure(addr: &IpAddr) -> u8 {
    if addr.is_unspecified() {
        3
    } else if !is_loopback(addr) {
        2
    } else {
        1
    }
}

/// One row per (port, pid): reachable from the network if any of its addresses is; shows the
/// most exposed address (IPv4 first on a tie).
fn merge(raw: Vec<(u16, IpAddr, u32)>) -> Vec<Listener> {
    let mut by: HashMap<(u16, u32), Listener> = HashMap::new();
    for (port, address, pid) in raw {
        let reach = if is_loopback(&address) {
            Reach::ThisPc
        } else {
            Reach::Network
        };
        by.entry((port, pid))
            .and_modify(|l| {
                if reach == Reach::Network {
                    l.reach = Reach::Network;
                }
                if exposure(&address) > exposure(&l.address) {
                    l.address = address;
                }
            })
            .or_insert(Listener {
                port,
                address,
                pid,
                reach,
            });
    }
    let mut out: Vec<Listener> = by.into_values().collect();
    out.sort_by_key(|l| (l.port, l.pid));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_adapter_counts_nothing_and_deltas_saturate() {
        let before = HashMap::from([(1u64, (1000u64, 500u64)), (2, (50, 50))]);
        let now = HashMap::from([
            (1u64, (1600u64, 400u64)),   // counter went back: 0
            (3, (9_000_000, 9_000_000)), // new adapter: not counted
        ]);
        assert_eq!(moved(&before, &now), (600, 0));
    }

    #[test]
    fn network_starts_pending() {
        let mut net = NetReader::default();
        let first = net.sample();
        assert!(first.is_pending() || first.is_unavailable());
        std::thread::sleep(std::time::Duration::from_millis(50));
        let second = net.sample();
        if !first.is_unavailable() {
            assert!(second.value().is_some());
        }
    }

    #[test]
    fn merge_v4_v6_rows() {
        let l = merge(vec![
            (3000, "127.0.0.1".parse().unwrap(), 10),
            (3000, "::".parse().unwrap(), 10),
            (5000, "127.0.0.1".parse().unwrap(), 11),
            (5000, "::1".parse().unwrap(), 11),
            (80, "192.168.1.2".parse().unwrap(), 12),
            (3000, "127.0.0.1".parse().unwrap(), 13),
        ]);
        assert_eq!(l.len(), 4);
        assert_eq!((l[0].port, l[0].reach), (80, Reach::Network));
        let a = l.iter().find(|x| x.port == 3000 && x.pid == 10).unwrap();
        assert_eq!(a.reach, Reach::Network);
        assert!(a.address.is_unspecified());
        let b = l.iter().find(|x| x.port == 5000).unwrap();
        assert_eq!(b.reach, Reach::ThisPc);
        assert_eq!(b.address, "127.0.0.1".parse::<IpAddr>().unwrap());
        let c = l.iter().find(|x| x.port == 3000 && x.pid == 13).unwrap();
        assert_eq!(c.reach, Reach::ThisPc);
    }

    #[test]
    fn finds_own_loopback_listener() {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        let mut buf = Vec::new();
        let all = listeners(&mut buf).expect("listener table");
        let mine = all
            .iter()
            .find(|l| l.port == port && l.pid == std::process::id())
            .expect("own listener found");
        assert_eq!(mine.reach, Reach::ThisPc);
        assert_eq!(mine.address, IpAddr::V4(Ipv4Addr::LOCALHOST));
        // Reusing the buffer works.
        assert!(listeners(&mut buf).is_some());
        drop(socket);
    }
}
