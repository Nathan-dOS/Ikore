//! Windows child startup and process-tree ownership.
//! Spawn through std/Tokio, assign the still-suspended process, then release its
//! sole initial thread. This is process-tree control, not an OS access sandbox.

use std::fmt;
use std::io;

use tokio::process::{Child, Command};

#[derive(Debug)]
pub enum ProcessTreeSpawnError {
    Spawn(io::Error),
    Control(io::Error),
}

impl ProcessTreeSpawnError {
    /// The underlying Win32 code survives operation-context wrapping.
    pub fn raw_os_error(&self) -> Option<i32> {
        let error = match self {
            Self::Spawn(error) | Self::Control(error) => error,
        };
        let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
        while let Some(error) = source {
            if let Some(code) = error
                .downcast_ref::<io::Error>()
                .and_then(io::Error::raw_os_error)
            {
                return Some(code);
            }
            source = error.source();
        }
        None
    }
}

impl fmt::Display for ProcessTreeSpawnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(error) => write!(f, "Process creation failed: {error}"),
            Self::Control(error) => write!(f, "Process-tree control failed: {error}"),
        }
    }
}

impl std::error::Error for ProcessTreeSpawnError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(match self {
            Self::Spawn(error) | Self::Control(error) => error,
        })
    }
}

impl From<ProcessTreeSpawnError> for io::Error {
    fn from(error: ProcessTreeSpawnError) -> Self {
        let kind = match &error {
            ProcessTreeSpawnError::Spawn(cause) | ProcessTreeSpawnError::Control(cause) => {
                cause.kind()
            }
        };
        // CLI callers may use `?`; preserve the typed distinction in get_ref().
        // The composition runner must match the original enum before conversion.
        io::Error::new(kind, error)
    }
}

#[cfg(windows)]
#[derive(Debug)]
struct OperationError {
    operation: &'static str,
    cause: io::Error,
}

#[cfg(windows)]
impl fmt::Display for OperationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.operation, self.cause)
    }
}

#[cfg(windows)]
impl std::error::Error for OperationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.cause)
    }
}

#[cfg(windows)]
fn operation(operation: &'static str, cause: io::Error) -> io::Error {
    io::Error::new(cause.kind(), OperationError { operation, cause })
}

