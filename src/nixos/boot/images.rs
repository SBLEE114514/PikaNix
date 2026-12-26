//! Explicit, point-in-time comparison of the configured default with the
//! Store. Never run an initrd appender or disclose image bytes or options.
use super::{entry_id, entry_system, entry_text, image_name, read_boot_file, unique};
use crate::{
    domain::evidence::{store_name, system_output},
    nixos::config::object,
};
use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{CWD, Mode, OFlags, ResolveFlags, openat2},
    process::geteuid,
};
use serde::{Deserialize, de::IgnoredAny};
use std::{
    fs::{File, Metadata},
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
};

const MAX_IMAGE: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Comparison {
    Match,
    Different,
    Unknown,
    Personalized,
}

#[derive(Debug)]
pub(crate) struct ImageReport {
    pub kernel: Comparison,
    pub initrd: Comparison,
    pub options: Comparison,
}

impl ImageReport {
    pub(crate) fn matches(&self) -> bool {
        [self.kernel, self.initrd, self.options] == [Comparison::Match; 3]
    }
}

#[derive(Deserialize)]
struct Spec {
    #[serde(rename = "org.nixos.bootspec.v1", deserialize_with = "object")]
    main: Main,
    #[serde(rename = "org.nixos.extra-initrd.v1")]
    extra: Option<IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Main {
    toplevel: String,
    init: String,
    kernel: String,
    initrd: String,
    initrd_secrets: Option<IgnoredAny>,
    kernel_params: Vec<String>,
}

pub(super) fn compare(root: &Path, esp: &File, entry: &str, system: &str) -> Result<ImageReport> {
    ensure!(entry_id(entry), "invalid configured boot entry");
    system_output(system)?;
    let file = Path::new("loader/entries").join(entry);
    let bytes = read_boot_file(esp, &file, 16384)?;
    let text = entry_text(entry, &bytes)?;
    ensure!(
        entry_system(root, text).as_deref() == Some(system),
        "configured boot entry changed"
    );
    let store = File::from(openat2(
        CWD,
        root.join("nix/store"),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?);
    let name = format!("{}/boot.json", &system["/nix/store/".len()..]);
    let (file, info) = open_file(&store, &name, true, 2 * 1024 * 1024)?;
    let mut data = vec![0u8; info.len() as usize];
    (&file).read_exact(&mut data)?;
    #[derive(Deserialize)]
    struct Record(#[serde(deserialize_with = "object")] Spec);
    let Record(spec) = serde_json::from_slice(&data)
        .ok()
        .context("invalid boot specification")?;
    let m = spec.main;
    ensure!(
        m.toplevel == system && m.init == format!("{system}/init") && spec.extra.is_none(),
        "unsupported or mismatched boot specification"
    );
    let options = format!("init={} {}", m.init, m.kernel_params.join(" "));
    let read = |field, path: &str| {
        let name = image_name(text, field)?;
        compare_bytes(&store, path, esp, &format!("EFI/nixos/{name}"))
    };
    let kernel = read("linux", &m.kernel);
    let initrd = m
        .initrd_secrets
        .is_none()
        .then(|| read("initrd", &m.initrd));
    // Keep both pairs open until the last read. A kernel can be
    // replaced at its original name while the initrd is being read.
    let (_, after) = open_file(&store, &name, true, 2 * 1024 * 1024)?;
    ensure!(same(&info, &after), "boot specification changed");
    let finish =
        |pair: Result<Compared>| pair.map_or(Comparison::Unknown, |p| p.finish(&store, esp));
    Ok(ImageReport {
        kernel: finish(kernel),
        initrd: initrd.map_or(Comparison::Personalized, finish),
        options: if unique(text, "options") == Some(options.trim_end()) {
            Comparison::Match
        } else {
            Comparison::Different
        },
    })
}

fn open_file(dir: &File, path: &str, store: bool, max: u64) -> Result<(File, Metadata)> {
    let fd = openat2(
        dir,
        path,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_XDEV | ResolveFlags::NO_SYMLINKS,
    )?;
    let file = File::from(fd);
    let meta = file.metadata()?;
    let forbidden = if store { 0o222 } else { 0o022 };
    ensure!(
        meta.is_file()
            && meta.uid() == geteuid().as_raw()
            && meta.mode() & forbidden == 0
            && (1..=max).contains(&meta.len()),
        "unsupported boot file"
    );
    Ok((file, meta))
}

fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}

struct ReadFile {
    path: String,
    file: File,
    before: Metadata,
}

impl ReadFile {
    fn open(dir: &File, path: &str, store: bool) -> Result<Self> {
        let (file, before) = open_file(dir, path, store, MAX_IMAGE)?;
        Ok(Self {
            path: path.into(),
            file,
            before,
        })
    }

    fn unchanged(&self, dir: &File, store: bool) -> bool {
        self.file.metadata().is_ok_and(|m| same(&self.before, &m))
            && open_file(dir, &self.path, store, MAX_IMAGE)
                .is_ok_and(|(_, m)| same(&self.before, &m))
    }
}

struct Compared {
    source: ReadFile,
    copy: ReadFile,
    equal: bool,
}

impl Compared {
    fn finish(self, store: &File, esp: &File) -> Comparison {
        if !self.source.unchanged(store, true) || !self.copy.unchanged(esp, false) {
            Comparison::Unknown
        } else if self.equal {
            Comparison::Match
        } else {
            Comparison::Different
        }
    }
}

fn compare_bytes(store: &File, path: &str, esp: &File, image: &str) -> Result<Compared> {
    let relative = path
        .strip_prefix("/nix/store/")
        .context("expected a Store image")?;
    let mut parts = relative.split('/');
    let package = parts.next().context("missing package name")?;
    store_name(&format!("/nix/store/{package}"))?;
    ensure!(
        parts.all(|s| !matches!(s, "" | "." | "..") && !s.contains(char::is_control)),
        "invalid Store image path"
    );
    let mut source = ReadFile::open(store, relative, true)?;
    let mut copy = ReadFile::open(esp, image, false)?;
    let mut equal = source.before.len() == copy.before.len();
    let mut left = source.before.len() as usize;
    let mut a = [0; 65536];
    let mut b = [0; 65536];
    while equal && left > 0 {
        let size = left.min(a.len());
        source.file.read_exact(&mut a[..size])?;
        copy.file.read_exact(&mut b[..size])?;
        equal = a[..size] == b[..size];
        left -= size;
    }
    Ok(Compared {
        source,
        copy,
        equal,
    })
}

#[test]
fn image_comparison_catches_kernel_replacement_while_checking_initrd() {
    use super::tests::{SYSTEM, fixture, image_spec};
    use std::fs;
    fixture(|root| {
        image_spec(root, |_| {});
        let store = File::open(root.join("nix/store")).unwrap();
        let esp = File::open(root).unwrap();
        let path = "EFI/nixos/kernel.efi";
        let kernel = compare_bytes(&store, &format!("{SYSTEM}/bzImage"), &esp, path).unwrap();
        fs::write(root.join("replacement"), "changed").unwrap();
        fs::rename(root.join("replacement"), root.join(path)).unwrap();
        let initrd = compare_bytes(
            &store,
            &format!("{SYSTEM}/initrd"),
            &esp,
            "EFI/nixos/initrd.efi",
        )
        .unwrap();
        assert_eq!(kernel.finish(&store, &esp), Comparison::Unknown);
        assert_eq!(initrd.finish(&store, &esp), Comparison::Match);
    });
}
