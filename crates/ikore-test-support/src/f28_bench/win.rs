//! Thin Windows bindings for the 0B harnesses (Job Objects, process memory and times,
//! priority, `EcoQoS`). Declared by hand, like the `sky_s15` example does, so the crate
//! takes no new dependency (`F28-Q` is not needed).

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "handles are opaque kernel values owned by the caller; the harness passes live handles only"
)]

use std::ffi::c_void;
use std::io;
use std::time::Duration;

pub type RawHandle = *mut c_void;

const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION: i32 = 1;
const JOB_OBJECT_BASIC_PROCESS_ID_LIST: i32 = 3;
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;
const JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION: i32 = 15;
const CPU_RATE_CONTROL_ENABLE: u32 = 0x1;
const CPU_RATE_CONTROL_HARD_CAP: u32 = 0x4;
const PROCESS_POWER_THROTTLING: i32 = 4;

#[repr(C)]
#[derive(Default)]
struct ProcessMemoryCountersEx {
    cb: u32,
    page_fault_count: u32,
    peak_working_set: usize,
    working_set: usize,
    quota_peak_paged: usize,
    quota_paged: usize,
    quota_peak_non_paged: usize,
    quota_non_paged: usize,
    pagefile: usize,
    peak_pagefile: usize,
    private_usage: usize,
}

