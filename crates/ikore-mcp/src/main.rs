//! Dedicated `ikore-mcp` console bridge (`1b-Q1`, `E1`, `ST-R10`).
//!
//! Strictly Rust standard library only (no GPUI, no Tokio, no SQLite, no local
//! or external crate dependencies). Forwards raw LF-delimited frames between
//! stdio and the local host IPC endpoint without parsing JSON.

use std::env;
use std::io::{self, BufRead, Write};
use std::process;
use std::thread;

const ENV_TOKEN: &str = "IKORE_MCP_TOKEN";
const ENV_PIPE: &str = "IKORE_MCP_PIPE";

fn main() {
    if env::args_os().nth(1).is_some() {
        let _ = writeln!(
            io::stderr(),
            "ikore-mcp does not accept command-line arguments; pass {ENV_TOKEN} and {ENV_PIPE} via environment variables."
        );
        process::exit(2);
    }

    let token = match read_required_env(ENV_TOKEN) {
        Ok(val) => val,
        Err(msg) => {
            let _ = writeln!(io::stderr(), "{msg}");
            process::exit(2);
        }
    };
    if token.contains('\r') || token.contains('\n') {
        let _ = writeln!(
            io::stderr(),
            "{ENV_TOKEN} must not contain CR or LF characters."
        );
        process::exit(2);
    }

    let pipe_name = match read_required_env(ENV_PIPE) {
        Ok(val) => val,
        Err(msg) => {
            let _ = writeln!(io::stderr(), "{msg}");
            process::exit(2);
        }
    };

    let mut connection = match ipc::connect(&pipe_name) {
        Ok(conn) => conn,
        Err(err) => {
            let _ = writeln!(
                io::stderr(),
                "ikore-mcp failed to connect to host IPC endpoint: {err}"
            );
            process::exit(1);
        }
    };

    let mut handshake = Vec::with_capacity(token.len() + 1);
    handshake.extend_from_slice(token.as_bytes());
    handshake.push(b'\n');
    if let Err(err) = connection.send_handshake(&handshake) {
        let _ = writeln!(
            io::stderr(),
            "ikore-mcp failed to send IPC handshake: {err}"
        );
        process::exit(1);
    }
    drop(handshake);
    drop(token);

    let (mut pipe_reader, writer_seed) = match connection.into_halves() {
        Ok(halves) => halves,
        Err(err) => {
            let _ = writeln!(
                io::stderr(),
                "ikore-mcp failed to initialize bidirectional IPC handles: {err}"
            );
            process::exit(1);
        }
    };

    let _stdin_thread = thread::spawn(move || {
        let mut pipe_writer = match writer_seed.into_writer() {
            Ok(writer) => writer,
            Err(_) => process::exit(0),
        };
        let mut reader = io::BufReader::new(io::stdin());
        let mut frame = Vec::with_capacity(4096);
        loop {
            frame.clear();
            match reader.read_until(b'\n', &mut frame) {
                Ok(0) => process::exit(0),
                Ok(_) => {
                    if pipe_writer.write_all_bytes(&frame).is_err() {
                        process::exit(0);
                    }
                }
                Err(_) => process::exit(0),
            }
        }
    });

    let mut stdout = io::stdout();
    let mut buf = [0_u8; 8192];
    loop {
        match pipe_reader.read_chunk(&mut buf) {
            Ok(0) => process::exit(0),
            Ok(n) => {
                let slice = &buf[..n];
                if stdout.write_all(slice).is_err() {
                    process::exit(0);
                }
                if slice.contains(&b'\n') && stdout.flush().is_err() {
                    process::exit(0);
                }
            }
            Err(_) => process::exit(0),
        }
    }
}

fn read_required_env(name: &str) -> Result<String, String> {
    match env::var(name) {
        Ok(val) if !val.trim().is_empty() => Ok(val),
        Ok(_) => Err(format!("{name} environment variable must not be empty.")),
        Err(env::VarError::NotPresent) => {
            Err(format!("Missing required environment variable {name}."))
        }
        Err(env::VarError::NotUnicode(_)) => {
            Err(format!("Environment variable {name} is not valid UTF-8."))
        }
    }
}

