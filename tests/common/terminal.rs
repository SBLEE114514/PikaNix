use crate::common::State;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::FromRawFd,
        unix::{fs::PermissionsExt, net::UnixDatagram},
    },
    time::{Duration, Instant},
};

pub fn local_socket(s: &State) -> UnixDatagram {
    fs::set_permissions(&s.0, fs::Permissions::from_mode(0o700)).unwrap();
    // The CLI can see the socket, but a stream connection can never succeed.
    UnixDatagram::bind(s.0.join("pikanix-executor.sock")).unwrap()
}

pub fn terminal(s: &State, args: &[&str], input: &str) -> String {
    let (status, transcript) = run(s, args, input);
    if args.starts_with(&["plan", "check"]) && !args.contains(&"--reuse") {
        assert!(!status.success(), "{transcript}");
    }
    transcript
}

pub fn run(s: &State, args: &[&str], input: &str) -> (std::process::ExitStatus, String) {
    respond(s, args, "", input, || {})
}

pub fn respond(
    s: &State,
    args: &[&str],
    prompt: &str,
    input: &str,
    during_review: impl FnOnce(),
) -> (std::process::ExitStatus, String) {
    exchange(s, args, "", prompt, input, during_review)
}

pub fn exchange(
    s: &State,
    args: &[&str],
    initial: &str,
    prompt: &str,
    input: &str,
    during_review: impl FnOnce(),
) -> (std::process::ExitStatus, String) {
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty writes two new descriptors on success. Each is owned
    // once by a File. Null optional arguments select normal terminal defaults.
    let (mut master, slave) = unsafe {
        let result = libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(result, 0, "{}", io::Error::last_os_error());
        (File::from_raw_fd(master), File::from_raw_fd(slave))
    };
    let mut child = s
        .cli(args)
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    rustix::io::ioctl_fionbio(&master, true).unwrap();
    master.write_all(initial.as_bytes()).unwrap();
    let mut bytes = Vec::new();
    let mut before_input = Some(during_review);
    let status = loop {
        let status = child.try_wait().unwrap();
        let end = master.read_to_end(&mut bytes).unwrap_err();
        assert_eq!(end.kind(), io::ErrorKind::WouldBlock);
        if before_input.is_some() && String::from_utf8_lossy(&bytes).contains(prompt) {
            before_input.take().unwrap()();
            master.write_all(input.as_bytes()).unwrap();
            // Only the group confirmation gets input. Even with a real host policy,
            // every per-task approval prompt receives EOF.
            master.write_all(b"\x04\x04\x04\x04").unwrap();
        }
        if let Some(status) = status {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait().unwrap();
            panic!("timeout: {args:?} {}", String::from_utf8_lossy(&bytes));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let transcript = String::from_utf8(bytes).unwrap();
    assert!(
        before_input.is_none(),
        "missing prompt {prompt:?}: {transcript}"
    );
    (status, transcript)
}
