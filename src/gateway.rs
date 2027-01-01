//! The wire request carries no paths, program text, credentials or approval.
use crate::{
    application::execution::{self, Call, ExecutionStore, Host, Mode},
    domain::{action::Step, capability::Capability},
    storage::json::Store,
};
use anyhow::{Context, Result, ensure};
use rustix::{net::sockopt::socket_peercred, process::geteuid};
use serde::{Deserialize, Serialize};
use std::os::unix::{
    fs::{FileTypeExt, OpenOptionsExt, PermissionsExt},
    net::UnixListener,
};
use std::{
    env, fs,
    io::{Read, Write},
    net::Shutdown,
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::PathBuf,
    time::{Duration, Instant},
};

const PROTOCOL: u32 = 2;
const MAX_FRAME: usize = 4096;
// A separate fixed exchange carries no request identity or authority.
// Older executors discard this frame. No reply means unknown.
const PING: &[u8] = br#"{"ping":1}"#;

fn pong() -> String {
    format!(r#"{{"pong":1,"protocol":{PROTOCOL}}}"#)
}

pub(crate) fn ping() -> Result<()> {
    use rustix::net::{
        AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with,
    };
    let addr = SocketAddrUnix::new(socket()?)?;
    let fd = socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )?;
    // A full listener queue must not block a readiness check.
    connect(&fd, &addr)?;
    let mut stream = UnixStream::from(fd);
    ensure!(
        socket_peercred(&stream)?.uid == geteuid(),
        "executor owner mismatch"
    );
    stream.write_all(PING)?;
    stream.shutdown(Shutdown::Write)?;
    stream.set_nonblocking(false)?;
    let reply = read_frame(&stream, Duration::from_secs(1))?;
    ensure!(reply == pong().as_bytes(), "unexpected executor response");
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    protocol: u32,
    submitted_ms: u64,
    policy_revision: u64,
    device: u64,
    inode: u64,
    task: u64,
    action: String,
    capability: String,
    version: String,
    handoff: u64,
    mode: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    protocol: u32,
    task: u64,
    action: String,
    status: String,
}

pub(crate) fn socket_present() -> bool {
    socket()
        .and_then(|path| Ok(fs::symlink_metadata(path)?))
        .is_ok_and(|meta| meta.file_type().is_socket() && meta.uid() == geteuid().as_raw())
}

fn socket() -> Result<PathBuf> {
    let dir = PathBuf::from(
        env::var_os("XDG_RUNTIME_DIR").context("executor unavailable: missing XDG_RUNTIME_DIR")?,
    );
    let meta = fs::symlink_metadata(&dir)?;
    ensure!(
        dir.is_absolute()
            && meta.is_dir()
            && meta.uid() == geteuid().as_raw()
            && meta.mode() & 0o077 == 0,
        "executor requires a private XDG_RUNTIME_DIR owned by the current user"
    );
    Ok(dir.join("pikanix-executor.sock"))
}

fn read_frame(mut stream: &UnixStream, budget: Duration) -> Result<Vec<u8>> {
    let deadline = Instant::now() + budget;
    let mut buf = vec![0; MAX_FRAME + 1];
    let mut used = 0;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "executor frame deadline exceeded");
        stream.set_read_timeout(Some(remaining))?;
        let count = stream.read(&mut buf[used..])?;
        if count == 0 {
            ensure!(buf[0] == b'{', "invalid executor frame");
            buf.truncate(used);
            return Ok(buf);
        }
        used += count;
        ensure!(used <= MAX_FRAME, "oversized executor frame");
    }
}

pub(crate) struct Verified {
    pub status: String,
    pub evidence: String,
    pub baseline: String,
    pub facts: Option<crate::domain::evidence::Facts>,
}

pub fn submit(store: &Store, call: &Call) -> Result<Verified> {
    call.validate()?;
    let (device, inode) = store.identity()?;
    let policy_revision = store.guarded((device, inode), call.task, |task, _| {
        Ok(task.authority.revision)
    })?;
    submit_at(store, call, (device, inode), policy_revision)
}

