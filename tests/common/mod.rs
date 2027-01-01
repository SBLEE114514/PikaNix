use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub const CREATE: &[&str] = &[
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

pub struct State(pub PathBuf);
impl State {
    pub fn new() -> Self {
        Self::at(SystemTime::now())
    }
    pub fn at(time: SystemTime) -> Self {
        // Parallel tests can observe the same clock tick in one process.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "pikanix-{}-{}-{}",
            std::process::id(),
            time.duration_since(UNIX_EPOCH).unwrap().as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    pub fn cli(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pikanix"));
        c.env("XDG_STATE_HOME", &self.0)
            .env("XDG_RUNTIME_DIR", &self.0)
            .env_remove("HOME")
            .args(args);
        c
    }
    pub fn ok(&self, args: &[&str]) -> String {
        success(self.cli(args).output().unwrap())
    }
    pub fn fails(&self, args: &[&str]) {
        let out = self.cli(args).output().unwrap();
        assert!(!out.status.success() && !out.stderr.is_empty(), "{out:?}");
    }
    pub fn file(&self) -> PathBuf {
        self.0.join("pikanix/tasks.json")
    }
}
impl Drop for State {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
pub fn success(out: Output) -> String {
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}
