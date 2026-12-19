use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const CREATE: &[&str] = &[
    "task",
    "create",
    "--goal",
    "编译项目",
    "--scope",
    "./",
    "--constraint",
    "禁止外传",
    "--acceptance",
    "构建成功",
];

struct State(PathBuf);
impl State {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "pikanix-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn cli(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pikanix"));
        c.env("XDG_STATE_HOME", &self.0)
            .env_remove("HOME")
            .args(args);
        c
    }
    fn ok(&self, args: &[&str]) -> String {
        success(self.cli(args).output().unwrap())
    }
    fn fails(&self, args: &[&str]) {
        let out = self.cli(args).output().unwrap();
        assert!(!out.status.success() && !out.stderr.is_empty(), "{out:?}");
    }
    fn file(&self) -> PathBuf {
        self.0.join("pikanix/tasks.json")
    }
}
impl Drop for State {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn success(out: Output) -> String {
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn task_survives_process_exit() {
    let s = State::new();
    assert!(s.ok(&["task", "list"]).is_empty());
    assert_eq!(s.ok(CREATE), "1\n");
    assert_eq!(s.ok(&["task", "list"]), "1\tCreated\t编译项目\n");
    let detail = s.ok(&["task", "show", "1"]);
    for field in [
        "编译项目",
        "./",
        "禁止外传",
        "构建成功",
        "Created",
        "Handoff: 0",
        "Executor: none",
        "Parent: none",
        "Permissions: none",
        &format!("Owner: {}", rustix::process::geteuid().as_raw()),
    ] {
        assert!(detail.contains(field), "{detail}");
    }
    for path in [s.file(), s.0.join("pikanix")] {
        assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
    }
    s.fails(&["task", "show", "2"]);
}

#[test]
fn invalid_requests_leave_state_intact() {
    let s = State::new();
    s.ok(CREATE);
    let before = fs::read(s.file()).unwrap();
    for i in [3, 5, 7, 9] {
        let mut args = CREATE.to_vec();
        args[i] = "  ";
        s.fails(&args);
    }
    s.fails(&CREATE[..8]);
    s.fails(&["task", "show", "0"]);
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn refuses_to_overwrite_invalid_or_newer_data() {
    let s = State::new();
    s.ok(CREATE);
    let original = fs::read_to_string(s.file()).unwrap();
    let mut wrong_owner: serde_json::Value = serde_json::from_str(&original).unwrap();
    wrong_owner["tasks"][0]["owner"] = serde_json::json!(rustix::process::geteuid().as_raw() ^ 1);
    for (bad, error) in [
        ("{", "invalid tasks.json"),
        (
            r#"{"version":2,"tasks":[]}"#,
            "unsupported task storage version",
        ),
        (
            r#"{"version":1,"tasks":[],"grants":[]}"#,
            "invalid tasks.json",
        ),
        (&wrong_owner.to_string(), "task owner mismatch"),
        (
            &original.replace("Created", "Running"),
            "unsupported task state",
        ),
    ] {
        fs::write(s.file(), bad).unwrap();
        let out = s.cli(CREATE).output().unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(error),
            "{out:?}"
        );
        s.fails(&["task", "list"]);
        assert_eq!(fs::read_to_string(s.file()).unwrap(), bad);
    }
}

#[test]
fn home_fallback_and_multiple_constraints() {
    let s = State::new();
    let mut cmd = s.cli(CREATE);
    let out = cmd
        .env("HOME", &s.0)
        .env("XDG_STATE_HOME", "relative")
        .args(["--constraint", "只读"])
        .output()
        .unwrap();
    assert_eq!(success(out), "1\n");
    let mut show = s.cli(&["task", "show", "1"]);
    let text = success(
        show.env("HOME", &s.0)
            .env_remove("XDG_STATE_HOME")
            .output()
            .unwrap(),
    );
    assert!(text.contains("Constraint: 禁止外传\nConstraint: 只读"));
    assert!(s.0.join(".local/state/pikanix/tasks.json").is_file());
}

#[test]
fn rejects_symlink_in_place_of_snapshot() {
    let s = State::new();
    s.ok(CREATE);
    let original = s.0.join("original");
    fs::rename(s.file(), &original).unwrap();
    std::os::unix::fs::symlink(&original, s.file()).unwrap();
    s.fails(CREATE);
    assert!(s.file().is_symlink());
}

#[test]
fn concurrent_writers_keep_every_task() {
    let s = State::new();
    let children: Vec<_> = (0..16)
        .map(|_| s.cli(CREATE).stdout(Stdio::piped()).spawn().unwrap())
        .collect();
    let mut ids: Vec<u64> = children
        .into_iter()
        .map(|child| {
            success(child.wait_with_output().unwrap())
                .trim()
                .parse()
                .unwrap()
        })
        .collect();
    ids.sort();
    assert_eq!(ids, (1..=16).collect::<Vec<_>>());
    assert_eq!(s.ok(&["task", "list"]).lines().count(), 16);
}
