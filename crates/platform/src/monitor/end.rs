//! Ending processes safely.
//!
//! In order, for each [`ProcessKey`] the confirmation dialog froze:
//! 1. PID 0, PID 4 and our own process are refused before anything is opened.
//! 2. The process is opened with `PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION`, and its
//!    start time is compared **through that same handle**: a PID reused by a later process is
//!    left alone (the handle pins the process, so the PID cannot change hands in between).
//! 3. `IsProcessCritical` refuses anything Windows cannot live without; if that call fails, the
//!    process is refused too. Core Windows names and CodeNotch are refused as well (the page
//!    already hides "End" for them; this is a second line).
//! 4. `TerminateProcess` on that handle. Child processes are left running.
//!
//! Only API names and error codes are logged, never names or paths.

use super::processes::query_image_path;
use crate::win::{last_error, OwnedHandle};
use codenotch_core::monitor::{is_protected_name, EndOutcome, ProcessKey};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, FILETIME, STILL_ACTIVE,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, IsProcessCritical, OpenProcess, TerminateProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};

/// Exit code given to ended processes (as Task Manager uses).
const EXIT_CODE: u32 = 1;

/// End each target; outcomes in the same order.
pub fn end(targets: &[ProcessKey]) -> Vec<(ProcessKey, EndOutcome)> {
    targets.iter().map(|&k| (k, end_one(k))).collect()
}

/// What the checks before `TerminateProcess` decided. `None`: go ahead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Checks {
    same_start: bool,
    alive: bool,
    /// `Err(code)` when `IsProcessCritical` failed.
    critical: Result<bool, u32>,
    protected_name: bool,
}

fn verdict(c: Checks) -> Option<EndOutcome> {
    if !c.same_start || !c.alive {
        return Some(EndOutcome::AlreadyGone);
    }
    match c.critical {
        Ok(false) => {}
        // Refuse rather than risk ending a critical process.
        Ok(true) | Err(_) => return Some(EndOutcome::Critical),
    }
    if c.protected_name {
        return Some(EndOutcome::Protected);
    }
    None
}

/// Refused before anything is opened.
fn refused_pid(pid: u32) -> bool {
    pid == 0 || pid == 4 || pid == std::process::id()
}

fn open_error(code: u32) -> EndOutcome {
    match code {
        // A PID that no longer exists.
        ERROR_INVALID_PARAMETER => EndOutcome::AlreadyGone,
        ERROR_ACCESS_DENIED => EndOutcome::AccessDenied,
        other => EndOutcome::Failed(other),
    }
}