#[repr(C)]
#[derive(Default)]
struct MemoryStatusEx {
    length: u32,
    memory_load: u32,
    total_phys: u64,
    avail_phys: u64,
    total_page_file: u64,
    avail_page_file: u64,
    total_virtual: u64,
    avail_virtual: u64,
    avail_extended_virtual: u64,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct FileTime {
    low: u32,
    high: u32,
}

impl FileTime {
    fn as_100ns(self) -> u64 {
        (u64::from(self.high) << 32) | u64::from(self.low)
    }
}

#[repr(C)]
#[derive(Default)]
struct BasicAccounting {
    total_user: i64,
    total_kernel: i64,
    period_user: i64,
    period_kernel: i64,
    page_faults: u32,
    total_processes: u32,
    active_processes: u32,
    terminated_processes: u32,
}

#[repr(C)]
#[derive(Default)]
struct BasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
#[derive(Default)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[repr(C)]
#[derive(Default)]
struct ExtendedLimitInformation {
    basic: BasicLimitInformation,
    io: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[repr(C)]
struct CpuRateControl {
    flags: u32,
    rate: u32,
}

#[repr(C)]
struct PowerThrottlingState {
    version: u32,
    control_mask: u32,
    state_mask: u32,
}

unsafe extern "system" {
    fn K32GetProcessMemoryInfo(
        process: RawHandle,
        counters: *mut ProcessMemoryCountersEx,
        cb: u32,
    ) -> i32;
    fn GlobalMemoryStatusEx(status: *mut MemoryStatusEx) -> i32;
    fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> RawHandle;
    fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
    fn QueryInformationJobObject(
        job: RawHandle,
        class: i32,
        info: *mut c_void,
        length: u32,
        returned: *mut u32,
    ) -> i32;
    fn SetInformationJobObject(job: RawHandle, class: i32, info: *const c_void, length: u32)
    -> i32;
    fn TerminateJobObject(job: RawHandle, exit_code: u32) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> RawHandle;
    fn CloseHandle(handle: RawHandle) -> i32;
    fn GetProcessTimes(
        process: RawHandle,
        creation: *mut FileTime,
        exit: *mut FileTime,
        kernel: *mut FileTime,
        user: *mut FileTime,
    ) -> i32;
    fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    fn GetCurrentProcess() -> RawHandle;
    fn SetPriorityClass(process: RawHandle, class: u32) -> i32;
    fn SetProcessInformation(process: RawHandle, class: i32, info: *const c_void, size: u32)
    -> i32;
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Physical memory right now.
#[derive(Debug, Clone, Copy)]
pub struct MemoryStatus {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

/// System-wide physical memory (the cheap "free RAM" probe of the light mode).
#[must_use]
pub fn memory_status() -> Option<MemoryStatus> {
    let mut status = MemoryStatusEx {
        length: size_of::<MemoryStatusEx>() as u32,
        ..MemoryStatusEx::default()
    };
    // SAFETY: `status` is a valid, correctly sized `MEMORYSTATUSEX` with `length` set.
    let ok = unsafe { GlobalMemoryStatusEx(&raw mut status) };
    (ok != 0).then_some(MemoryStatus {
        total_bytes: status.total_phys,
        available_bytes: status.avail_phys,
    })
}

/// Memory counters of one process.
#[derive(Debug, Clone, Copy)]
pub struct ProcessMemory {
    pub working_set: usize,
    pub private_bytes: usize,
}

/// A process opened with limited query rights (closed on drop).
pub struct ProcessQuery(RawHandle);

impl ProcessQuery {
    /// # Errors
    /// The OS error when the process cannot be opened.
    pub fn open(pid: u32) -> io::Result<Self> {
        // SAFETY: plain call with value arguments; a null result is checked below.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }

    /// `GetProcessMemoryInfo`.
    ///
    /// # Errors
    /// The OS error of the call.
    pub fn memory(&self) -> io::Result<ProcessMemory> {
        memory_of(self.0)
    }

    /// Kernel plus user CPU time (`GetProcessTimes`).
    ///
    /// # Errors
    /// The OS error of the call.
    pub fn cpu_time(&self) -> io::Result<Duration> {
        cpu_time_of(self.0)
    }
}

impl Drop for ProcessQuery {
    fn drop(&mut self) {
        // SAFETY: the handle came from `OpenProcess` and is closed exactly once here.
        unsafe { CloseHandle(self.0) };
    }
}

fn memory_of(handle: RawHandle) -> io::Result<ProcessMemory> {
    let mut counters = ProcessMemoryCountersEx {
        cb: size_of::<ProcessMemoryCountersEx>() as u32,
        ..ProcessMemoryCountersEx::default()
    };
    // SAFETY: `counters` is a valid out structure with `cb` set to its size.
    check(unsafe { K32GetProcessMemoryInfo(handle, &raw mut counters, counters.cb) })?;
    Ok(ProcessMemory {
        working_set: counters.working_set,
        private_bytes: counters.private_usage,
    })
}

fn cpu_time_of(handle: RawHandle) -> io::Result<Duration> {
    let mut creation = FileTime::default();
    let mut exit = FileTime::default();
    let mut kernel = FileTime::default();
    let mut user = FileTime::default();
    // SAFETY: all four out pointers refer to valid `FILETIME`-shaped values.
    check(unsafe {
        GetProcessTimes(
            handle,
            &raw mut creation,
            &raw mut exit,
            &raw mut kernel,
            &raw mut user,
        )
    })?;
    Ok(Duration::from_nanos(
        (kernel.as_100ns() + user.as_100ns()).saturating_mul(100),
    ))
}

/// CPU time consumed so far by this process.
///
/// # Errors
/// The OS error of the call.
pub fn own_cpu_time() -> io::Result<Duration> {
    // SAFETY: `GetCurrentProcess` returns a pseudo handle that needs no closing.
    cpu_time_of(unsafe { GetCurrentProcess() })
}

/// Snapshot of cumulative system CPU times from Win32 `GetSystemTimes` (in 100 ns ticks).
/// Note that Win32 `kernel` includes `idle`, so total CPU time is `kernel + user` and busy CPU
/// time is `(kernel + user) - idle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemCpuTimes {
    pub idle_100ns: u64,
    pub kernel_100ns: u64,
    pub user_100ns: u64,
}

/// Reads cumulative system CPU times via Win32 `GetSystemTimes`.
///
/// # Errors
/// The OS error of the call.
pub fn system_cpu_times() -> io::Result<SystemCpuTimes> {
    let mut idle = FileTime::default();
    let mut kernel = FileTime::default();
    let mut user = FileTime::default();
    // SAFETY: all three out pointers refer to valid `FILETIME`-shaped values.
    check(unsafe { GetSystemTimes(&raw mut idle, &raw mut kernel, &raw mut user) })?;
    Ok(SystemCpuTimes {
        idle_100ns: idle.as_100ns(),
        kernel_100ns: kernel.as_100ns(),
        user_100ns: user.as_100ns(),
    })
}

/// Computes machine-wide busy CPU percentage (`0.0..=100.0`) between two `GetSystemTimes`
/// snapshots.
#[must_use]
pub fn system_cpu_busy_pct(before: SystemCpuTimes, after: SystemCpuTimes) -> f64 {
    let idle = after.idle_100ns.saturating_sub(before.idle_100ns);
    let kernel = after.kernel_100ns.saturating_sub(before.kernel_100ns);
    let user = after.user_100ns.saturating_sub(before.user_100ns);
    let total = kernel.saturating_add(user);
    if total == 0 {
        return 0.0;
    }
    let busy = total.saturating_sub(idle);
    (busy as f64 / total as f64 * 100.0).clamp(0.0, 100.0)
}

/// Samples machine-wide busy CPU percentage over `window` via Win32 `GetSystemTimes`.
///
/// # Errors
/// The OS error of `GetSystemTimes`.
pub fn sample_system_cpu_pct(window: Duration) -> io::Result<f64> {
    let before = system_cpu_times()?;
    std::thread::sleep(window);
    let after = system_cpu_times()?;
    Ok(system_cpu_busy_pct(before, after))
}

/// Windows priority classes used by the 0B background measurements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    Normal,
    BelowNormal,
    Idle,
}

impl Priority {
    fn class(self) -> u32 {
        match self {
            Self::Normal => 0x20,
            Self::BelowNormal => 0x4000,
            Self::Idle => 0x40,
        }
    }
}

/// Sets the priority class of a child process through its std handle.
///
/// # Errors
/// The OS error of the call.
pub fn set_priority(handle: RawHandle, priority: Priority) -> io::Result<()> {
    // SAFETY: `handle` is a live process handle owned by the caller (a `Child`).
    check(unsafe { SetPriorityClass(handle, priority.class()) })
}

/// Turns the execution-speed power throttling (`EcoQoS`) on or off for a process.
///
/// # Errors
/// The OS error of the call.
pub fn set_eco_qos(handle: RawHandle, enabled: bool) -> io::Result<()> {
    let state = PowerThrottlingState {
        version: 1,
        control_mask: 1,
        state_mask: u32::from(enabled),
    };
    // SAFETY: `state` is a valid `PROCESS_POWER_THROTTLING_STATE`; `handle` is live.
    check(unsafe {
        SetProcessInformation(
            handle,
            PROCESS_POWER_THROTTLING,
            (&raw const state).cast(),
            size_of::<PowerThrottlingState>() as u32,
        )
    })
}

/// A Job Object (closed on drop; the processes in it keep running unless terminated).
pub struct Job(RawHandle);

/// Light accounting of a Job Object.
#[derive(Debug, Clone, Copy)]
pub struct JobAccounting {
    pub cpu_time: Duration,
    pub active_processes: u32,
}

impl Job {
    /// # Errors
    /// The OS error when the job cannot be created.
    pub fn create() -> io::Result<Self> {
        // SAFETY: null attributes and null name are documented valid arguments.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }

    /// # Errors
    /// The OS error of the call.
    pub fn assign(&self, process: RawHandle) -> io::Result<()> {
        // SAFETY: both handles are live; the job is owned by `self`.
        check(unsafe { AssignProcessToJobObject(self.0, process) })
    }

    /// The light call: `QueryInformationJobObject(JobObjectBasicAccountingInformation)`.
    ///
    /// # Errors
    /// The OS error of the call.
    pub fn accounting(&self) -> io::Result<JobAccounting> {
        let mut info = BasicAccounting::default();
        // SAFETY: `info` is a valid out buffer of the stated size.
        check(unsafe {
            QueryInformationJobObject(
                self.0,
                JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION,
                (&raw mut info).cast(),
                size_of::<BasicAccounting>() as u32,
                std::ptr::null_mut(),
            )
        })?;
        let ticks = (info.total_user + info.total_kernel).max(0) as u64;
        Ok(JobAccounting {
            cpu_time: Duration::from_nanos(ticks.saturating_mul(100)),
            active_processes: info.active_processes,
        })
    }

    /// `QueryInformationJobObject(JobObjectExtendedLimitInformation)`, returning
    /// `(peak_process_memory_bytes, peak_job_memory_bytes)` as `process_tree.rs` queries today.
    ///
    /// # Errors
    /// The OS error of the call.
    pub fn extended_limits(&self) -> io::Result<(usize, usize)> {
        let mut info = ExtendedLimitInformation::default();
        // SAFETY: `info` is a valid out buffer of the exact Win32 struct size.
        check(unsafe {
            QueryInformationJobObject(
                self.0,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                (&raw mut info).cast(),
                size_of::<ExtendedLimitInformation>() as u32,
                std::ptr::null_mut(),
            )
        })?;
        Ok((info.peak_process_memory_used, info.peak_job_memory_used))
    }

    /// Process ids currently in the job (`JobObjectBasicProcessIdList`).
    ///
    /// # Errors
    /// The OS error of the call.
    pub fn process_ids(&self) -> io::Result<Vec<u32>> {
        // Header: two `u32` (assigned, listed) then `ULONG_PTR` ids.
        let mut buffer = [0usize; 130];
        // SAFETY: `buffer` is writable for `size_of_val(&buffer)` bytes.
        check(unsafe {
            QueryInformationJobObject(
                self.0,
                JOB_OBJECT_BASIC_PROCESS_ID_LIST,
                buffer.as_mut_ptr().cast(),
                size_of_val(&buffer) as u32,
                std::ptr::null_mut(),
            )
        })?;
        let listed = buffer[0] >> 32;
        Ok(buffer[1..]
            .iter()
            .take(listed.min(buffer.len() - 1))
            .map(|&id| id as u32)
            .collect())
    }

    /// Hard CPU cap for the whole job, as a percentage of the whole machine (all cores).
    ///
    /// # Errors
    /// The OS error of the call.
    pub fn set_cpu_hard_cap_percent(&self, percent: u32) -> io::Result<()> {
        let info = CpuRateControl {
            flags: CPU_RATE_CONTROL_ENABLE | CPU_RATE_CONTROL_HARD_CAP,
            rate: percent.clamp(1, 100) * 100,
        };
        // SAFETY: `info` is a valid `JOBOBJECT_CPU_RATE_CONTROL_INFORMATION`.
        check(unsafe {
            SetInformationJobObject(
                self.0,
                JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
                (&raw const info).cast(),
                size_of::<CpuRateControl>() as u32,
            )
        })
    }

    /// Kills every process in the job.
    pub fn terminate(&self) {
        // SAFETY: the job handle is live.
        unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: closed once; processes in the job are not affected by closing the handle.
        unsafe { CloseHandle(self.0) };
    }
}

// SAFETY: a Job Object handle is a kernel object handle usable from any thread.
unsafe impl Send for Job {}
// SAFETY: the queries and updates above are thread-safe kernel calls.
unsafe impl Sync for Job {}

/// Memory of a child process through its std handle (`Child::as_raw_handle`).
///
/// # Errors
/// The OS error of the call.
pub fn memory_of_handle(handle: RawHandle) -> io::Result<ProcessMemory> {
    memory_of(handle)
}

#[cfg(test)]
mod f28_bench_win_tests {
    use super::*;

    #[test]
    fn f28_bench_win_reads_own_memory_and_cpu() {
        let query = ProcessQuery::open(std::process::id()).expect("open self");
        let memory = query.memory().expect("memory");
        assert!(memory.working_set > 0 && memory.private_bytes > 0);
        let before = own_cpu_time().expect("cpu before");
        let after = query.cpu_time().expect("cpu via handle");
        assert!(after >= before);
        let status = memory_status().expect("status");
        assert!(status.total_bytes >= status.available_bytes);
    }

    #[test]
    fn f28_bench_win_an_empty_job_reports_zero_processes() {
        let job = Job::create().expect("job");
        assert_eq!(job.accounting().expect("accounting").active_processes, 0);
        assert!(job.process_ids().expect("ids").is_empty());
        assert_eq!(job.extended_limits().expect("extended limits"), (0, 0));
    }

    #[test]
    fn f28_bench_win_system_cpu_times_and_busy_pct_calculation() {
        let snap = system_cpu_times().expect("GetSystemTimes");
        assert!(snap.kernel_100ns + snap.user_100ns > 0);
        let a = SystemCpuTimes {
            idle_100ns: 100,
            kernel_100ns: 200,
            user_100ns: 100,
        };
        let b = SystemCpuTimes {
            idle_100ns: 160,
            kernel_100ns: 280,
            user_100ns: 120,
        };
        // delta idle = 60, delta kernel = 80, delta user = 20 -> total = 100, busy = 40 -> 40%.
        assert!((system_cpu_busy_pct(a, b) - 40.0).abs() < 1e-9);
        assert!((system_cpu_busy_pct(a, a) - 0.0).abs() < 1e-9);
    }
}
