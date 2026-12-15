//! Native OS resource probes and process-identity helpers (`I38`, `I39`, `I40`).
//!
//! All Windows measurements use Win32 APIs directly (`GlobalMemoryStatusEx`,
//! `QueryInformationJobObject`, `GetProcessMemoryInfo`, `GetProcessTimes`,
//! `CreateToolhelp32Snapshot`). Never spawns PowerShell or queries WMI.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::process_tree::ProcessTreeJob;

/// Memory metric shown in the resource-manager header (`I38`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryMetric {
    #[default]
    WorkingSet,
    PrivateBytes,
}

impl MemoryMetric {
    pub fn header_label(self) -> &'static str {
        match self {
            Self::WorkingSet => "Working set",
            Self::PrivateBytes => "Private bytes",
        }
    }
}

/// System-wide physical memory snapshot (`GlobalMemoryStatusEx`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SystemMemory {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

/// Revalidation identity captured during resource inspection (`I40`, `N120`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub creation_time_100ns: u64,
    pub execution_id: String,
    pub agent_id: Option<String>,
}

/// Live OS identity read back before terminating a process (`I40`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OsProcessIdentity {
    pub pid: u32,
    pub creation_time_100ns: u64,
    pub alive: bool,
}

/// One process entry from a Job Object or `CreateToolhelp32Snapshot` scan (`I38`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawProcessEntry {
    pub pid: u32,
    pub parent_pid: u32,
    pub exe_name: String,
    pub creation_time_100ns: u64,
    pub cpu_time_100ns: u64,
    pub working_set_bytes: u64,
    pub private_bytes: u64,
}

/// Light per-Job-Object sample used continuously for admission (`I38`, `I39`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct JobLightSample {
    pub active_processes: u32,
    pub total_processes: u32,
    pub total_cpu_100ns: u64,
    pub working_set_bytes: u64,
    pub private_bytes: u64,
    pub pid_count: usize,
}

/// Detailed per-Job-Object sample collected only while a subscriber holds `ResourceView` (`I39`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct JobDetailedSample {
    pub light: JobLightSample,
    pub processes: Vec<RawProcessEntry>,
}

/// Computes CPU usage percent from two cumulative 100 ns CPU readings (`I38`).
///
/// One full core equals `100.0%`; the result is capped at `logical_cores * 100.0` so scheduler
/// clock quantization or exiting children never produce values above machine capacity.
#[must_use]
pub fn compute_cpu_percent(
    prev_cpu_100ns: u64,
    curr_cpu_100ns: u64,
    elapsed: Duration,
    logical_cores: u32,
) -> f64 {
    if elapsed.is_zero() || logical_cores == 0 {
        return 0.0;
    }
    let delta_100ns = curr_cpu_100ns.saturating_sub(prev_cpu_100ns);
    let elapsed_100ns = elapsed.as_secs_f64() * 10_000_000.0;
    if elapsed_100ns <= 0.0 {
        return 0.0;
    }
    let max_pct = f64::from(logical_cores) * 100.0;
    ((delta_100ns as f64 / elapsed_100ns) * 100.0).clamp(0.0, max_pct)
}

/// Walks the process table starting at `root_pid`, returning the root and its valid descendants.
///
/// Any candidate child whose `creation_time_100ns` is strictly earlier than its parent's
/// `creation_time_100ns` is discarded (`I38`): Windows PIDs are reused, so an older process
/// sharing a recycled parent PID is never a genuine descendant.
#[must_use]
pub fn filter_descendants_by_creation_time(
    root_pid: u32,
    entries: &[RawProcessEntry],
) -> Vec<RawProcessEntry> {
    let by_pid: HashMap<u32, &RawProcessEntry> = entries.iter().map(|e| (e.pid, e)).collect();
    let Some(&root) = by_pid.get(&root_pid) else {
        return Vec::new();
    };
    let mut children_by_parent: HashMap<u32, Vec<&RawProcessEntry>> = HashMap::new();
    for entry in entries {
        if entry.pid != entry.parent_pid {
            children_by_parent
                .entry(entry.parent_pid)
                .or_default()
                .push(entry);
        }
    }
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    let mut result = Vec::new();
    visited.insert(root.pid);
    queue.push_back(root);
    while let Some(parent) = queue.pop_front() {
        result.push(parent.clone());
        if let Some(children) = children_by_parent.get(&parent.pid) {
            for &child in children {
                if visited.contains(&child.pid) {
                    continue;
                }
                if child.creation_time_100ns < parent.creation_time_100ns {
                    continue;
                }
                visited.insert(child.pid);
                queue.push_back(child);
            }
        }
    }
    result
}