#[cfg(windows)]
fn last_error(name: &'static str) -> io::Error {
    // Capture GetLastError before RAII closes another handle.
    let cause = io::Error::last_os_error();
    operation(name, cause)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackgroundControl {
    /// Editable machine-wide CPU hard cap percent shared by all background CLIs (`1..=100`, `N153`).
    pub cpu_cap_percent: u32,
    /// Enable Windows `EcoQoS` (`PROCESS_POWER_THROTTLING_EXECUTION_SPEED`).
    pub eco_qos: bool,
    /// Apply `BELOW_NORMAL_PRIORITY_CLASS` to the process and its Job Object.
    pub below_normal_priority: bool,
}

impl Default for BackgroundControl {
    fn default() -> Self {
        Self {
            cpu_cap_percent: 50,
            eco_qos: true,
            below_normal_priority: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessSpawnOptions {
    pub active_process_limit: u32,
    pub background: Option<BackgroundControl>,
}

impl Default for ProcessSpawnOptions {
    fn default() -> Self {
        Self {
            active_process_limit: crate::host_tools::breaker::DEFAULT_LIMIT,
            background: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct JobBasicAccounting {
    pub total_user_100ns: u64,
    pub total_kernel_100ns: u64,
    pub active_processes: u32,
    pub total_processes: u32,
}

impl JobBasicAccounting {
    pub fn total_cpu_100ns(self) -> u64 {
        self.total_user_100ns
            .saturating_add(self.total_kernel_100ns)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppliedBackgroundControl {
    pub priority_class: u32,
    pub eco_qos_enabled: bool,
    pub job_priority_class: Option<u32>,
    pub cpu_rate_control_flags: u32,
    pub cpu_rate_basis_points: u32,
    pub shared_group_used: bool,
}

#[cfg(windows)]
#[must_use = "keep the job until the complete child process tree has exited"]
pub struct ProcessTreeJob {
    handle: std::os::windows::io::OwnedHandle,
    root_pid: u32,
    root_creation_time_100ns: u64,
    used_shared_background_group: bool,
    fallback_background_tracked: bool,
}

#[cfg(not(windows))]
#[must_use = "keep this guard until the child process has exited"]
pub struct ProcessTreeJob {
    root_pid: u32,
    root_creation_time_100ns: u64,
}

impl ProcessTreeJob {
    /// The common wait for host tools and short CLI probes. Interactive
    /// transports also supervise their output readers and report typed errors.
    pub async fn wait_guarded(&self, child: &mut Child) -> io::Result<std::process::ExitStatus> {
        tokio::select! {
            status=child.wait()=>status,
            reason=crate::host_tools::breaker::watch(self)=>{
                self.terminate();
                let _=child.kill().await;
                let _=child.wait().await;
                Err(io::Error::other(reason.to_string()))
            }
        }
    }
}

#[cfg(windows)]
mod win {
    use super::{
        AppliedBackgroundControl, BackgroundControl, Child, Command, JobBasicAccounting,
        ProcessSpawnOptions, ProcessTreeJob, ProcessTreeSpawnError, fmt, io, last_error, operation,
    };
    use std::mem::size_of;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Mutex, OnceLock};

    use windows_sys::Win32::Foundation::{
        ERROR_NO_MORE_FILES, FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_FAILED, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
        JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PRIORITY_CLASS,
        JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION,
        JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicProcessIdList, JobObjectCpuRateControlInformation,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CREATE_SUSPENDED, GetPriorityClass,
        GetProcessId, GetProcessIdOfThread, GetProcessInformation, GetProcessTimes, OpenProcess,
        OpenThread, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, ProcessPowerThrottling,
        ResumeThread, SetPriorityClass, SetProcessInformation, THREAD_QUERY_LIMITED_INFORMATION,
        THREAD_SUSPEND_RESUME, TerminateProcess, WaitForSingleObject,
    };

    const CLEANUP_WAIT_MS: u32 = 5_000;

    static FALLBACK_BACKGROUND_ACTIVE: AtomicU32 = AtomicU32::new(0);

    fn raw(handle: &OwnedHandle) -> HANDLE {
        handle.as_raw_handle().cast()
    }

    fn filetime_to_100ns(ft: FILETIME) -> u64 {
        (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
    }

    pub(crate) fn process_creation_time(process: HANDLE) -> io::Result<u64> {
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: live process handle with query access and initialized FILETIME out pointers.
        if unsafe {
            GetProcessTimes(
                process,
                &raw mut creation,
                &raw mut exit,
                &raw mut kernel,
                &raw mut user,
            )
        } == 0
        {
            return Err(last_error("GetProcessTimes"));
        }
        Ok(filetime_to_100ns(creation))
    }

    fn apply_cpu_hard_cap(job: HANDLE, percent: u32) -> io::Result<()> {
        let clamped = percent.clamp(1, 100);
        let info = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
            ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
            Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 {
                CpuRate: clamped * 100,
            },
        };
        // SAFETY: valid owned job handle and exact Win32 structure size.
        if unsafe {
            SetInformationJobObject(
                job,
                JobObjectCpuRateControlInformation,
                (&raw const info).cast(),
                size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
            )
        } == 0
        {
            return Err(last_error("SetInformationJobObject(cpu_rate_control)"));
        }
        Ok(())
    }

    fn query_cpu_rate_control_raw(job: HANDLE) -> io::Result<(u32, u32)> {
        let mut info = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION::default();
        // SAFETY: valid owned job handle and initialized output structure.
        if unsafe {
            QueryInformationJobObject(
                job,
                JobObjectCpuRateControlInformation,
                (&raw mut info).cast(),
                size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(last_error("QueryInformationJobObject(cpu_rate_control)"));
        }
        // SAFETY: when HARD_CAP is enabled (or default zero), `CpuRate` is the active union arm.
        let rate = unsafe { info.Anonymous.CpuRate };
        Ok((info.ControlFlags, rate))
    }

    /// Shared Job Object holding the combined CPU hard cap for all background CLIs (`N153`).
    /// Individual CLI `ProcessTreeJob`s nest inside it so cancelling one CLI never terminates
    /// sibling background work while all background CLIs share one editable CPU ceiling.
    pub struct BackgroundJobGroup {
        handle: OwnedHandle,
        cpu_cap_percent: AtomicU32,
    }

    impl BackgroundJobGroup {
        pub fn new(cpu_cap_percent: u32) -> io::Result<Self> {
            // SAFETY: unnamed job object, default security.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(last_error("CreateJobObjectW(background_group)"));
            }
            // SAFETY: fresh non-null handle uniquely owned by `OwnedHandle`.
            let handle = unsafe { OwnedHandle::from_raw_handle(handle.cast()) };
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PRIORITY_CLASS;
            limits.BasicLimitInformation.PriorityClass = BELOW_NORMAL_PRIORITY_CLASS;
            // SAFETY: valid owned job handle and exact Win32 structure size.
            if unsafe {
                SetInformationJobObject(
                    raw(&handle),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            } == 0
            {
                return Err(last_error("SetInformationJobObject(background_priority)"));
            }
            let clamped = cpu_cap_percent.clamp(1, 100);
            apply_cpu_hard_cap(raw(&handle), clamped)?;
            Ok(Self {
                handle,
                cpu_cap_percent: AtomicU32::new(clamped),
            })
        }

        pub fn set_cpu_cap_percent(&self, percent: u32) -> io::Result<()> {
            let clamped = percent.clamp(1, 100);
            apply_cpu_hard_cap(raw(&self.handle), clamped)?;
            self.cpu_cap_percent.store(clamped, Ordering::Release);
            Ok(())
        }

        pub fn cpu_cap_percent(&self) -> u32 {
            self.cpu_cap_percent.load(Ordering::Acquire)
        }

        pub fn query_cpu_rate_control(&self) -> io::Result<(u32, u32)> {
            query_cpu_rate_control_raw(raw(&self.handle))
        }

        fn assign_process(&self, process: HANDLE) -> io::Result<()> {
            // SAFETY: owned live job handle and live suspended child handle.
            if unsafe { AssignProcessToJobObject(raw(&self.handle), process) } == 0 {
                return Err(last_error("AssignProcessToJobObject(background_group)"));
            }
            Ok(())
        }
    }

    fn shared_background_group() -> &'static Mutex<Option<BackgroundJobGroup>> {
        static GROUP: OnceLock<Mutex<Option<BackgroundJobGroup>>> = OnceLock::new();
        GROUP.get_or_init(|| Mutex::new(None))
    }

    /// Updates the process-wide shared background Job Object CPU cap (`N153`).
    pub fn set_shared_background_cpu_cap(percent: u32) -> io::Result<()> {
        let mut guard = shared_background_group()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match guard.as_ref() {
            Some(group) => group.set_cpu_cap_percent(percent),
            None => {
                *guard = Some(BackgroundJobGroup::new(percent)?);
                Ok(())
            }
        }
    }

    pub fn query_shared_background_cpu_rate_control() -> io::Result<Option<(u32, u32)>> {
        let guard = shared_background_group()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .as_ref()
            .map(BackgroundJobGroup::query_cpu_rate_control)
            .transpose()
    }

    fn apply_process_eco_qos(process: HANDLE, enabled: bool) -> io::Result<()> {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: if enabled {
                PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            } else {
                0
            },
        };
        // SAFETY: live process handle and exact Win32 struct size.
        if unsafe {
            SetProcessInformation(
                process,
                ProcessPowerThrottling,
                (&raw const state).cast(),
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        } == 0
        {
            return Err(last_error("SetProcessInformation(ProcessPowerThrottling)"));
        }
        Ok(())
    }

    fn query_process_eco_qos(process: HANDLE) -> io::Result<bool> {
        let mut state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: 0,
            StateMask: 0,
        };
        // SAFETY: live process handle and initialized output struct.
        if unsafe {
            GetProcessInformation(
                process,
                ProcessPowerThrottling,
                (&raw mut state).cast(),
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        } == 0
        {
            return Err(last_error("GetProcessInformation(ProcessPowerThrottling)"));
        }
        Ok((state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED) != 0)
    }

    /// Keeps a newly spawned child owned across every fallible pre-resume step.
    /// On panic, direct termination is the pre-assignment fallback; the job is
    /// still owned by the outer frame and closes after this guard is dropped.
    struct PendingChild(Option<Child>);

    impl PendingChild {
        fn child(&self) -> &Child {
            self.0.as_ref().expect("pending child is owned")
        }

        fn terminate_and_wait(&mut self) -> io::Result<()> {
            let Some(mut child) = self.0.take() else {
                return Ok(());
            };
            let Some(handle) = child.raw_handle() else {
                return child.try_wait().and_then(|status| {
                    status
                        .map(|_| ())
                        .ok_or_else(|| io::Error::other("child handle lost before cleanup"))
                });
            };
            let process = handle.cast();
            // SAFETY: Child owns the process handle throughout these synchronous
            // calls. No wait/try_wait consumes it until the raw calls finish.
            let initial = unsafe { WaitForSingleObject(process, 0) };
            match initial {
                WAIT_OBJECT_0 => {}
                WAIT_TIMEOUT => {
                    // SAFETY: the freshly created child handle has terminate access;
                    // only this helper's child is targeted, never a numeric PID.
                    if unsafe { TerminateProcess(process, 1) } == 0 {
                        let failure = last_error("TerminateProcess(cleanup)");
                        // Termination can race a separate termination. Accept only
                        // an actually signalled process, never ERROR_ACCESS_DENIED alone.
                        // SAFETY: Child still owns the same valid process handle.
                        if unsafe { WaitForSingleObject(process, 0) } != WAIT_OBJECT_0 {
                            let _ = child.start_kill();
                            return Err(failure);
                        }
                    }
                }
                WAIT_FAILED => return Err(last_error("WaitForSingleObject(cleanup initial)")),
                other => {
                    return Err(io::Error::other(format!(
                        "unexpected initial cleanup wait {other}"
                    )));
                }
            }
            // SAFETY: same live process handle, bounded wait; no other code has
            // consumed Child and the initial primary thread may still be suspended.
            match unsafe { WaitForSingleObject(process, CLEANUP_WAIT_MS) } {
                WAIT_OBJECT_0 => {
                    // Let Tokio settle its own child state after Win32 confirmed exit.
                    match child
                        .try_wait()
                        .map_err(|e| operation("Child::try_wait(cleanup)", e))?
                    {
                        Some(_) => Ok(()),
                        None => Err(io::Error::other(
                            "Child::try_wait did not confirm signalled child exit",
                        )),
                    }
                }
                WAIT_FAILED => Err(last_error("WaitForSingleObject(cleanup)")),
                WAIT_TIMEOUT => {
                    let _ = child.start_kill();
                    Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "cleanup did not confirm process exit",
                    ))
                }
                other => Err(io::Error::other(format!("unexpected cleanup wait {other}"))),
            }
            // Child's kill_on_drop remains a final fallback. Normal error paths
            // return cleanup failures, rather than reporting successful containment.
        }

        fn release(mut self) -> Child {
            self.0.take().expect("validated child is owned")
        }
    }

    impl Drop for PendingChild {
        fn drop(&mut self) {
            if self.0.is_some() {
                // Drop cannot return an error. Every ordinary error path below
                // calls this explicitly and preserves any cleanup failure.
                let _ = self.terminate_and_wait();
            }
        }
    }

    fn process_handle(child: &Child) -> io::Result<HANDLE> {
        child
            .raw_handle()
            .map(|h| h.cast())
            .ok_or_else(|| io::Error::other("suspended child process handle is unavailable"))
    }

    fn ensure_alive(process: HANDLE) -> io::Result<()> {
        // SAFETY: borrowed from Child; wait with zero timeout never consumes it.
        match unsafe { WaitForSingleObject(process, 0) } {
            WAIT_TIMEOUT => Ok(()),
            WAIT_OBJECT_0 => Err(io::Error::other(
                "suspended process terminated before release",
            )),
            WAIT_FAILED => Err(last_error("WaitForSingleObject(pre-resume)")),
            other => Err(io::Error::other(format!(
                "unexpected pre-resume wait {other}"
            ))),
        }
    }

    fn sole_initial_thread(process: HANDLE) -> io::Result<OwnedHandle> {
        ensure_alive(process)?;
        // SAFETY: borrowed live process handle; required query access comes from
        // std's CreateProcess handle. A zero return is captured immediately.
        let pid = unsafe { GetProcessId(process) };
        if pid == 0 {
            return Err(last_error("GetProcessId"));
        }
        // Only thread snapshot: module/heap snapshots are inappropriate before
        // the suspended child's loader has initialized. PID parameter is ignored
        // by TH32CS_SNAPTHREAD; explicitly filter every entry by owner PID below.
        // SAFETY: thread-only snapshot has no input pointers or child-loader dependency.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(last_error("CreateToolhelp32Snapshot"));
        }
        // SAFETY: successful API returned a fresh owned snapshot handle, not null
        // or INVALID_HANDLE_VALUE. No other owner closes it.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot.cast()) };
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..THREADENTRY32::default()
        };
        // SAFETY: initialized full-size THREADENTRY32 and live snapshot handle.
        let mut found = unsafe { Thread32First(raw(&snapshot), &mut entry) };
        let mut thread_id = None;
        if found == 0 {
            let failure = io::Error::last_os_error();
            if failure.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
                return Err(operation("Thread32First", failure));
            }
        }
        while found != 0 {
            if entry.dwSize < size_of::<THREADENTRY32>() as u32 {
                return Err(io::Error::other(
                    "short THREADENTRY32 cannot establish ownership",
                ));
            }
            if entry.th32OwnerProcessID == pid && thread_id.replace(entry.th32ThreadID).is_some() {
                return Err(io::Error::other(
                    "suspended child has more than one thread; primary is ambiguous",
                ));
            }
            entry.dwSize = size_of::<THREADENTRY32>() as u32;
            // SAFETY: same live snapshot and reset full-size output structure.
            found = unsafe { Thread32Next(raw(&snapshot), &mut entry) };
            if found == 0 {
                let failure = io::Error::last_os_error();
                if failure.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
                    return Err(operation("Thread32Next", failure));
                }
            }
        }
        let tid = thread_id
            .ok_or_else(|| io::Error::other("suspended child's initial thread was not found"))?;
        // SAFETY: OpenThread receives a snapshot identifier, with minimum rights
        // for ownership validation and resume; no debug privilege or inheritance.
        let thread = unsafe {
            OpenThread(
                THREAD_QUERY_LIMITED_INFORMATION | THREAD_SUSPEND_RESUME,
                0,
                tid,
            )
        };
        if thread.is_null() {
            return Err(last_error("OpenThread"));
        }
        // SAFETY: newly opened non-null handle; exactly one owning wrapper.
        let thread = unsafe { OwnedHandle::from_raw_handle(thread.cast()) };
        // Validate the handle, not only the possibly stale snapshot identifier.
        // SAFETY: thread is an owned handle opened with query-limited access.
        let actual_owner = unsafe { GetProcessIdOfThread(raw(&thread)) };
        if actual_owner == 0 {
            return Err(last_error("GetProcessIdOfThread"));
        }
        if actual_owner != pid {
            return Err(io::Error::other("thread handle belongs to another process"));
        }
        ensure_alive(process)?;
        Ok(thread)
    }

    impl Drop for ProcessTreeJob {
        fn drop(&mut self) {
            if self.fallback_background_tracked {
                FALLBACK_BACKGROUND_ACTIVE.fetch_sub(1, Ordering::AcqRel);
            }
        }
    }

    impl ProcessTreeJob {
        fn create(limit: u32, background: Option<BackgroundControl>) -> io::Result<Self> {
            // SAFETY: unnamed job, default security; returned handle is checked
            // before transferring unique ownership to OwnedHandle.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(last_error("CreateJobObjectW"));
            }
            let job = Self {
                // SAFETY: CreateJobObjectW returned a fresh non-null handle;
                // this wrapper is its sole owner and closes it on every path.
                handle: unsafe { OwnedHandle::from_raw_handle(handle.cast()) },
                root_pid: 0,
                root_creation_time_100ns: 0,
                used_shared_background_group: false,
                fallback_background_tracked: false,
            };
            job.limit(limit, background, true)?;
            Ok(job)
        }

        fn limit(
            &self,
            limit: u32,
            background: Option<BackgroundControl>,
            ends_with_guard: bool,
        ) -> io::Result<()> {
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            if ends_with_guard {
                limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            }
            limits.BasicLimitInformation.ActiveProcessLimit = limit;
            if background.is_some_and(|bg| bg.below_normal_priority) {
                limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_PRIORITY_CLASS;
                limits.BasicLimitInformation.PriorityClass = BELOW_NORMAL_PRIORITY_CLASS;
            }
            // SAFETY: exact initialized structure and size, with owned valid job.
            if unsafe {
                SetInformationJobObject(
                    raw(&self.handle),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            } == 0
            {
                return Err(last_error("SetInformationJobObject"));
            }
            Ok(())
        }

        pub fn spawn(command: &mut Command) -> Result<(Child, Self), ProcessTreeSpawnError> {
            Self::spawn_with_limit(command, crate::host_tools::breaker::DEFAULT_LIMIT)
        }
        pub fn spawn_with_limit(
            command: &mut Command,
            limit: u32,
        ) -> Result<(Child, Self), ProcessTreeSpawnError> {
            Self::spawn_with_options(
                command,
                ProcessSpawnOptions {
                    active_process_limit: limit,
                    background: None,
                },
            )
        }
        pub fn spawn_with_options(
            command: &mut Command,
            options: ProcessSpawnOptions,
        ) -> Result<(Child, Self), ProcessTreeSpawnError> {
            Self::spawn_controlled_with_options(command, options, None, |_, _, _| Ok(()))
        }
        pub fn spawn_with_options_and_group(
            command: &mut Command,
            options: ProcessSpawnOptions,
            group: &BackgroundJobGroup,
        ) -> Result<(Child, Self), ProcessTreeSpawnError> {
            Self::spawn_controlled_with_options(command, options, Some(group), |_, _, _| Ok(()))
        }
        #[cfg(test)]
        fn spawn_inner(
            command: &mut Command,
            hook: impl FnOnce(&Child, &Self, &OwnedHandle) -> io::Result<()>,
        ) -> Result<(Child, Self), ProcessTreeSpawnError> {
            Self::spawn_controlled(command, crate::host_tools::breaker::DEFAULT_LIMIT, hook)
        }

        #[cfg(test)]
        fn spawn_controlled(
            command: &mut Command,
            limit: u32,
            before_resume: impl FnOnce(&Child, &Self, &OwnedHandle) -> io::Result<()>,
        ) -> Result<(Child, Self), ProcessTreeSpawnError> {
            Self::spawn_controlled_with_options(
                command,
                ProcessSpawnOptions {
                    active_process_limit: limit,
                    background: None,
                },
                None,
                before_resume,
            )
        }

        /// A process that is asked to leave and not made to: it goes on when this guard or the
        /// app goes away, for it may be writing something of its own. `terminate` still ends it.
        pub fn spawn_to_finish(
            command: &mut Command,
        ) -> Result<(Child, Self), ProcessTreeSpawnError> {
            Self::spawn_owned(
                command,
                ProcessSpawnOptions::default(),
                None,
                false,
                |_, _, _| Ok(()),
            )
        }

        // Private synchronous seam: tests can inspect the actual suspended thread
        // and inject a pre-resume failure without adding authority to callers.
        fn spawn_controlled_with_options(
            command: &mut Command,
            options: ProcessSpawnOptions,
            explicit_group: Option<&BackgroundJobGroup>,
            before_resume: impl FnOnce(&Child, &Self, &OwnedHandle) -> io::Result<()>,
        ) -> Result<(Child, Self), ProcessTreeSpawnError> {
            Self::spawn_owned(command, options, explicit_group, true, before_resume)
        }

        fn spawn_owned(
            command: &mut Command,
            options: ProcessSpawnOptions,
            explicit_group: Option<&BackgroundJobGroup>,
            ends_with_guard: bool,
            before_resume: impl FnOnce(&Child, &Self, &OwnedHandle) -> io::Result<()>,
        ) -> Result<(Child, Self), ProcessTreeSpawnError> {
            // Create/configure the job first; failure cannot leave a child behind.
            let mut job = Self::create(options.active_process_limit, options.background)
                .map_err(ProcessTreeSpawnError::Control)?;
            command.kill_on_drop(ends_with_guard);
            // Private host policy. Do not reconstruct argv, environment or stdio,
            // and do not preserve caller-provided breakaway/debug flags.
            command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
            let child = command.spawn().map_err(ProcessTreeSpawnError::Spawn)?;
            let mut pending = PendingChild(Some(child));
            let controlled = (|| {
                let process = process_handle(pending.child())?;
                ensure_alive(process)?;
                if let Some(bg) = options.background {
                    let group_assigned = if let Some(group) = explicit_group {
                        let _ = group.set_cpu_cap_percent(bg.cpu_cap_percent);
                        group.assign_process(process).is_ok()
                    } else {
                        let mut guard = shared_background_group()
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let group_result = match guard.as_ref() {
                            Some(group) => {
                                let _ = group.set_cpu_cap_percent(bg.cpu_cap_percent);
                                Ok(group)
                            }
                            None => match BackgroundJobGroup::new(bg.cpu_cap_percent) {
                                Ok(created) => {
                                    *guard = Some(created);
                                    Ok(guard.as_ref().expect("initialized background group"))
                                }
                                Err(error) => Err(error),
                            },
                        };
                        match group_result {
                            Ok(group) => group.assign_process(process).is_ok(),
                            Err(_) => false,
                        }
                    };
                    if group_assigned {
                        job.used_shared_background_group = true;
                    } else {
                        // Fallback when nested Job Objects are blocked by an outer launcher job:
                        // divide the background CPU cap across active fallback background CLIs.
                        let active = FALLBACK_BACKGROUND_ACTIVE.fetch_add(1, Ordering::AcqRel) + 1;
                        job.fallback_background_tracked = true;
                        let individual_cap = (bg.cpu_cap_percent / active.max(1)).max(1);
                        apply_cpu_hard_cap(raw(&job.handle), individual_cap)?;
                    }
                }
                // SAFETY: owned job, suspended child process handle with the access
                // rights supplied by CreateProcess. Any failure remains fatal.
                if unsafe { AssignProcessToJobObject(raw(&job.handle), process) } == 0 {
                    return Err(last_error("AssignProcessToJobObject"));
                }
                if let Some(bg) = options.background {
                    if bg.below_normal_priority {
                        // SAFETY: live suspended process handle owned by `pending`.
                        if unsafe { SetPriorityClass(process, BELOW_NORMAL_PRIORITY_CLASS) } == 0 {
                            return Err(last_error("SetPriorityClass(BELOW_NORMAL)"));
                        }
                    }
                    if bg.eco_qos {
                        apply_process_eco_qos(process, true)?;
                    }
                }
                // SAFETY: borrowed live process handle.
                let pid = unsafe { GetProcessId(process) };
                if pid == 0 {
                    return Err(last_error("GetProcessId"));
                }
                job.root_pid = pid;
                job.root_creation_time_100ns = process_creation_time(process)?;
                let primary = sole_initial_thread(process)?;
                before_resume(pending.child(), &job, &primary)
                    .map_err(|e| operation("before_resume", e))?;
                if !ends_with_guard {
                    // Until here a failure still takes the child with the job.
                    job.limit(options.active_process_limit, options.background, false)?;
                }
                ensure_alive(process)?;
                // SAFETY: sole thread of the still-live child was validated by
                // handle. The job is already assigned and remains owned across
                // this call; the production hook cannot run arbitrary code.
                let previous = unsafe { ResumeThread(raw(&primary)) };
                if previous == u32::MAX {
                    return Err(last_error("ResumeThread"));
                }
                if previous != 1 {
                    return Err(io::Error::other(format!(
                        "ResumeThread returned suspend count {previous}, expected 1"
                    )));
                }
                Ok(())
            })();
            if let Err(primary) = controlled {
                let error = match pending.terminate_and_wait() {
                    Ok(()) => primary,
                    Err(cleanup) => {
                        io::Error::new(primary.kind(), CleanupError { primary, cleanup })
                    }
                };
                return Err(ProcessTreeSpawnError::Control(error));
            }
            Ok((pending.release(), job))
        }

        pub fn root_pid(&self) -> u32 {
            self.root_pid
        }

        pub fn root_creation_time_100ns(&self) -> u64 {
            self.root_creation_time_100ns
        }

        pub fn used_shared_background_group(&self) -> bool {
            self.used_shared_background_group
        }

        pub fn is_root_alive(&self) -> bool {
            if self.root_pid == 0 {
                return false;
            }
            // SAFETY: minimum query + synchronize rights for liveness and creation-time check.
            let handle = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                    0,
                    self.root_pid,
                )
            };
            if handle.is_null() {
                return false;
            }
            // SAFETY: fresh non-null owned handle.
            let handle = unsafe { OwnedHandle::from_raw_handle(handle.cast()) };
            // SAFETY: `handle` is a valid process handle opened with `PROCESS_SYNCHRONIZE`.
            let still_running = unsafe { WaitForSingleObject(raw(&handle), 0) } == WAIT_TIMEOUT;
            if !still_running {
                return false;
            }
            process_creation_time(raw(&handle))
                .is_ok_and(|creation| creation == self.root_creation_time_100ns)
        }

        pub fn terminate(&self) {
            // Preserve the established cancellation API. Drop remains the job's
            // final KILL_ON_JOB_CLOSE fallback; spawn failures use checked cleanup.
            let _ = self.terminate_checked();
        }

        fn terminate_checked(&self) -> io::Result<()> {
            // SAFETY: valid owned job handle, no handle/thread affinity.
            if unsafe { TerminateJobObject(raw(&self.handle), 1) } == 0 {
                Err(last_error("TerminateJobObject"))
            } else {
                Ok(())
            }
        }

        pub(crate) fn counts(&self) -> io::Result<(u32, u32)> {
            let a = self.accounting()?;
            Ok((a.TotalProcesses, a.ActiveProcesses))
        }

        pub fn basic_accounting(&self) -> io::Result<JobBasicAccounting> {
            let a = self.accounting()?;
            Ok(JobBasicAccounting {
                total_user_100ns: a.TotalUserTime.max(0) as u64,
                total_kernel_100ns: a.TotalKernelTime.max(0) as u64,
                active_processes: a.ActiveProcesses,
                total_processes: a.TotalProcesses,
            })
        }

        pub fn process_ids(&self) -> io::Result<Vec<u32>> {
            const ERROR_MORE_DATA_CODE: i32 = 234;
            let mut capacity: usize = 64;
            loop {
                let header_bytes = size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
                let total_bytes = header_bytes + capacity.saturating_mul(size_of::<usize>());
                let words = total_bytes.div_ceil(size_of::<usize>());
                let mut buffer = vec![0usize; words];
                // SAFETY: `buffer` is properly aligned to `usize` (>= alignment of
                // `JOBOBJECT_BASIC_PROCESS_ID_LIST`) and holds `words * size_of::<usize>()` bytes.
                let ok = unsafe {
                    QueryInformationJobObject(
                        raw(&self.handle),
                        JobObjectBasicProcessIdList,
                        buffer.as_mut_ptr().cast(),
                        (words * size_of::<usize>()) as u32,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    let err = io::Error::last_os_error();
                    if err.raw_os_error() == Some(ERROR_MORE_DATA_CODE) && capacity < 4096 {
                        capacity *= 2;
                        continue;
                    }
                    return Err(operation("QueryInformationJobObject(process_id_list)", err));
                }
                // SAFETY: `buffer` was populated by `QueryInformationJobObject` as a valid
                // `JOBOBJECT_BASIC_PROCESS_ID_LIST` header followed by `ULONG_PTR` entries.
                let header =
                    unsafe { &*(buffer.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>()) };
                let assigned = header.NumberOfAssignedProcesses as usize;
                let listed = header.NumberOfProcessIdsInList as usize;
                if assigned > listed && capacity < 4096 {
                    capacity = assigned.max(capacity * 2);
                    continue;
                }
                let list_ptr = std::ptr::addr_of!(header.ProcessIdList) as *const usize;
                let mut pids = Vec::with_capacity(listed);
                for idx in 0..listed {
                    // SAFETY: `idx < listed` is guaranteed within the allocated `buffer`.
                    let pid = unsafe { *list_ptr.add(idx) };
                    if pid != 0 {
                        pids.push(pid as u32);
                    }
                }
                return Ok(pids);
            }
        }

        pub fn query_applied_background_control(
            &self,
            group: Option<&BackgroundJobGroup>,
        ) -> io::Result<AppliedBackgroundControl> {
            // SAFETY: minimum query rights for priority and power throttling read-back.
            let proc_handle =
                unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, self.root_pid) };
            if proc_handle.is_null() {
                return Err(last_error("OpenProcess(query_background)"));
            }
            // SAFETY: fresh non-null owned handle.
            let proc_handle = unsafe { OwnedHandle::from_raw_handle(proc_handle.cast()) };
            // SAFETY: valid owned query handle.
            let priority_class = unsafe { GetPriorityClass(raw(&proc_handle)) };
            if priority_class == 0 {
                return Err(last_error("GetPriorityClass"));
            }
            let eco_qos_enabled = query_process_eco_qos(raw(&proc_handle))?;
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            // SAFETY: owned job handle and exact struct size.
            if unsafe {
                QueryInformationJobObject(
                    raw(&self.handle),
                    JobObjectExtendedLimitInformation,
                    (&raw mut limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                    std::ptr::null_mut(),
                )
            } == 0
            {
                return Err(last_error("QueryInformationJobObject(limits)"));
            }
            let job_priority_class =
                if (limits.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_PRIORITY_CLASS) != 0
                {
                    Some(limits.BasicLimitInformation.PriorityClass)
                } else {
                    None
                };
            let (cpu_rate_control_flags, cpu_rate_basis_points) =
                if self.used_shared_background_group {
                    if let Some(group) = group {
                        group.query_cpu_rate_control()?
                    } else {
                        query_shared_background_cpu_rate_control()?.unwrap_or((0, 0))
                    }
                } else {
                    query_cpu_rate_control_raw(raw(&self.handle))?
                };
            Ok(AppliedBackgroundControl {
                priority_class,
                eco_qos_enabled,
                job_priority_class,
                cpu_rate_control_flags,
                cpu_rate_basis_points,
                shared_group_used: self.used_shared_background_group,
            })
        }

        fn accounting(
            &self,
        ) -> io::Result<
            windows_sys::Win32::System::JobObjects::JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        > {
            use windows_sys::Win32::System::JobObjects::{
                JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JobObjectBasicAccountingInformation,
            };
            let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            // SAFETY: exact initialized output structure, size and owned job.
            if unsafe {
                QueryInformationJobObject(
                    raw(&self.handle),
                    JobObjectBasicAccountingInformation,
                    (&raw mut accounting).cast(),
                    size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                    std::ptr::null_mut(),
                )
            } == 0
            {
                return Err(last_error("QueryInformationJobObject(accounting)"));
            }
            Ok(accounting)
        }
        pub(crate) fn observation(&self) -> io::Result<(u64, u64, u64, u64)> {
            let accounting = self.accounting()?;
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            // SAFETY: same owned job with correctly sized initialized output.
            if unsafe {
                QueryInformationJobObject(
                    raw(&self.handle),
                    JobObjectExtendedLimitInformation,
                    (&raw mut limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                    std::ptr::null_mut(),
                )
            } == 0
            {
                return Err(last_error("QueryInformationJobObject(limits)"));
            }
            Ok((
                accounting.TotalUserTime.max(0) as u64,
                accounting.TotalKernelTime.max(0) as u64,
                limits.PeakProcessMemoryUsed as u64,
                limits.PeakJobMemoryUsed as u64,
            ))
        }
    }

    #[derive(Debug)]
    struct CleanupError {
        primary: io::Error,
        cleanup: io::Error,
    }
    impl fmt::Display for CleanupError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                f,
                "{}; cleanup could not confirm containment: {}",
                self.primary, self.cleanup
            )
        }
    }
    impl std::error::Error for CleanupError {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.primary)
        }
    }

    // OwnedHandle closes the non-inheritable job once. KILL_ON_JOB_CLOSE is the
    // final tree safety net; no manual unsafe Send/Sync or duplicate raw owner.

    #[cfg(test)]
    mod tests {
        include!("process_tree_tests.rs");
    }
}

