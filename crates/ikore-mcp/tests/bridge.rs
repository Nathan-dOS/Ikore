//! Integration tests for the std-only `ikore-mcp` console bridge (`E1`, `1b-Q1`).

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_ikore-mcp");

#[test]
fn rejects_any_cli_arguments_with_exit_code_2() {
    let secret = "SECRET_TOKEN_ARG_SENTINEL_9988";
    let output = Command::new(BIN)
        .arg("--unexpected")
        .env("IKORE_MCP_TOKEN", secret)
        .env("IKORE_MCP_PIPE", r"\\.\pipe\unused-pipe")
        .output()
        .expect("run ikore-mcp with argv");

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stderr.contains("IKORE_MCP_TOKEN"));
    assert!(stderr.contains("IKORE_MCP_PIPE"));
    assert!(!stderr.contains(secret));
    assert!(!stdout.contains(secret));
}

#[test]
fn rejects_missing_or_invalid_env_without_leaking_token() {
    let missing_all = Command::new(BIN)
        .env_remove("IKORE_MCP_TOKEN")
        .env_remove("IKORE_MCP_PIPE")
        .output()
        .expect("run ikore-mcp without env");
    assert_eq!(missing_all.status.code(), Some(2));

    let secret = "SECRET_TOKEN_ENV_SENTINEL_7766";
    let missing_pipe = Command::new(BIN)
        .env("IKORE_MCP_TOKEN", secret)
        .env_remove("IKORE_MCP_PIPE")
        .output()
        .expect("run ikore-mcp without pipe");
    assert_eq!(missing_pipe.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&missing_pipe.stderr).contains(secret));
    assert!(!String::from_utf8_lossy(&missing_pipe.stdout).contains(secret));

    let newline_secret = format!("{secret}\ninjected");
    let invalid_token = Command::new(BIN)
        .env("IKORE_MCP_TOKEN", &newline_secret)
        .env("IKORE_MCP_PIPE", r"\\.\pipe\unused-pipe")
        .output()
        .expect("run ikore-mcp with newline in token");
    assert_eq!(invalid_token.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&invalid_token.stderr).contains(secret));
    assert!(!String::from_utf8_lossy(&invalid_token.stdout).contains(secret));
}

