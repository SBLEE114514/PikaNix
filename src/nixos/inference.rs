//! Optional CPU inference. Only the NixOS generation selects the executable.
//! The model can return positions, never a command, a task or an approval.
use super::{current_system, policy::store_name};
use crate::{
    application::plan::{Backend, Inference},
    domain::capability::Capability,
};
use anyhow::{Context, Result, ensure};
use rustix::fs::{MemfdFlags, OFlags, fcntl_setfl, memfd_create};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileExt, OpenOptionsExt},
            process::CommandExt,
        },
    },
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) struct LocalModel<'a>(pub &'a Path);

fn prompt(mode: Inference, instruction: &str, options: &[Capability]) -> Result<File> {
    let mut file = File::from(memfd_create("pikanix-prompt", MemfdFlags::CLOEXEC)?);
    let directive = match mode {
        Inference::Order => {
            "Order these independent operations according to the request. Return a JSON array containing each position exactly once. Keep the original order when unsure."
        }
        Inference::Suggest => {
            "Select only operations explicitly requested, in the requested order. Return a JSON array of distinct positions. Return [] for questions, negations, unsupported or ambiguous requests."
        }
    };
    writeln!(file, "{directive}")?;
    for (i, c) in options.iter().enumerate() {
        writeln!(
            file,
            "{}. {}@{}: {}",
            i + 1,
            c.name(),
            c.version(),
            c.description()
        )?;
    }
    write!(
        file,
        "Request: {}\nOrder:",
        serde_json::to_string(instruction)?
    )?;
    file.rewind()?;
    Ok(file)
}

