//! Real partial writes in a disposable test process. No production fault switch.
use super::json::Store;
use crate::{
    application::task::Repository,
    domain::{
        action::{Intent, Observation, Outcome},
        task::Change,
    },
};
use std::{
    env, fs,
    io::Write,
    os::unix::{fs::DirBuilderExt, fs::OpenOptionsExt, process::ExitStatusExt},
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

struct Directory(PathBuf);

impl Directory {
    fn new(original: &[u8]) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!("pikanix-write-{}-{nonce}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        let dir = Self(path);
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.0.join("tasks.json"))
            .unwrap()
            .write_all(original)
            .unwrap();
        dir
    }

    fn open(&self) -> Store {
        Store::for_test(self.0.clone())
    }

    fn snapshot(&self) -> Vec<u8> {
        fs::read(self.0.join("tasks.json")).unwrap()
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn begin() -> Change {
    Change::Begin(Intent {
        id: "build".into(),
        capability: "project.build".into(),
        capability_version: "1".into(),
        baseline: "original".into(),
    })
}

fn receipt() -> Change {
    Change::Receipt {
        action: "build".into(),
        attempt: 1,
        value: Observation {
            outcome: Outcome::Unknown,
            evidence: "job-42".into(),
        },
    }
}

extern "C" fn crash(_: libc::c_int) {
    // SAFETY: raise is async-signal-safe and targets only this process.
    unsafe { libc::raise(libc::SIGKILL) };
}

const LIMIT: &str = "PIKANIX_TEST_PARTIAL_WRITE_LIMIT";

fn child(limit: libc::rlim_t) {
    // An inherited test variable alone must never select an arbitrary store.
    let dir = env::current_dir().unwrap();
    let parent = rustix::process::getppid().unwrap().as_raw_pid();
    let name = dir.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with(&format!("pikanix-write-{parent}-")));
    let store = Store::for_test(dir);
    let change = if store.list().unwrap()[0].actions.is_empty() {
        begin()
    } else {
        receipt()
    };
    // Linux writes up to the limit. When write_all tries the remaining
    // bytes, SIGXFSZ terminates this child before the error cleanup runs.
    let bounds = libc::rlimit {
        rlim_cur: limit,
        rlim_max: limit,
    };
    // SAFETY: only the isolated test child changes its signal disposition
    // and file size limit. The handler and limit live through both calls.
    unsafe {
        assert_ne!(
            libc::signal(libc::SIGXFSZ, crash as *const () as libc::sighandler_t),
            libc::SIG_ERR
        );
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &bounds), 0);
    }
    let result = store.update(1, change);
    panic!("expected a partial write, got {result:?}");
}

#[test]
fn sigkill_mid_write_preserves_progress_and_exact_upgrade_backup() {
    if let Ok(limit) = env::var(LIMIT) {
        child(limit.parse().unwrap());
        return;
    }

    let raw = include_str!("../../tests/fixtures/tasks-v1.json")
        .replace("1000", &rustix::process::geteuid().as_raw().to_string());
    let original = raw.as_bytes();
    let control = Directory::new(original);
    control.open().update(1, begin()).unwrap();
    let intent = control.snapshot();
    assert!(intent.len() / 2 > original.len());
    control.open().update(1, receipt()).unwrap();
    let recorded = control.snapshot();

    enum Cut {
        Backup,
        Intent,
        Receipt,
    }
    for cut in [Cut::Backup, Cut::Intent, Cut::Receipt] {
        let dir = Directory::new(original);
        let (target, expected, retry): (&[u8], &[u8], fn() -> Change) = match cut {
            Cut::Backup => (original, &intent, begin),
            Cut::Intent => (&intent, &intent, begin),
            Cut::Receipt => {
                dir.open().update(1, begin()).unwrap();
                (&recorded, &recorded, receipt)
            }
        };
        let before = dir.snapshot();
        let prior = dir.open().list().unwrap();
        let limit = target.len() / 2;
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "storage::interruption::sigkill_mid_write_preserves_progress_and_exact_upgrade_backup",
            ])
            .current_dir(&dir.0)
            .env(LIMIT, limit.to_string())
            .output()
            .unwrap();
        assert_eq!(output.status.signal(), Some(libc::SIGKILL), "{output:?}");

        let fragment = fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "tmp"))
            .unwrap();
        assert_eq!(fs::read(fragment).unwrap(), &target[..limit]);
        assert_eq!(dir.snapshot(), before);
        assert_eq!(dir.open().list().unwrap(), prior);
        let backup = dir.0.join("tasks.v1.json.bak");
        if matches!(cut, Cut::Backup) {
            assert!(!backup.exists());
        } else {
            assert_eq!(fs::read(&backup).unwrap(), original);
        }

        for _ in 0..2 {
            dir.open().update(1, retry()).unwrap();
            assert_eq!(dir.snapshot(), expected);
            assert_eq!(fs::read(&backup).unwrap(), original);
        }
    }
}