/// Injectable OS probe boundary so resource monitors and admission policies test deterministically
/// without sleeps or OS timing noise (`I38`, `I39`).
pub trait NativeResourceProbe: Send + Sync {
    fn logical_cores(&self) -> u32;
    fn system_memory(&self) -> io::Result<SystemMemory>;
    fn sample_job_light(&self, job: &ProcessTreeJob) -> io::Result<JobLightSample>;
    fn sample_job_detailed(&self, job: &ProcessTreeJob) -> io::Result<JobDetailedSample>;
    fn sample_process_table(&self) -> io::Result<Vec<RawProcessEntry>>;
    fn read_process_identity(&self, pid: u32) -> io::Result<Option<OsProcessIdentity>>;
}

/// Production OS resource probe.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsResourceProbe;

impl NativeResourceProbe for OsResourceProbe {
    fn logical_cores(&self) -> u32 {
        std::thread::available_parallelism()
            .map(|n| n.get().min(u32::MAX as usize) as u32)
            .unwrap_or(1)
    }

    fn system_memory(&self) -> io::Result<SystemMemory> {
        os::system_memory()
    }

    fn sample_job_light(&self, job: &ProcessTreeJob) -> io::Result<JobLightSample> {
        os::sample_job_light(job)
    }

    fn sample_job_detailed(&self, job: &ProcessTreeJob) -> io::Result<JobDetailedSample> {
        os::sample_job_detailed(job)
    }

    fn sample_process_table(&self) -> io::Result<Vec<RawProcessEntry>> {
        os::sample_process_table()
    }

    fn read_process_identity(&self, pid: u32) -> io::Result<Option<OsProcessIdentity>> {
        os::read_process_identity(pid)
    }
}

/// Snapshot of system-wide CPU times (in 100 ns ticks) from Win32 `GetSystemTimes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SystemCpuTimes {
    pub idle_100ns: u64,
    pub kernel_100ns: u64,
    pub user_100ns: u64,
}

impl SystemCpuTimes {
    #[must_use]
    pub fn busy_percent_since(self, before: Self) -> f64 {
        let idle = self.idle_100ns.saturating_sub(before.idle_100ns);
        let kernel = self.kernel_100ns.saturating_sub(before.kernel_100ns);
        let user = self.user_100ns.saturating_sub(before.user_100ns);
        let total = kernel.saturating_add(user);
        if total == 0 {
            return 0.0;
        }
        let busy = total.saturating_sub(idle);
        (busy as f64 / total as f64 * 100.0).clamp(0.0, 100.0)
    }
}

pub fn read_system_cpu_times() -> io::Result<SystemCpuTimes> {
    os::read_system_cpu_times()
}

#[cfg(windows)]
mod os {
    use super::{
        JobDetailedSample, JobLightSample, OsProcessIdentity, ProcessTreeJob, RawProcessEntry,
        SystemCpuTimes, SystemMemory, io,
    };
    use std::mem::size_of;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use windows_sys::Win32::Foundation::{
        ERROR_NO_MORE_FILES, FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
    };

    fn raw(handle: &OwnedHandle) -> HANDLE {
        handle.as_raw_handle().cast()
    }