// A plan can wait behind another step. Preserve the original store and
// authority revision instead of adopting new permissions during the wait.
pub(crate) fn submit_at(
    store: &Store,
    call: &Call,
    (device, inode): (u64, u64),
    policy_revision: u64,
) -> Result<Verified> {
    call.validate()?;
    let mut stream =
        UnixStream::connect(socket()?).context("executor unavailable; no local fallback")?;
    ensure!(
        socket_peercred(&stream)?.uid == geteuid(),
        "executor owner mismatch"
    );
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let request = Request {
        protocol: PROTOCOL,
        submitted_ms: call.submitted_ms,
        policy_revision,
        device,
        inode,
        task: call.task,
        action: call.action.clone(),
        capability: call.capability.name().into(),
        version: call.version.clone(),
        handoff: call.handoff,
        mode: match call.mode {
            Mode::Run => "run",
            Mode::Reconcile => "reconcile",
        }
        .into(),
    };
    stream.write_all(&serde_json::to_vec(&request)?)?;
    stream.shutdown(Shutdown::Write)?;
    let response = read_frame(&stream, Duration::from_secs(135))
        .context("lost executor reply; inspect the original action before retrying")?;
    let reply: Reply = serde_json::from_slice(&response).context("invalid executor reply")?;
    ensure!(
        reply.protocol == PROTOCOL && reply.task == call.task && reply.action == call.action,
        "executor reply mismatch"
    );
    ensure!(
        reply.status != "ApprovalRequired",
        "task approval required; inspect pikanix policy explain {} {} --version {}",
        call.task,
        call.capability.name(),
        call.version
    );
    ensure!(
        reply.status != "Expired",
        "request expired in queue before reservation; check task show before resubmitting"
    );
    if reply.status == "NeedsReview"
        && call.mode == Mode::Reconcile
        && call.capability.requires_receipt()
    {
        let evidence = store.guarded((device, inode), call.task, |task, _| {
            let action = task.action(&call.action)?;
            ensure!(
                action.execution.is_some()
                    && action.latest() == Step::NeedsReview
                    && action.intent.capability == call.capability.name()
                    && task.handoff == call.handoff,
                "executor reply does not match unresolved action"
            );
            Ok(action.attempts[0]
                .receipt
                .as_ref()
                .context("missing observation")?
                .evidence
                .clone())
        })?;
        let operation = if call.capability == Capability::Restart {
            "restart"
        } else {
            "trial"
        };
        anyhow::bail!(
            "NeedsReview: current state only, {operation} outcome unknown. Evidence: {evidence}. Inspect pikanix action show {} {}. Do not replay.",
            call.task,
            call.action
        );
    }
    ensure!(
        matches!(
            (call.mode, reply.status.as_str()),
            (Mode::Run, "Verified") | (Mode::Reconcile, "Reconciled") | (_, "Recorded")
        ),
        "executor declined or outcome uncertain; check task show and executor policy"
    );
    store.guarded((device, inode), call.task, |task, _| {
        let action = task.action(&call.action)?;
        ensure!(
            action.execution.is_some()
                && action.latest() == Step::Verified
                && action.intent.capability == call.capability.name()
                && action.intent.capability_version == call.version
                && task.handoff == call.handoff,
            "executor reply does not match durable action"
        );
        Ok(Verified {
            status: reply.status,
            baseline: action.intent.baseline.clone(),
            facts: action.execution.as_ref().and_then(|e| e.facts.clone()),
            evidence: task
                .artifact(&format!("result.{}", call.action))?
                .reference
                .clone(),
        })
    })
}

fn decode(frame: &[u8]) -> Result<((u64, u64), u64, Call)> {
    let r: Request = serde_json::from_slice(frame)?;
    ensure!(r.protocol == PROTOCOL, "unsupported executor protocol");
    let call = Call {
        submitted_ms: r.submitted_ms,
        task: r.task,
        action: r.action,
        capability: Capability::lookup(&r.capability)?,
        version: r.version,
        handoff: r.handoff,
        mode: match r.mode.as_str() {
            "run" => Mode::Run,
            "reconcile" => Mode::Reconcile,
            _ => anyhow::bail!("unknown mode"),
        },
    };
    call.validate()?;
    Ok(((r.device, r.inode), r.policy_revision, call))
}

fn handle(mut stream: UnixStream, store: &Store, host: &impl Host) -> Result<()> {
    let peer = socket_peercred(&stream)?.uid;
    ensure!(peer == geteuid(), "different user");
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let frame = read_frame(&stream, Duration::from_secs(3))?;
    if frame == PING {
        stream.write_all(pong().as_bytes())?;
        return Ok(());
    }
    let (identity, policy_revision, call) = decode(&frame)?;
    let status = if call.check_age(execution::boot_ms()?).is_err() {
        "Expired"
    } else {
        match execution::execute(store, identity, peer.as_raw(), policy_revision, &call, host) {
            Ok(status) => status,
            Err(e) if e.is::<execution::ApprovalRequired>() => "ApprovalRequired",
            Err(_) => "Denied",
        }
    };
    let reply = Reply {
        protocol: PROTOCOL,
        task: call.task,
        action: call.action,
        status: status.into(),
    };
    stream.write_all(&serde_json::to_vec(&reply)?)?;
    Ok(())
}