fn grammar(mode: Inference, count: usize) -> String {
    if count == 0 {
        return r#"root ::= "[]""#.into();
    }
    let positions = (1..=count)
        .map(|i| format!(r#""{i}""#))
        .collect::<Vec<_>>()
        .join(" | ");
    // Bound length here. The application also checks unique, valid
    // positions independently of the backend and its grammar.
    let lengths = match mode {
        Inference::Order => count..=count,
        Inference::Suggest => 0..=count,
    };
    let root = lengths
        .map(|len| {
            if len == 0 {
                return r#""[]""#.to_owned();
            }
            let slots = vec!["slot"; len].join(r#" "," "#);
            format!(r#""[" {slots} "]""#)
        })
        .collect::<Vec<_>>()
        .join(" | ");
    format!("root ::= {root}\nslot ::= {positions}")
}

fn decode(bytes: &[u8]) -> Result<Vec<usize>> {
    let text = std::str::from_utf8(bytes)
        .context("invalid local model output")?
        .trim();
    // llama-completion prints this literal trailer after its end token.
    let json = text.strip_suffix(" [end of text]").unwrap_or(text);
    serde_json::from_str(json)
        .map_err(|_| anyhow::anyhow!("expected a JSON array of positions from local model"))
}

// Read the pinned runtime's dependency closure, so private project sources
// elsewhere in the store are not visible in the model's mount namespace.
fn runtime(system: &str, sandbox: &mut Command) -> Result<String> {
    let engine = fs::canonicalize(format!("{system}/sw/bin/llama-completion"))
        .context("install llama-completion in the current NixOS generation")?;
    let engine = engine.to_str().context("invalid inference runtime path")?;
    let root = engine
        .strip_suffix("/bin/llama-completion")
        .context("expected a packaged llama-completion")?;
    store_name(root)?;
    let mut query = Command::new(format!("{system}/sw/bin/nix-store"));
    query
        .env_clear()
        .env("NIX_REMOTE", "daemon")
        .env("NIX_CONFIG", "substitute = false\n")
        .args(["--query", "--requisites", root]);
    let paths = run(query, None, Duration::from_secs(10), 256 * 1024)
        .context("cannot inspect inference runtime closure")?;
    let paths = std::str::from_utf8(&paths)?;
    ensure!(
        paths.lines().any(|p| p == root),
        "missing inference runtime"
    );
    for path in paths.lines() {
        store_name(path)?;
        sandbox.args(["--ro-bind", path, path]);
    }
    Ok(engine.into())
}

impl Backend for LocalModel<'_> {
    fn infer(
        &self,
        mode: Inference,
        instruction: &str,
        options: &[Capability],
    ) -> Result<Vec<usize>> {
        ensure!(
            self.0.is_absolute(),
            "expected an absolute local model file path"
        );
        let model = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.0)
            .context("cannot open local model file")?;
        let mut magic = [0; 4];
        ensure!(
            model.metadata()?.is_file()
                && model.read_exact_at(&mut magic, 0).is_ok()
                && &magic == b"GGUF",
            "expected a regular GGUF model file"
        );
        let system = current_system().context("local inference requires a NixOS generation")?;
        let mut sandbox = Command::new(format!("{system}/sw/bin/bwrap"));
        sandbox
            .env_clear()
            .args([
                "--unshare-all",
                "--new-session",
                "--die-with-parent",
                "--clearenv",
                "--proc",
                "/proc",
                "--dev",
                "/dev",
                "--tmpfs",
                "/tmp",
                "--chdir",
                "/tmp",
                "--ro-bind-data",
                "0",
                "/prompt",
                "--ro-bind-fd",
            ])
            .arg(model.as_raw_fd().to_string())
            .arg("/model.gguf");
        let engine = runtime(&system, &mut sandbox)?;
        sandbox.stdin(prompt(mode, instruction, options)?).args([
            "--",
            &engine,
            "--model",
            "/model.gguf",
            "--file",
            "/prompt",
            "--offline",
            "--no-conversation",
            "--no-escape",
            "--no-display-prompt",
            "--no-warmup",
            "--threads",
            "1",
            "--threads-batch",
            "1",
            "--temp",
            "0",
            "-ngl",
            "0",
            "-c",
            "4096",
            "-n",
            "128",
            "--grammar",
            &grammar(mode, options.len()),
        ]);
        let bytes = run(sandbox, Some(&model), Duration::from_secs(120), 1024)
            .context("isolated llama-completion failed; check bubblewrap, runtime and model")?;
        decode(&bytes)
    }
}

fn run(mut cmd: Command, model: Option<&File>, budget: Duration, limit: usize) -> Result<Vec<u8>> {
    let fd = model.map(AsRawFd::as_raw_fd);
    if fd.is_none() {
        cmd.stdin(Stdio::null());
    }
    cmd.current_dir("/")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: only async-signal-safe system calls between fork and exec.
    // Keep Rust's error pipe until exec. Only bubblewrap receives the model FD.
    unsafe {
        cmd.pre_exec(move || {
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) == -1
            {
                return Err(io::Error::last_os_error());
            }
            if let Some(fd) = fd
                && libc::fcntl(fd, libc::F_SETFD, 0) == -1
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    let result = (|| {
        let mut pipe = child.stdout.take().context("no backend pipe")?;
        fcntl_setfl(&pipe, OFlags::NONBLOCK)?;
        let deadline = Instant::now() + budget;
        let mut buf = [0; 4096];
        let mut bytes = Vec::new();
        loop {
            ensure!(Instant::now() < deadline, "local backend timed out");
            match pipe.read(&mut buf) {
                Ok(0) => {
                    if let Some(exit) = child.try_wait()? {
                        ensure!(exit.success(), "local backend failed");
                        return Ok(bytes);
                    }
                }
                Ok(n) => {
                    ensure!(bytes.len() + n <= limit, "oversized local backend output");
                    bytes.extend_from_slice(&buf[..n]);
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                Err(e) => return Err(e.into()),
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_instruction_is_data_and_options_are_local_positions() {
        let mut prompt = prompt(
            Inference::Order,
            "space \"first\"",
            &[Capability::Space, Capability::CurrentSystem],
        )
        .unwrap();
        let mut body = String::new();
        prompt.read_to_string(&mut body).unwrap();
        assert!(
            body.contains("1. nix.store-space@1:") && body.contains("2. nixos.current-system@1:")
        );
        assert!(body.ends_with("Request: \"space \\\"first\\\"\"\nOrder:"));
        assert_eq!(
            grammar(Inference::Order, 2),
            "root ::= \"[\" slot \",\" slot \"]\"\nslot ::= \"1\" | \"2\""
        );
    }

    #[test]
    fn suggestion_grammar_permits_abstention_and_only_bounded_lists() {
        assert_eq!(grammar(Inference::Suggest, 0), r#"root ::= "[]""#);
        assert_eq!(
            grammar(Inference::Suggest, 3),
            r#"root ::= "[]" | "[" slot "]" | "[" slot "," slot "]" | "[" slot "," slot "," slot "]"
slot ::= "1" | "2" | "3""#
        );
    }

    #[test]
    fn only_a_single_position_array_is_decoded() {
        for text in ["[2,1]", "[2,1] [end of text]\n\n"] {
            assert_eq!(decode(text.as_bytes()).unwrap(), [2, 1]);
        }
        for text in [
            "[2,1] extra",
            "[2,1][1,2]",
            "[-1,2]",
            "[1.5,2]",
            r#"{"approved":true}"#,
            r#"["private-output"]"#,
        ] {
            let error = decode(text.as_bytes()).unwrap_err();
            assert!(!error.to_string().contains("private-output"));
        }
    }

    #[test]
    fn backend_errors_timeouts_and_excess_output_are_not_replies() {
        let call = |script: &str, budget| {
            let mut cmd = Command::new("/bin/sh");
            cmd.env_clear().args(["-c", script]);
            run(cmd, None, budget, 1024)
        };
        let budget = Duration::from_secs(3);
        assert_eq!(call("printf '[2,1]'", budget).unwrap(), b"[2,1]");
        assert!(call("echo '[2,1]'; exit 1", budget).is_err());
        assert!(call("printf '%5000s' flood", budget).is_err());
        assert!(call("while :; do :; done", Duration::from_millis(50)).is_err());
    }
}