    fn filetime_to_100ns(ft: FILETIME) -> u64 {
        (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
    }

    fn open_query(pid: u32) -> io::Result<OwnedHandle> {
        // SAFETY: minimum read-only query rights; null return checked below.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fresh non-null owned handle.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle.cast()) })
    }

    fn read_memory(handle: HANDLE) -> io::Result<(u64, u64)> {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..PROCESS_MEMORY_COUNTERS_EX::default()
        };
        // SAFETY: valid query handle and exact initialized PROCESS_MEMORY_COUNTERS_EX buffer.
        let ok =
            unsafe { K32GetProcessMemoryInfo(handle, (&raw mut counters).cast(), counters.cb) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((counters.WorkingSetSize as u64, counters.PrivateUsage as u64))
    }

    fn read_times(handle: HANDLE) -> io::Result<(u64, u64)> {
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: valid query handle and four initialized FILETIME outputs.
        if unsafe {
            GetProcessTimes(
                handle,
                &raw mut creation,
                &raw mut exit,
                &raw mut kernel,
                &raw mut user,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let total_cpu = filetime_to_100ns(kernel).saturating_add(filetime_to_100ns(user));
        Ok((filetime_to_100ns(creation), total_cpu))
    }

    fn read_exe_name(handle: HANDLE) -> String {
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        // SAFETY: valid query handle, writable UTF-16 buffer with exact capacity in `len`.
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &raw mut len) };
        if ok == 0 || len == 0 {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&full)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&full)
            .to_owned()
    }

    pub(super) fn system_memory() -> io::Result<SystemMemory> {
        let mut status = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..MEMORYSTATUSEX::default()
        };
        // SAFETY: valid MEMORYSTATUSEX with dwLength initialized.
        if unsafe { GlobalMemoryStatusEx(&raw mut status) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(SystemMemory {
            total_bytes: status.ullTotalPhys,
            available_bytes: status.ullAvailPhys,
        })
    }

    pub(super) fn sample_job_light(job: &ProcessTreeJob) -> io::Result<JobLightSample> {
        let accounting = job.basic_accounting()?;
        let pids = job.process_ids().unwrap_or_default();
        let mut working_set_bytes = 0u64;
        let mut private_bytes = 0u64;
        for &pid in &pids {
            if let Ok(handle) = open_query(pid)
                && let Ok((ws, priv_b)) = read_memory(raw(&handle))
            {
                working_set_bytes = working_set_bytes.saturating_add(ws);
                private_bytes = private_bytes.saturating_add(priv_b);
            }
        }
        Ok(JobLightSample {
            active_processes: accounting.active_processes,
            total_processes: accounting.total_processes,
            total_cpu_100ns: accounting.total_cpu_100ns(),
            working_set_bytes,
            private_bytes,
            pid_count: pids.len(),
        })
    }

    pub(super) fn sample_job_detailed(job: &ProcessTreeJob) -> io::Result<JobDetailedSample> {
        let accounting = job.basic_accounting()?;
        let pids = job.process_ids().unwrap_or_default();
        let mut working_set_bytes = 0u64;
        let mut private_bytes = 0u64;
        let mut processes = Vec::with_capacity(pids.len());
        let root_pid = job.root_pid();
        for &pid in &pids {
            let Ok(handle) = open_query(pid) else {
                continue;
            };
            let (ws, priv_b) = read_memory(raw(&handle)).unwrap_or((0, 0));
            let (creation_time_100ns, cpu_time_100ns) = read_times(raw(&handle)).unwrap_or((0, 0));
            let exe_name = read_exe_name(raw(&handle));
            working_set_bytes = working_set_bytes.saturating_add(ws);
            private_bytes = private_bytes.saturating_add(priv_b);
            processes.push(RawProcessEntry {
                pid,
                parent_pid: if pid == root_pid { 0 } else { root_pid },
                exe_name,
                creation_time_100ns,
                cpu_time_100ns,
                working_set_bytes: ws,
                private_bytes: priv_b,
            });
        }
        Ok(JobDetailedSample {
            light: JobLightSample {
                active_processes: accounting.active_processes,
                total_processes: accounting.total_processes,
                total_cpu_100ns: accounting.total_cpu_100ns(),
                working_set_bytes,
                private_bytes,
                pid_count: pids.len(),
            },
            processes,
        })
    }