fn filetime(ft: FILETIME) -> i64 {
    ((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) as i64
}

fn still_running(handle: &OwnedHandle) -> bool {
    let mut code = 0u32;
    // SAFETY: valid process handle with query rights; valid out-pointer.
    let ok = unsafe { GetExitCodeProcess(handle.raw(), &mut code) };
    ok != 0 && code == STILL_ACTIVE as u32
}

fn end_one(key: ProcessKey) -> EndOutcome {
    if refused_pid(key.pid) {
        return EndOutcome::Protected;
    }
    // SAFETY: plain open; null when refused or gone, the reason in GetLastError.
    let raw = unsafe {
        OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            key.pid,
        )
    };
    let Some(handle) = OwnedHandle::new(raw) else {
        let code = last_error();
        log::info!("monitor: OpenProcess failed ({code})");
        return open_error(code);
    };

    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: valid handle with query rights; four valid out-pointers.
    let ok = unsafe {
        GetProcessTimes(
            handle.raw(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        let code = last_error();
        log::info!("monitor: GetProcessTimes failed ({code})");
        return EndOutcome::Failed(code);
    }

    let mut critical: windows_sys::core::BOOL = 0;
    // SAFETY: valid handle with query rights; valid out-pointer.
    let critical = if unsafe { IsProcessCritical(handle.raw(), &mut critical) } != 0 {
        Ok(critical != 0)
    } else {
        let code = last_error();
        log::info!("monitor: IsProcessCritical failed ({code})");
        Err(code)
    };
    let protected_name = query_image_path(&handle)
        .as_deref()
        .and_then(std::path::Path::file_name)
        .is_some_and(|f| is_protected_name(&f.to_string_lossy()));

    let checks = Checks {
        same_start: filetime(created) == key.started,
        alive: still_running(&handle),
        critical,
        protected_name,
    };
    if let Some(outcome) = verdict(checks) {
        return outcome;
    }

    // SAFETY: valid handle opened with PROCESS_TERMINATE, verified above to be the target.
    if unsafe { TerminateProcess(handle.raw(), EXIT_CODE) } != 0 {
        return EndOutcome::Ended;
    }
    let code = last_error();
    log::info!("monitor: TerminateProcess failed ({code})");
    if !still_running(&handle) {
        EndOutcome::AlreadyGone
    } else if code == ERROR_ACCESS_DENIED {
        EndOutcome::AccessDenied
    } else {
        EndOutcome::Failed(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::processes::ProcessReader;
    use std::os::windows::process::CommandExt;
    use std::time::{Duration, Instant};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// A child this test started; killed on drop if still running.
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn spawn_ping() -> Child {
        Child(
            std::process::Command::new("ping")
                .args(["-n", "60", "127.0.0.1"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .expect("spawn ping"),
        )
    }

    /// The key of a process this test started, from the system list.
    fn key_of(pid: u32) -> ProcessKey {
        let mut reader = ProcessReader::default();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(r) = reader.list().unwrap().iter().find(|r| r.key.pid == pid) {
                return r.key;
            }
            assert!(Instant::now() < deadline, "child not listed");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_exit(child: &mut Child) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if child.0.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn ends_a_child_the_test_started() {
        let mut child = spawn_ping();
        let key = key_of(child.0.id());
        let out = end(&[key]);
        assert_eq!(out, vec![(key, EndOutcome::Ended)]);
        assert!(wait_exit(&mut child), "child ended");
        // Gone now: a second attempt does not end anything else.
        assert_eq!(end_one(key), EndOutcome::AlreadyGone);
    }

    #[test]
    fn wrong_start_time_is_refused_and_child_lives() {
        let mut child = spawn_ping();
        let key = key_of(child.0.id());
        let wrong = ProcessKey {
            pid: key.pid,
            started: key.started - 1,
        };
        assert_eq!(end_one(wrong), EndOutcome::AlreadyGone);
        std::thread::sleep(Duration::from_millis(200));
        assert!(child.0.try_wait().unwrap().is_none(), "child still alive");
        // The test ends its own child.
        assert_eq!(end_one(key), EndOutcome::Ended);
        assert!(wait_exit(&mut child));
    }

    #[test]
    fn own_process_and_system_are_refused_without_opening() {
        let own = ProcessKey {
            pid: std::process::id(),
            started: 0,
        };
        let system = ProcessKey { pid: 4, started: 0 };
        let idle = ProcessKey { pid: 0, started: 0 };
        for k in [own, system, idle] {
            assert_eq!(end_one(k), EndOutcome::Protected);
        }
    }

    #[test]
    fn verdict_refuses_critical_and_unknown_critical() {
        let ok = Checks {
            same_start: true,
            alive: true,
            critical: Ok(false),
            protected_name: false,
        };
        assert_eq!(verdict(ok), None);
        assert_eq!(
            verdict(Checks {
                critical: Ok(true),
                ..ok
            }),
            Some(EndOutcome::Critical)
        );
        assert_eq!(
            verdict(Checks {
                critical: Err(5),
                ..ok
            }),
            Some(EndOutcome::Critical)
        );
        assert_eq!(
            verdict(Checks {
                same_start: false,
                critical: Ok(true),
                ..ok
            }),
            Some(EndOutcome::AlreadyGone)
        );
        assert_eq!(
            verdict(Checks { alive: false, ..ok }),
            Some(EndOutcome::AlreadyGone)
        );
        assert_eq!(
            verdict(Checks {
                protected_name: true,
                ..ok
            }),
            Some(EndOutcome::Protected)
        );
    }

    #[test]
    fn open_errors_are_told_apart() {
        assert_eq!(open_error(ERROR_INVALID_PARAMETER), EndOutcome::AlreadyGone);
        assert_eq!(open_error(ERROR_ACCESS_DENIED), EndOutcome::AccessDenied);
        assert_eq!(open_error(1234), EndOutcome::Failed(1234));
        // A PID that does not exist (PIDs are multiples of 4).
        assert_eq!(
            end_one(ProcessKey {
                pid: 0xFFFF_FFF1,
                started: 0
            }),
            EndOutcome::AlreadyGone
        );
    }
}