#[cfg(windows)]
mod ipc {
    use std::ffi::c_void;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::ptr;
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    const ERROR_BROKEN_PIPE: u32 = 109;
    const ERROR_PIPE_BUSY: i32 = 231;
    const ERROR_NO_DATA: u32 = 232;
    const ERROR_PIPE_NOT_CONNECTED: u32 = 233;
    const ERROR_IO_PENDING: u32 = 997;
    const CONNECT_RETRY_TIMEOUT: Duration = Duration::from_secs(2);
    const CONNECT_RETRY_SLEEP: Duration = Duration::from_millis(10);

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: *mut c_void,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateEventW(
            lp_event_attributes: *mut c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> *mut c_void;
        fn ResetEvent(h_event: *mut c_void) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
        fn ReadFile(
            h_file: *mut c_void,
            lp_buffer: *mut c_void,
            n_number_of_bytes_to_read: u32,
            lp_number_of_bytes_read: *mut u32,
            lp_overlapped: *mut Overlapped,
        ) -> i32;
        fn WriteFile(
            h_file: *mut c_void,
            lp_buffer: *const c_void,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut Overlapped,
        ) -> i32;
        fn GetOverlappedResult(
            h_file: *mut c_void,
            lp_overlapped: *mut Overlapped,
            lp_number_of_bytes_transferred: *mut u32,
            b_wait: i32,
        ) -> i32;
        fn GetLastError() -> u32;
    }

    struct EventHandle(*mut c_void);

    impl EventHandle {
        fn new_manual_reset() -> io::Result<Self> {
            // SAFETY: Creating an unnamed manual-reset Win32 event with null security
            // attributes and null name is safe; null return is checked immediately.
            let handle = unsafe { CreateEventW(ptr::null_mut(), 1, 0, ptr::null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(handle))
        }

        fn reset(&self) -> io::Result<()> {
            // SAFETY: `self.0` is a valid Win32 event handle owned exclusively by this struct.
            let ok = unsafe { ResetEvent(self.0) };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Drop for EventHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was returned by `CreateEventW` and is closed once on drop.
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    pub struct IpcConnection {
        file: Arc<File>,
    }

    pub struct PipeReader {
        file: Arc<File>,
        event: EventHandle,
    }

    pub struct PipeWriterSeed {
        file: Arc<File>,
    }

    pub struct PipeWriter {
        file: Arc<File>,
        event: EventHandle,
    }

    pub fn connect(pipe_name: &str) -> io::Result<IpcConnection> {
        let deadline = Instant::now() + CONNECT_RETRY_TIMEOUT;
        loop {
            match OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(FILE_FLAG_OVERLAPPED)
                .open(pipe_name)
            {
                Ok(file) => {
                    return Ok(IpcConnection {
                        file: Arc::new(file),
                    });
                }
                Err(err)
                    if err.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < deadline =>
                {
                    thread::sleep(CONNECT_RETRY_SLEEP);
                }
                Err(err) => return Err(err),
            }
        }
    }

    impl IpcConnection {
        pub fn send_handshake(&mut self, bytes: &[u8]) -> io::Result<()> {
            let mut writer = PipeWriter {
                file: Arc::clone(&self.file),
                event: EventHandle::new_manual_reset()?,
            };
            writer.write_all_bytes(bytes)
        }

        pub fn into_halves(self) -> io::Result<(PipeReader, PipeWriterSeed)> {
            let reader = PipeReader {
                file: Arc::clone(&self.file),
                event: EventHandle::new_manual_reset()?,
            };
            let writer_seed = PipeWriterSeed { file: self.file };
            Ok((reader, writer_seed))
        }
    }

    impl PipeWriterSeed {
        pub fn into_writer(self) -> io::Result<PipeWriter> {
            Ok(PipeWriter {
                file: self.file,
                event: EventHandle::new_manual_reset()?,
            })
        }
    }

    fn is_pipe_eof_error(code: u32) -> bool {
        matches!(
            code,
            ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED
        )
    }

    impl PipeReader {
        pub fn read_chunk(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            self.event.reset()?;
            let mut overlapped = Overlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                h_event: self.event.0,
            };
            let handle = self.file.as_raw_handle();
            let to_read = u32::try_from(buf.len()).unwrap_or(u32::MAX);

            // SAFETY: `handle` is an open overlapped pipe handle kept alive by `self.file`,
            // `buf` is valid for `to_read` writable bytes, and `overlapped` + `self.event`
            // remain pinned on this stack frame until `GetOverlappedResult(..., 1)` completes.
            let ok = unsafe {
                ReadFile(
                    handle,
                    buf.as_mut_ptr().cast::<c_void>(),
                    to_read,
                    ptr::null_mut(),
                    &raw mut overlapped,
                )
            };
            if ok == 0 {
                // SAFETY: `GetLastError` reads thread-local Win32 error state.
                let err = unsafe { GetLastError() };
                if is_pipe_eof_error(err) {
                    return Ok(0);
                }
                if err != ERROR_IO_PENDING {
                    return Err(io::Error::from_raw_os_error(err as i32));
                }
            }

            let mut transferred: u32 = 0;
            // SAFETY: `overlapped` belongs to the `ReadFile` call initiated above and
            // `b_wait = 1` blocks until that I/O finishes before `buf`/`overlapped` drop.
            let wait_ok = unsafe {
                GetOverlappedResult(handle, &raw mut overlapped, &raw mut transferred, 1)
            };
            if wait_ok == 0 {
                // SAFETY: `GetLastError` reads thread-local Win32 error state.
                let err = unsafe { GetLastError() };
                if is_pipe_eof_error(err) {
                    return Ok(0);
                }
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            Ok(transferred as usize)
        }
    }

    impl PipeWriter {
        pub fn write_all_bytes(&mut self, mut remaining: &[u8]) -> io::Result<()> {
            let handle = self.file.as_raw_handle();
            while !remaining.is_empty() {
                self.event.reset()?;
                let mut overlapped = Overlapped {
                    internal: 0,
                    internal_high: 0,
                    offset: 0,
                    offset_high: 0,
                    h_event: self.event.0,
                };
                let to_write = u32::try_from(remaining.len()).unwrap_or(u32::MAX);

                // SAFETY: `handle` is an open overlapped pipe handle kept alive by `self.file`,
                // `remaining` is valid for `to_write` readable bytes, and `overlapped` remains
                // alive until `GetOverlappedResult(..., 1)` completes.
                let ok = unsafe {
                    WriteFile(
                        handle,
                        remaining.as_ptr().cast::<c_void>(),
                        to_write,
                        ptr::null_mut(),
                        &raw mut overlapped,
                    )
                };
                if ok == 0 {
                    // SAFETY: `GetLastError` reads thread-local Win32 error state.
                    let err = unsafe { GetLastError() };
                    if err != ERROR_IO_PENDING {
                        return Err(io::Error::from_raw_os_error(err as i32));
                    }
                }

                let mut transferred: u32 = 0;
                // SAFETY: `overlapped` belongs to the `WriteFile` call above and `b_wait = 1`
                // waits for completion before `remaining` or `overlapped` can be invalidated.
                let wait_ok = unsafe {
                    GetOverlappedResult(handle, &raw mut overlapped, &raw mut transferred, 1)
                };
                if wait_ok == 0 {
                    // SAFETY: `GetLastError` reads thread-local Win32 error state.
                    let err = unsafe { GetLastError() };
                    return Err(io::Error::from_raw_os_error(err as i32));
                }
                let written = transferred as usize;
                if written == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "named pipe write transferred 0 bytes",
                    ));
                }
                remaining = &remaining[written..];
            }
            Ok(())
        }
    }
}