    pub(super) fn sample_process_table() -> io::Result<Vec<RawProcessEntry>> {
        // SAFETY: process-only snapshot with no input pointers.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: valid fresh snapshot handle uniquely owned here.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot.cast()) };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..PROCESSENTRY32W::default()
        };
        let mut entries = Vec::new();
        // SAFETY: live snapshot handle and initialized PROCESSENTRY32W.
        let mut ok = unsafe { Process32FirstW(raw(&snapshot), &raw mut entry) };
        if ok == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
                return Err(err);
            }
        }
        while ok != 0 {
            let pid = entry.th32ProcessID;
            let parent_pid = entry.th32ParentProcessID;
            let nul = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let exe_name = String::from_utf16_lossy(&entry.szExeFile[..nul]);
            let (creation_time_100ns, cpu_time_100ns, working_set_bytes, private_bytes) =
                if let Ok(handle) = open_query(pid) {
                    let (creation, cpu) = read_times(raw(&handle)).unwrap_or((0, 0));
                    let (ws, priv_b) = read_memory(raw(&handle)).unwrap_or((0, 0));
                    (creation, cpu, ws, priv_b)
                } else {
                    (0, 0, 0, 0)
                };
            entries.push(RawProcessEntry {
                pid,
                parent_pid,
                exe_name,
                creation_time_100ns,
                cpu_time_100ns,
                working_set_bytes,
                private_bytes,
            });
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            // SAFETY: same live snapshot handle and reset PROCESSENTRY32W.
            ok = unsafe { Process32NextW(raw(&snapshot), &raw mut entry) };
            if ok == 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
                    return Err(err);
                }
            }
        }
        Ok(entries)
    }

    pub(super) fn read_process_identity(pid: u32) -> io::Result<Option<OsProcessIdentity>> {
        if pid == 0 {
            return Ok(None);
        }
        // SAFETY: minimum query + synchronize rights; null return checked below.
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        };
        if handle.is_null() {
            return Ok(None);
        }
        // SAFETY: fresh non-null owned handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.cast()) };
        // SAFETY: valid handle with SYNCHRONIZE; zero-timeout wait checks exit without blocking.
        let alive = unsafe { WaitForSingleObject(raw(&handle), 0) } == WAIT_TIMEOUT;
        if !alive {
            return Ok(None);
        }
        let (creation_time_100ns, _) = read_times(raw(&handle))?;
        Ok(Some(OsProcessIdentity {
            pid,
            creation_time_100ns,
            alive: true,
        }))
    }

    pub(super) fn read_system_cpu_times() -> io::Result<SystemCpuTimes> {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: three initialized FILETIME output pointers.
        if unsafe { GetSystemTimes(&raw mut idle, &raw mut kernel, &raw mut user) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(SystemCpuTimes {
            idle_100ns: filetime_to_100ns(idle),
            kernel_100ns: filetime_to_100ns(kernel),
            user_100ns: filetime_to_100ns(user),
        })
    }
}

#[cfg(not(windows))]
mod os {
    use super::{
        JobDetailedSample, JobLightSample, OsProcessIdentity, ProcessTreeJob, RawProcessEntry,
        SystemCpuTimes, SystemMemory, io,
    };