#[cfg(windows)]
pub use win::{
    BackgroundJobGroup, query_shared_background_cpu_rate_control, set_shared_background_cpu_cap,
};

#[cfg(not(windows))]
pub struct BackgroundJobGroup {
    cpu_cap_percent: std::sync::atomic::AtomicU32,
}

#[cfg(not(windows))]
impl BackgroundJobGroup {
    pub fn new(cpu_cap_percent: u32) -> io::Result<Self> {
        Ok(Self {
            cpu_cap_percent: std::sync::atomic::AtomicU32::new(cpu_cap_percent.clamp(1, 100)),
        })
    }
    pub fn set_cpu_cap_percent(&self, percent: u32) -> io::Result<()> {
        self.cpu_cap_percent
            .store(percent.clamp(1, 100), std::sync::atomic::Ordering::Release);
        Ok(())
    }
    pub fn cpu_cap_percent(&self) -> u32 {
        self.cpu_cap_percent
            .load(std::sync::atomic::Ordering::Acquire)
    }
    pub fn query_cpu_rate_control(&self) -> io::Result<(u32, u32)> {
        Ok((0, self.cpu_cap_percent() * 100))
    }
}

#[cfg(not(windows))]
pub fn set_shared_background_cpu_cap(_percent: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(not(windows))]
pub fn query_shared_background_cpu_rate_control() -> io::Result<Option<(u32, u32)>> {
    Ok(None)
}