#[cfg(windows)]
#[test]
fn forwards_raw_lf_frames_full_duplex_over_windows_named_pipe_and_exits_on_stdin_eof() {
    use std::ffi::c_void;
    use std::fs::File;
    use std::os::windows::io::FromRawHandle;
    use std::ptr;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const ERROR_PIPE_CONNECTED: u32 = 535;
    const INVALID_HANDLE_VALUE: *mut c_void = (-1_isize) as *mut c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *mut c_void,
        ) -> *mut c_void;
        fn ConnectNamedPipe(h_named_pipe: *mut c_void, lp_overlapped: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }

    let pipe_name = format!(
        r"\\.\pipe\ikore-mcp-bridge-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos()
    );
    let expected_token = "tok_windows_roundtrip_1234567890abcdef";
    let wide_name: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();

    // SAFETY: `wide_name` is a valid NUL-terminated UTF-16 pipe name with standard duplex
    // byte-mode flags and null security attributes; return value is checked against INVALID_HANDLE_VALUE.
    let raw_handle = unsafe {
        CreateNamedPipeW(
            wide_name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            1,
            65536,
            65536,
            0,
            ptr::null_mut(),
        )
    };
    assert_ne!(raw_handle, INVALID_HANDLE_VALUE, "CreateNamedPipeW failed");

    // SAFETY: `raw_handle` is a newly created, exclusively owned Win32 pipe handle.
    let server_file = unsafe { File::from_raw_handle(raw_handle) };
    let (ready_tx, ready_rx) = mpsc::channel();
    let expected_token_owned = expected_token.to_owned();

    let server_thread = thread::spawn(move || {
        use std::os::windows::io::AsRawHandle;

        let handle = server_file.as_raw_handle();
        let _ = ready_tx.send(());
        // SAFETY: `handle` is an open server-side named pipe handle owned by `server_file`.
        let connected = unsafe { ConnectNamedPipe(handle, ptr::null_mut()) };
        if connected == 0 {
            // SAFETY: `GetLastError` reads thread-local Win32 error state.
            let err = unsafe { GetLastError() };
            assert_eq!(err, ERROR_PIPE_CONNECTED, "ConnectNamedPipe failed: {err}");
        }

        let mut writer = server_file.try_clone().expect("clone server handle");
        let mut reader = BufReader::new(server_file);

        let mut token_line = String::new();
        reader.read_line(&mut token_line).expect("read token line");
        assert_eq!(token_line, format!("{expected_token_owned}\n"));

        // Send a server-initiated frame BEFORE client sends stdin to prove overlapped read/write.
        writer
            .write_all(b"server-ready-non-json-frame\n")
            .expect("write server-ready frame");
        writer.flush().expect("flush server-ready frame");

        for expected in ["raw-frame-one-not-json\n", "raw-frame-two-not-json\n"] {
            let mut req = String::new();
            reader.read_line(&mut req).expect("read client frame");
            assert_eq!(req, expected);
            let reply = format!("echo:{req}");
            writer
                .write_all(reply.as_bytes())
                .expect("write echo frame");
            writer.flush().expect("flush echo frame");
        }
    });

    ready_rx.recv().expect("server thread ready");

    let mut child = Command::new(BIN)
        .env("IKORE_MCP_TOKEN", expected_token)
        .env("IKORE_MCP_PIPE", &pipe_name)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ikore-mcp");

    let mut child_stdin = child.stdin.take().expect("child stdin");
    let mut child_stdout = BufReader::new(child.stdout.take().expect("child stdout"));

    let mut line0 = String::new();
    child_stdout
        .read_line(&mut line0)
        .expect("read server-ready line");
    assert_eq!(line0, "server-ready-non-json-frame\n");

    child_stdin
        .write_all(b"raw-frame-one-not-json\n")
        .expect("write frame 1");
    child_stdin.flush().expect("flush frame 1");
    let mut line1 = String::new();
    child_stdout.read_line(&mut line1).expect("read echo 1");
    assert_eq!(line1, "echo:raw-frame-one-not-json\n");

    child_stdin
        .write_all(b"raw-frame-two-not-json\n")
        .expect("write frame 2");
    child_stdin.flush().expect("flush frame 2");
    let mut line2 = String::new();
    child_stdout.read_line(&mut line2).expect("read echo 2");
    assert_eq!(line2, "echo:raw-frame-two-not-json\n");

    // Closing stdin must terminate ikore-mcp cleanly.
    drop(child_stdin);

    let deadline = Instant::now() + Duration::from_secs(3);
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll child") {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "ikore-mcp did not exit within 3s after stdin EOF"
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(0));
    server_thread.join().expect("server thread panicked");
}

#[cfg(unix)]
#[test]
fn forwards_raw_lf_frames_over_unix_socket_and_exits_on_stdin_eof() {
    use std::os::unix::net::UnixListener;
    use std::thread;
    use std::time::{Duration, Instant};

    let sock_path = std::env::temp_dir().join(format!(
        "ikore-mcp-bridge-test-{}-{}.sock",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos()
    ));
    let _ = std::fs::remove_file(&sock_path);
    let listener = UnixListener::bind(&sock_path).expect("bind unix socket");
    let expected_token = "tok_unix_roundtrip_1234567890abcdef";
    let expected_token_owned = expected_token.to_owned();

    let server_thread = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept bridge");
        let mut writer = stream.try_clone().expect("clone stream");
        let mut reader = BufReader::new(stream);
        let mut token_line = String::new();
        reader.read_line(&mut token_line).expect("read token");
        assert_eq!(token_line, format!("{expected_token_owned}\n"));

        let mut req = String::new();
        reader.read_line(&mut req).expect("read frame");
        assert_eq!(req, "raw-unix-frame\n");
        writer.write_all(b"echo:raw-unix-frame\n").expect("write");
        writer.flush().expect("flush");
    });

    let mut child = Command::new(BIN)
        .env("IKORE_MCP_TOKEN", expected_token)
        .env("IKORE_MCP_PIPE", &sock_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ikore-mcp");

    let mut child_stdin = child.stdin.take().expect("child stdin");
    let mut child_stdout = BufReader::new(child.stdout.take().expect("child stdout"));

    child_stdin
        .write_all(b"raw-unix-frame\n")
        .expect("write frame");
    child_stdin.flush().expect("flush");
    let mut line = String::new();
    child_stdout.read_line(&mut line).expect("read echo");
    assert_eq!(line, "echo:raw-unix-frame\n");

    drop(child_stdin);
    let deadline = Instant::now() + Duration::from_secs(3);
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll child") {
            break status;
        }
        assert!(Instant::now() < deadline, "ikore-mcp did not exit");
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(0));
    server_thread.join().expect("server thread panicked");
    let _ = std::fs::remove_file(&sock_path);
}