    pub(super) fn system_memory() -> io::Result<SystemMemory> {
        // Parse `/proc/meminfo` on Linux so admission tests on headless Linux CI see real RAM.
        let content = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let mut total_kb = 0u64;
        let mut avail_kb = 0u64;
        for line in content.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                total_kb = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0);
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                avail_kb = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0);
            }
        }
        Ok(SystemMemory {
            total_bytes: total_kb.saturating_mul(1024),
            available_bytes: avail_kb.saturating_mul(1024),
        })
    }

    pub(super) fn sample_job_light(job: &ProcessTreeJob) -> io::Result<JobLightSample> {
        let accounting = job.basic_accounting()?;
        let pids = job.process_ids().unwrap_or_default();
        Ok(JobLightSample {
            active_processes: accounting.active_processes,
            total_processes: accounting.total_processes,
            total_cpu_100ns: accounting.total_cpu_100ns(),
            working_set_bytes: 0,
            private_bytes: 0,
            pid_count: pids.len(),
        })
    }

    pub(super) fn sample_job_detailed(job: &ProcessTreeJob) -> io::Result<JobDetailedSample> {
        let light = sample_job_light(job)?;
        Ok(JobDetailedSample {
            light,
            processes: Vec::new(),
        })
    }

    pub(super) fn sample_process_table() -> io::Result<Vec<RawProcessEntry>> {
        Ok(vec![RawProcessEntry {
            pid: std::process::id(),
            parent_pid: 0,
            exe_name: "ikore".to_owned(),
            creation_time_100ns: 1,
            cpu_time_100ns: 0,
            working_set_bytes: 0,
            private_bytes: 0,
        }])
    }

    pub(super) fn read_process_identity(pid: u32) -> io::Result<Option<OsProcessIdentity>> {
        if pid == 0 {
            return Ok(None);
        }
        let alive = std::path::Path::new(&format!("/proc/{pid}")).exists();
        Ok(alive.then_some(OsProcessIdentity {
            pid,
            creation_time_100ns: 0,
            alive: true,
        }))
    }

    pub(super) fn read_system_cpu_times() -> io::Result<SystemCpuTimes> {
        Ok(SystemCpuTimes::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(pid: u32, parent_pid: u32, creation_time_100ns: u64, name: &str) -> RawProcessEntry {
        RawProcessEntry {
            pid,
            parent_pid,
            exe_name: name.to_owned(),
            creation_time_100ns,
            cpu_time_100ns: 0,
            working_set_bytes: 4096,
            private_bytes: 2048,
        }
    }

    #[test]
    fn job_object_accounting_memory_cpu_cap_and_descendant_creation_time_filter() {
        // CPU calculation caps strictly at logical_cores * 100.0 (I38).
        assert_eq!(
            compute_cpu_percent(100, 100, Duration::from_secs(1), 8),
            0.0
        );
        assert_eq!(compute_cpu_percent(0, 10_000_000, Duration::ZERO, 8), 0.0);
        // 20_000_000 * 100ns = 2 CPU-seconds over 1s wall -> 200% on an 8-core machine.
        let pct = compute_cpu_percent(0, 20_000_000, Duration::from_secs(1), 8);
        assert!((pct - 200.0).abs() < 1e-6, "got {pct}");
        // Spike above 8 cores is capped at 800%.
        let capped = compute_cpu_percent(0, 1_000_000_000, Duration::from_secs(1), 8);
        assert_eq!(capped, 800.0);
        // Underflow on child exit saturates at 0.0.
        assert_eq!(
            compute_cpu_percent(50_000, 10_000, Duration::from_secs(1), 4),
            0.0
        );

        // Header metric label is explicit (I38).
        assert_eq!(MemoryMetric::WorkingSet.header_label(), "Working set");
        assert_eq!(MemoryMetric::PrivateBytes.header_label(), "Private bytes");

        // Descendant filter discards a "child" created BEFORE its parent (reused PID).
        let table = vec![
            entry(100, 1, 5_000, "ikore.exe"),
            entry(200, 100, 4_999, "stale-reused-parent.exe"), // older than parent -> MUST be dropped!
            entry(201, 100, 5_000, "valid-child.exe"),         // same timestamp -> kept
            entry(202, 100, 6_000, "younger-child.exe"),       // newer -> kept
            entry(300, 202, 5_500, "stale-grandchild.exe"),    // older than 202 -> dropped!
            entry(301, 202, 6_500, "valid-grandchild.exe"),    // newer than 202 -> kept
            entry(400, 200, 9_000, "under-stale-child.exe"),   // under dropped branch -> dropped!
        ];
        let descendants = filter_descendants_by_creation_time(100, &table);
        let pids: Vec<u32> = descendants.iter().map(|e| e.pid).collect();
        assert_eq!(pids, vec![100, 201, 202, 301]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_os_probe_reads_memory_identity_and_process_table_natively() {
        let probe = OsResourceProbe;
        assert!(probe.logical_cores() >= 1);
        let mem = probe.system_memory().expect("GlobalMemoryStatusEx");
        assert!(mem.total_bytes > 0);
        assert!(mem.available_bytes <= mem.total_bytes);

        let self_pid = std::process::id();
        let identity = probe
            .read_process_identity(self_pid)
            .expect("read_process_identity")
            .expect("current process alive");
        assert_eq!(identity.pid, self_pid);
        assert!(identity.alive);
        assert!(identity.creation_time_100ns > 0);

        let table = probe.sample_process_table().expect("ToolHelp32Snapshot");
        let self_entry = table
            .iter()
            .find(|e| e.pid == self_pid)
            .expect("self process in snapshot");
        assert!(self_entry.working_set_bytes > 0);
        assert!(self_entry.private_bytes > 0);
        assert_eq!(self_entry.creation_time_100ns, identity.creation_time_100ns);
    }
}