#[cfg(unix)]
mod ipc {
    use std::io::{self, Read, Write};
    use std::os::unix::net::UnixStream;

    pub struct IpcConnection {
        stream: UnixStream,
    }

    pub struct PipeReader {
        stream: UnixStream,
    }

    pub struct PipeWriterSeed {
        stream: UnixStream,
    }

    pub struct PipeWriter {
        stream: UnixStream,
    }

    pub fn connect(pipe_path: &str) -> io::Result<IpcConnection> {
        let stream = UnixStream::connect(pipe_path)?;
        Ok(IpcConnection { stream })
    }

    impl IpcConnection {
        pub fn send_handshake(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.stream.write_all(bytes)?;
            self.stream.flush()
        }

        pub fn into_halves(self) -> io::Result<(PipeReader, PipeWriterSeed)> {
            let writer_stream = self.stream.try_clone()?;
            Ok((
                PipeReader {
                    stream: self.stream,
                },
                PipeWriterSeed {
                    stream: writer_stream,
                },
            ))
        }
    }

    impl PipeWriterSeed {
        pub fn into_writer(self) -> io::Result<PipeWriter> {
            Ok(PipeWriter {
                stream: self.stream,
            })
        }
    }

    impl PipeReader {
        pub fn read_chunk(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.stream.read(buf)
        }
    }

    impl PipeWriter {
        pub fn write_all_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.stream.write_all(bytes)?;
            self.stream.flush()
        }
    }
}
