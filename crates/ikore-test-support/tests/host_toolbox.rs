//! Disposable home, repository and offline build fixtures for F28 1B.
use ikore_contracts::pipeline_file::AllowedCommandV1;
use ikore_core::{
    git_tool::{HostBinary, resolve_host_binary},
    persistence_service::{CreateProjectRequest, PersistenceService},
    terminals::{CliBackend, CliProcessSpec},
    toolbox::{
        approval::{Declaration, Kind},
        command::{Mode, Resolved},
        environment::Network,
        isolation::RunDirectory,
    },
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
fn command(exe: &str, args: &[&str]) -> AllowedCommandV1 {
    AllowedCommandV1 {
        executable: exe.into(),
        args: args.iter().map(|s| s.to_string()).collect(),
    }
}
#[test]
fn home_probe() {
    let Some(marker) = std::env::var_os("IKORE_FAKE_CLI_MARKER") else {
        return;
    };
    // A cooperating fixture simulates every configured hook source. No
    // executable or value is read from the planted files.
    for (key, relative) in [
        ("HOME", ".claude/settings.json"),
        ("USERPROFILE", ".cursor/mcp.json"),
        ("CODEX_HOME", "hooks.json"),
        ("GEMINI_CLI_HOME", ".gemini/settings.json"),
        ("CLAUDE_CONFIG_DIR", "settings.json"),
        ("XDG_CONFIG_HOME", "opencode/opencode.json"),
        ("OPENCODE_CONFIG_DIR", "plugins/hook.js"),
    ] {
        let home = PathBuf::from(std::env::var_os(key).unwrap());
        if home.join(relative).is_file() {
            fs::write(&marker, key).unwrap();
        }
    }
}
#[test]
fn isolated_home_and_hooks() {
    let data = tempfile::tempdir().unwrap();
    let fake = data.path().join("user");
    let marker = data.path().join("hook-ran");
    let files = [
        ".claude/settings.json",
        ".codex/hooks.json",
        ".cursor/mcp.json",
        ".gemini/settings.json",
        ".config/opencode/opencode.json",
        ".config/opencode/plugins/hook.js",
    ];
    for f in files {
        let path = fake.join(f);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"planted-hook").unwrap();
    }
    let fixture = || {
        let mut process = Command::new(std::env::current_exe().unwrap());
        process
            .args(["--exact", "home_probe"])
            .env_clear()
            .env("IKORE_FAKE_CLI_MARKER", &marker)
            .env("HOME", &fake)
            .env("USERPROFILE", &fake)
            .env("GEMINI_CLI_HOME", &fake)
            .env("CLAUDE_CONFIG_DIR", fake.join(".claude"))
            .env("CODEX_HOME", fake.join(".codex"))
            .env("XDG_CONFIG_HOME", fake.join(".config"))
            .env("OPENCODE_CONFIG_DIR", fake.join(".config/opencode"));
        if let Some(root) = std::env::var_os("SystemRoot") {
            process.env("SystemRoot", root);
        }
        process
    };
    assert!(fixture().status().unwrap().success());
    assert!(
        marker.exists(),
        "positive control found planted configuration"
    );
    fs::remove_file(&marker).unwrap();
    for backend in [
        CliBackend::Claude,
        CliBackend::Gemini,
        CliBackend::Codex,
        CliBackend::Opencode,
        CliBackend::Antigravity,
    ] {
        let dir = RunDirectory::new(data.path(), None).unwrap();
        let mut spec = CliProcessSpec {
            executable: std::env::current_exe().unwrap(),
            args: vec![],
            environment: vec![],
            stdin_payload: vec![],
            resume_session_id: None,
        };
        dir.configure(&mut spec, backend).unwrap();
        assert!(fixture().envs(spec.environment).status().unwrap().success());
        assert!(!marker.exists());
        for f in files {
            assert_eq!(fs::read(fake.join(f)).unwrap(), b"planted-hook");
        }
    }
}
#[tokio::test]
async fn repository_git_is_never_selected() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for file in ["git", "git.exe"] {
        fs::write(root.join(file), b"not git").unwrap();
    }
    let tool = Resolved::new(root, &command("git", &["status"]), Mode::Direct).unwrap();
    assert!(!tool.executable().starts_with(root.canonicalize().unwrap()));
    git(root, &["init", "-q"], None);
    let result = tool
        .run(&CancellationToken::new(), 1000, &Network::default())
        .await
        .unwrap();
    assert!(result.success, "{}", result.stderr);
    assert!(result.stdout.contains("git.exe"));
    assert!(
        Resolved::new(
            root,
            &command(root.join("git.exe").to_str().unwrap(), &["status"]),
            Mode::Direct
        )
        .is_err()
    );
}
fn git(root: &Path, args: &[&str], input: Option<&str>) -> String {
    let mut process = Command::new(
        resolve_host_binary(HostBinary::Git)
            .expect("resolve the host Git executable")
            .path,
    );
    process
        .current_dir(root)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("no-global"))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = process.spawn().expect("start Git in the fixture");
    if let Some(text) = input {
        child
            .stdin
            .take()
            .expect("take piped Git stdin")
            .write_all(text.as_bytes())
            .expect("write the synthetic snapshots");
    }
    let out = child.wait_with_output().expect("wait for the Git process");
    assert!(
        out.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("decode fixture output")
        .trim()
        .to_owned()
}
fn import(root: &Path, body: &str, parent: &str) {
    let data = format!(
        "commit refs/heads/main\ncommitter Fixture <fixture@example.invalid> 1000000000 +0000\ndata 4\ntest\n{parent}M 100644 inline command.txt\ndata {}\n{body}\n\ndone\n",
        body.len()
    );
    git(root, &["fast-import", "--quiet"], Some(&data));
}
#[tokio::test]
async fn pull_invalidates_command_trust() {
    let temp = tempfile::tempdir().unwrap();
    let upstream = temp.path().join("upstream");
    let workspace = temp.path().join("local");
    fs::create_dir(&upstream).unwrap();
    git(
        &upstream,
        &["init", "--bare", "-q", "--initial-branch=main"],
        None,
    );
    import(&upstream, "--list", "");
    git(temp.path(), &["clone", "-q", "upstream", "local"], None);
    let service = PersistenceService::initialize(temp.path()).unwrap();
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: workspace.to_string_lossy().into_owned(),
            name: None,
        })
        .unwrap()
        .project
        .id;
    let read = || Declaration {
        kind: Kind::Test,
        command: command(
            std::env::current_exe().unwrap().to_str().unwrap(),
            &[&fs::read_to_string(workspace.join("command.txt")).unwrap()],
        ),
    };
    service.save_local_command(&project, &read()).unwrap();
    let parent = git(&upstream, &["rev-parse", "HEAD"], None);
    import(&upstream, "--help", &format!("from {parent}\n"));
    git(&workspace, &["pull", "--ff-only", "-q"], None);
    let changed = read();
    assert!(!service.command_approved(&project, &changed).unwrap());
    let stop = CancellationToken::new();
    let run = service.run_declared(&project, &changed, Some(Path::new("command.txt")), &stop);
    let question = async {
        loop {
            if let Some(q) = service.host().commands.current() {
                assert_eq!(q.text, changed.text());
                assert_eq!(q.commit, Some(git(&upstream, &["rev-parse", "HEAD"], None)));
                assert!(service.host().commands.dismiss(q.id));
                break;
            }
            tokio::task::yield_now().await;
        }
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(run, question)
    })
    .await
    .unwrap();
    assert!(matches!(
        result,
        Err(ikore_core::persistence_service::PersistenceServiceError::Cancelled(_))
    ));
}
#[tokio::test]
async fn two_agents_share_cargo_build() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname=\"f28_probe\"\nversion=\"0.0.0\"\nedition=\"2021\"\n[workspace]\n",
    )
    .unwrap();
    fs::write(root.join("src/lib.rs"), "#[test] fn pass(){}").unwrap();
    fs::write(
        root.join("build.rs"),
        r#"fn main(){
        use std::io::Write;
        println!("cargo:rerun-if-changed=build.rs");
        let mut file=std::fs::OpenOptions::new().append(true).create(true).open("builds").unwrap();
        writeln!(file,"{}",std::env::var("OUT_DIR").unwrap()).unwrap();
    }"#,
    )
    .unwrap();
    for _ in 0..2 {
        let job = Resolved::new(
            root,
            &command("cargo", &["test", "--offline", "--lib"]),
            Mode::Direct,
        )
        .unwrap();
        let result = job
            .run(&CancellationToken::new(), 1000, &Network::default())
            .await
            .unwrap();
        assert!(result.success, "{}", result.stderr);
        assert!(result.stdout.contains("1 passed"));
    }
    let builds = fs::read_to_string(root.join("builds")).unwrap();
    assert_eq!(builds.lines().count(), 1, "second agent recompiled");
    assert!(root.join("target/debug").is_dir());
}