/// One foreground, unprivileged executor per user. Control commands use the
/// independent state lock so they do not queue behind a long-running job.
pub fn serve(store: &Store, host: &impl Host) -> Result<()> {
    ensure!(!geteuid().is_root(), "refusing to run the executor as root");
    let path = socket()?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.with_extension("lock"))?;
    ensure!(lock.metadata()?.is_file(), "invalid executor lock");
    lock.try_lock().context("another executor is active")?;
    if let Ok(meta) = fs::symlink_metadata(&path) {
        ensure!(
            meta.file_type().is_socket() && meta.uid() == geteuid().as_raw(),
            "invalid executor socket"
        );
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    for stream in listener.incoming() {
        // Never copy client text, policy data or raw command errors into logs.
        let _ = handle(stream?, store, host);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ping_is_exact_and_cannot_address_a_task_or_open_the_store() {
        let dir = std::env::temp_dir().join(format!("pikanix-ping-{}", std::process::id()));
        let store = Store::for_test(dir.clone());
        for (body, accepted) in [
            (r#"{"ping":1}"#, true),
            (r#"{"ping":2}"#, false),
            (r#"{"ping":1,"task":1}"#, false),
            (r#"{"ping":1,"ping":1}"#, false),
        ] {
            let (mut client, server) = UnixStream::pair().unwrap();
            client.write_all(body.as_bytes()).unwrap();
            client.shutdown(Shutdown::Write).unwrap();
            assert_eq!(
                handle(server, &store, &crate::nixos::NixOS).is_ok(),
                accepted,
                "{body}"
            );
            let mut reply = String::new();
            client.read_to_string(&mut reply).unwrap();
            assert_eq!(
                reply,
                if accepted {
                    r#"{"pong":1,"protocol":2}"#
                } else {
                    ""
                }
            );
        }
        assert!(!dir.exists());
    }

    #[test]
    fn frames_are_bounded_even_when_a_peer_does_not_close() {
        let (mut sender, receiver) = UnixStream::pair().unwrap();
        sender.write_all(b"{}").unwrap();
        assert!(read_frame(&receiver, Duration::ZERO).is_err());
        sender.write_all(&[b'a'; MAX_FRAME]).unwrap();
        assert!(read_frame(&receiver, Duration::from_secs(1)).is_err());

        let (mut sender, receiver) = UnixStream::pair().unwrap();
        sender.write_all(b"{}").unwrap();
        sender.shutdown(Shutdown::Write).unwrap();
        assert_eq!(
            read_frame(&receiver, Duration::from_secs(1)).unwrap(),
            b"{}"
        );
    }

    #[test]
    fn request_cannot_self_authorize_or_supply_identity_or_programs() {
        let json = serde_json::json!({
            "protocol":2,"policy_revision":0, "submitted_ms":execution::boot_ms().unwrap(), "device":1, "inode":1,
            "task":1, "action":"read", "capability":"nixos.current-system",
            "version":"1", "handoff":0, "mode":"run"
        })
        .to_string();
        assert!(decode(json.as_bytes()).is_ok());
        for name in ["nix.try-jq", "nix.try-ripgrep", "nix.try-yq-go"] {
            let trial = json.replace("nixos.current-system", name);
            let (_, _, call) = decode(trial.as_bytes()).unwrap();
            assert_eq!(call.capability.name(), name);
            for field in ["args", "stdin", "shell", "path", "output", "env", "network"] {
                let extra = format!(r#"{{"{field}":"untrusted",{}"#, &trial[1..]);
                assert!(decode(extra.as_bytes()).is_err(), "{name} {field}");
            }
        }
        for key in [
            "approved", "agent", "decision", "uid", "executor", "shell", "path", "policy", "url",
            "send", "evidence",
        ] {
            let extra = format!(r#"{{"{key}":true,{}"#, &json[1..]);
            assert!(decode(extra.as_bytes()).is_err(), "{key}");
        }
        for (before, after) in [
            ("protocol\":2", "protocol\":1"),
            ("current-system", "switch"),
            ("\"run\"", "\"export\""),
            ("\"read\"", "\"../file\""),
            ("\"1\"", "\"9\""),
        ] {
            assert!(
                decode(json.replace(before, after).as_bytes()).is_err(),
                "{after}"
            );
        }
    }
}