#[cfg(not(windows))]
impl ProcessTreeJob {
    pub fn spawn(command: &mut Command) -> Result<(Child, Self), ProcessTreeSpawnError> {
        command.kill_on_drop(true);
        Self::start(command)
    }
    pub fn spawn_to_finish(command: &mut Command) -> Result<(Child, Self), ProcessTreeSpawnError> {
        command.kill_on_drop(false);
        Self::start(command)
    }
    fn start(command: &mut Command) -> Result<(Child, Self), ProcessTreeSpawnError> {
        let child = command.spawn().map_err(ProcessTreeSpawnError::Spawn)?;
        let root_pid = child.id().unwrap_or(0);
        Ok((
            child,
            Self {
                root_pid,
                root_creation_time_100ns: 0,
            },
        ))
    }
    pub fn spawn_with_limit(
        command: &mut Command,
        _: u32,
    ) -> Result<(Child, Self), ProcessTreeSpawnError> {
        Self::spawn(command)
    }
    pub fn spawn_with_options(
        command: &mut Command,
        _: ProcessSpawnOptions,
    ) -> Result<(Child, Self), ProcessTreeSpawnError> {
        Self::spawn(command)
    }
    pub fn spawn_with_options_and_group(
        command: &mut Command,
        options: ProcessSpawnOptions,
        _: &BackgroundJobGroup,
    ) -> Result<(Child, Self), ProcessTreeSpawnError> {
        Self::spawn_with_options(command, options)
    }
    pub fn root_pid(&self) -> u32 {
        self.root_pid
    }
    pub fn root_creation_time_100ns(&self) -> u64 {
        self.root_creation_time_100ns
    }
    pub fn used_shared_background_group(&self) -> bool {
        false
    }
    pub fn is_root_alive(&self) -> bool {
        self.root_pid != 0
    }
    pub fn process_ids(&self) -> io::Result<Vec<u32>> {
        Ok(if self.root_pid != 0 {
            vec![self.root_pid]
        } else {
            Vec::new()
        })
    }
    pub fn basic_accounting(&self) -> io::Result<JobBasicAccounting> {
        Ok(JobBasicAccounting::default())
    }
    pub fn query_applied_background_control(
        &self,
        _: Option<&BackgroundJobGroup>,
    ) -> io::Result<AppliedBackgroundControl> {
        Ok(AppliedBackgroundControl {
            priority_class: 0,
            eco_qos_enabled: false,
            job_priority_class: None,
            cpu_rate_control_flags: 0,
            cpu_rate_basis_points: 0,
            shared_group_used: false,
        })
    }
    pub fn terminate(&self) {}
    pub(crate) fn observation(&self) -> io::Result<(u64, u64, u64, u64)> {
        Ok((0, 0, 0, 0))
    }
}
