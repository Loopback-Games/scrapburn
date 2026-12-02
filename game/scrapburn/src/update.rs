//! Verified, side-by-side updates from GitHub Releases.
//!
//! The original executable remains the entry point. A single atomic rename publishes a
//! complete release directory; launchers ignore the private download and extraction area.

mod zip;

use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use sha2::{Digest, Sha256};

pub use zip::ZipError;

/// Written into every packaged install by `tools/package.py`. Builds run from a
/// source checkout have no marker and never look for updates.
pub const MARKER: &str = "scrapburn.release";
/// Set to any value to switch the updater off.
pub const DISABLE_ENV: &str = "SCRAPBURN_NO_UPDATE";
const SUMS: &str = "SHA256SUMS";
/// Staging directory inside the install.
const RELEASES: &str = ".scrapburn-releases";
const STAGING: &str = "incoming";
const MAX_ARCHIVE: u64 = 2 << 30;
const MAX_UNPACKED: u64 = 4 << 30;
const MAX_METADATA: u64 = 1 << 20;
/// The whole update check, start to finish. Offline, it gives up quickly and the
/// title screen simply never offers an update; play is never blocked on it.
const CHECK_TIMEOUT: Duration = Duration::from_secs(8);
/// Looking up and connecting to GitHub, for the check and the download alike.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(3);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// A stalled download gives up after this long without data.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// A release version, `vMAJOR.MINOR.PATCH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl Version {
    /// The version this binary was built as.
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("Cargo versions are MAJOR.MINOR.PATCH")
    }

    /// Parses `1.2.3` or `v1.2.3`. Pre-release and build suffixes are rejected so a
    /// test tag is never offered as an update.
    pub fn parse(s: &str) -> Option<Self> {
        let mut parts = s.strip_prefix('v').unwrap_or(s).split('.');
        let mut next = || {
            parts
                .next()
                .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))?
                .parse()
                .ok()
        };
        let v = Self(next()?, next()?, next()?);
        parts.next().is_none().then_some(v)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("can't reach GitHub: {0}")]
    Http(String),
    #[error("the release is missing {0}")]
    Incomplete(&'static str),
    #[error("the download failed its checksum")]
    Checksum,
    #[error(transparent)]
    Archive(#[from] ZipError),
    #[error("can't write to the install folder: {0}")]
    Io(#[from] io::Error),
    #[error("unexpected reply from GitHub")]
    BadReply,
}

impl From<ureq::Error> for UpdateError {
    fn from(e: ureq::Error) -> Self {
        Self::Http(e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Asset {
    url: String,
    size: u64,
    /// GitHub's own `sha256:` digest of the upload, when the API reports one.
    digest: Option<String>,
}

/// A newer release with an archive for this platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    tag: String,
    archive_name: String,
    archive: Asset,
    sums: Asset,
}

/// News from a background check or install.
#[derive(Debug)]
pub enum Event {
    /// A newer release is available.
    Available(Release),
    /// Already on the latest release (or none is published yet).
    Current,
    /// Download progress, 0 to 100.
    Progress(u8),
    /// Installed. Start this executable and exit.
    Installed(PathBuf),
    Failed(UpdateError),
}

/// `owner/repo` on GitHub, from the crate's `repository` field.
pub fn repository() -> &'static str {
    env!("CARGO_PKG_REPOSITORY")
        .trim_start_matches("https://github.com/")
        .trim_end_matches('/')
}

/// The install directory, if this is a packaged install that may update itself.
/// These checks are all local, so a launch that will not update never touches the
/// network.
pub fn install_dir() -> Option<PathBuf> {
    if std::env::var_os(DISABLE_ENV).is_some() || archive_name("v0.0.0").is_none() {
        return None;
    }
    package_root(&std::env::current_exe().ok()?.canonicalize().ok()?)
}

fn package_root(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    if !dir.join(MARKER).is_file() {
        return None;
    }
    if dir
        .parent()?
        .file_name()
        .is_some_and(|name| name == RELEASES)
        && dir.file_name()?.to_str().and_then(Version::parse).is_some()
    {
        return dir.parent()?.parent().map(Path::to_owned);
    }
    Some(dir.to_owned())
}

fn game_exe(dir: &Path) -> PathBuf {
    dir.join(format!("scrapburn{}", std::env::consts::EXE_SUFFIX))
}

/// Discover complete published packages, ignoring partial extractions and unrelated files.
fn installed(dir: &Path) -> io::Result<Vec<(Version, PathBuf)>> {
    let entries = match fs::read_dir(dir.join(RELEASES)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut releases = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if let Some(version) = entry.file_name().to_str().and_then(Version::parse)
            && entry.file_type()?.is_dir()
            && game_exe(&path).is_file()
            && fs::read_to_string(path.join(MARKER))
                .ok()
                .is_some_and(|tag| Version::parse(tag.trim()) == Some(version))
        {
            releases.push((version, path));
        }
    }
    releases.sort_unstable_by_key(|(version, _)| *version);
    Ok(releases)
}

pub enum Launch {
    /// Hold a shared lock for the lifetime of a running side-by-side release.
    Run(Option<File>),
    Forwarded(std::process::ExitStatus),
}

/// Select an already installed update before loading assets or opening the window.
/// On Unix exec preserves signals, pipes and PID for callers such as the race helper.
pub fn launch_installed() -> io::Result<Launch> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let Some(dir) = package_root(&exe) else {
        return Ok(Launch::Run(None));
    };
    let lease = if exe.parent() == Some(&dir) {
        None
    } else {
        let file = File::open(lease_path(exe.parent().ok_or(io::ErrorKind::InvalidInput)?))?;
        file.lock_shared()?;
        Some(file)
    };
    let Some((version, selected)) = installed(&dir)?.pop() else {
        return Ok(Launch::Run(lease));
    };
    if version <= Version::current() || game_exe(&selected) == exe {
        return Ok(Launch::Run(lease));
    }
    let mut command = std::process::Command::new(game_exe(&selected));
    command.args(std::env::args_os().skip(1));
    #[cfg(unix)]
    let error = {
        use std::os::unix::process::CommandExt;
        command.exec()
    };
    #[cfg(not(unix))]
    let error = match command.status() {
        Ok(status) => return Ok(Launch::Forwarded(status)),
        Err(error) => error,
    };
    log::warn!("starting the installed update failed, using this release: {error}");
    Ok(Launch::Run(lease))
}

fn install_lock(dir: &Path) -> io::Result<File> {
    let store = dir.join(RELEASES);
    fs::create_dir_all(&store)?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(store.join("install.lock"))?;
    lock.try_lock().map_err(io::Error::from)?;
    Ok(lock)
}

fn clear_staging(staging: &Path) -> io::Result<()> {
    match fs::remove_dir_all(staging) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// The archive `tools/package.py` names for `tag` on this platform.
pub fn archive_name(tag: &str) -> Option<String> {
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "windows" => "windows",
        "macos" => "darwin",
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        _ => return None,
    };
    Some(format!("scrapburn-{tag}-{os}-{arch}.zip"))
}

/// Checks for a newer release on a background thread.
pub fn spawn_check(dir: PathBuf) -> Receiver<Event> {
    spawn(move |_| {
        let staging = dir.join(RELEASES).join(STAGING);
        if staging.exists()
            && let Ok(_lock) = install_lock(&dir)
        {
            clear_staging(&staging)?;
        }
        Ok(match check(Version::current())? {
            Some(release) => Event::Available(release),
            None => Event::Current,
        })
    })
}

/// Downloads and installs `release` into `dir` on a background thread.
pub fn spawn_install(release: Release, dir: PathBuf) -> Receiver<Event> {
    spawn(move |tx| {
        let progress = |p| {
            let _ = tx.send(Event::Progress(p));
        };
        install(&release, &dir, &progress).map(Event::Installed)
    })
}

fn spawn(
    work: impl FnOnce(&Sender<Event>) -> Result<Event, UpdateError> + Send + 'static,
) -> Receiver<Event> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let event = work(&tx).unwrap_or_else(Event::Failed);
        let _ = tx.send(event);
    });
    rx
}

/// An HTTPS-only client. `total` caps a whole request, body included.
fn agent(total: Option<Duration>) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    ureq::config::Config::builder()
        .https_only(true)
        .tls_config(tls)
        .user_agent(concat!("scrapburn/", env!("CARGO_PKG_VERSION")))
        .timeout_global(total)
        .timeout_resolve(Some(RESOLVE_TIMEOUT))
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_per_read(Some(READ_TIMEOUT))
        .build()
        .new_agent()
}

/// The latest published release, if it is newer than `current` and has an archive
/// for this platform.
pub fn check(current: Version) -> Result<Option<Release>, UpdateError> {
    let url = format!(
        "https://api.github.com/repos/{}/releases/latest",
        repository()
    );
    let response = agent(Some(CHECK_TIMEOUT))
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call();
    let mut response = match response {
        // No release has been published yet.
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        other => other?,
    };
    let reader = response
        .body_mut()
        .with_config()
        .limit(MAX_METADATA)
        .reader();
    let json: serde_json::Value =
        serde_json::from_reader(reader).map_err(|_| UpdateError::BadReply)?;
    let Some(name) = json["tag_name"].as_str().and_then(archive_name) else {
        return Ok(None);
    };
    parse_release(&json, current, &name)
}

fn parse_release(
    json: &serde_json::Value,
    current: Version,
    archive_name: &str,
) -> Result<Option<Release>, UpdateError> {
    if json["draft"].as_bool() != Some(false) || json["prerelease"].as_bool() != Some(false) {
        return Ok(None);
    }
    let tag = json["tag_name"].as_str().ok_or(UpdateError::BadReply)?;
    let Some(version) = Version::parse(tag).filter(|v| *v > current) else {
        return Ok(None);
    };
    let assets = json["assets"].as_array().ok_or(UpdateError::BadReply)?;
    let find = |wanted: &str| {
        assets
            .iter()
            .find(|a| a["name"].as_str() == Some(wanted))
            .and_then(|a| {
                let url = a["browser_download_url"].as_str()?;
                let release_path =
                    format!("https://github.com/{}/releases/download/", repository());
                url.starts_with(&release_path).then(|| Asset {
                    url: url.to_string(),
                    size: a["size"].as_u64().unwrap_or(0),
                    digest: a["digest"]
                        .as_str()
                        .and_then(|d| d.strip_prefix("sha256:"))
                        .map(str::to_ascii_lowercase),
                })
            })
    };
    let Some(archive) = find(archive_name) else {
        // Nothing published for this platform.
        return Ok(None);
    };
    let sums = find(SUMS).ok_or(UpdateError::Incomplete(SUMS))?;
    Ok(Some(Release {
        version,
        tag: tag.to_string(),
        archive_name: archive_name.to_string(),
        archive,
        sums,
    }))
}

/// Downloads, verifies and publishes `release`. Returns the new executable.
pub fn install(
    release: &Release,
    dir: &Path,
    progress: &dyn Fn(u8),
) -> Result<PathBuf, UpdateError> {
    let _lock = install_lock(dir)?;
    let staging = dir.join(RELEASES).join(STAGING);
    clear_staging(&staging)?;
    let mut previous = installed(dir)?;
    if let Some((version, active)) = previous.pop()
        && version >= release.version
    {
        return Ok(game_exe(&active));
    }
    fs::create_dir_all(&staging)?;
    let result = download_and_publish(release, dir, &staging, progress);
    if result.is_ok() {
        // Keep the preceding version for rollback and any older instance still playing.
        for (_, obsolete) in previous {
            if let Err(e) = retire(&obsolete, &staging) {
                log::debug!("keeping {}: {e}", obsolete.display());
            }
        }
    }
    if let Err(e) = clear_staging(&staging) {
        log::warn!("cleaning update staging: {e}");
    }
    result
}

// A sibling lock can stay open while the package directory is renamed on Windows.
fn lease_path(package: &Path) -> PathBuf {
    package.with_added_extension("lock")
}

// The caller owns the install lock. Moving into staging makes interrupted cleanup retryable.
fn retire(obsolete: &Path, staging: &Path) -> io::Result<()> {
    let lock = lease_path(obsolete);
    let lease = File::open(&lock)?;
    lease.try_lock().map_err(io::Error::from)?;
    let name = obsolete.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    fs::rename(obsolete, staging.join(name))?;
    drop(lease);
    fs::remove_file(lock)
}

fn download_and_publish(
    release: &Release,
    dir: &Path,
    staging: &Path,
    progress: &dyn Fn(u8),
) -> Result<PathBuf, UpdateError> {
    // No overall cap: a large download on a slow link is fine while data flows.
    let agent = agent(None);
    let mut sums = String::new();
    agent
        .get(&release.sums.url)
        .call()?
        .body_mut()
        .with_config()
        .limit(MAX_METADATA)
        .reader()
        .read_to_string(&mut sums)?;
    let expected = expected_sum(&sums, &release.archive_name)
        .ok_or(UpdateError::Incomplete("a checksum for this platform"))?;
    if release
        .archive
        .digest
        .as_deref()
        .is_some_and(|d| d != expected)
    {
        return Err(UpdateError::Checksum);
    }
    let archive = staging.join(&release.archive_name);
    let mut response = agent.get(&release.archive.url).call()?;
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_ARCHIVE)
        .reader();
    let actual = save_hashed(body, &archive, release.archive.size, progress)?;
    if actual != expected {
        return Err(UpdateError::Checksum);
    }
    publish(&archive, &release.tag, dir)
}

/// Publishes the verified package with a single same-filesystem rename.
fn publish(archive: &Path, tag: &str, dir: &Path) -> Result<PathBuf, UpdateError> {
    let staging = dir.join(RELEASES).join(STAGING);
    let unpacked = staging.join("new");
    fs::create_dir_all(&staging)?;
    zip::extract(archive, &unpacked, MAX_UNPACKED)?;
    let root_name = archive
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_suffix(".zip"))
        .ok_or(UpdateError::Incomplete("the archive name"))?;
    let root = unpacked.join(root_name);
    let exe_name = format!("scrapburn{}", std::env::consts::EXE_SUFFIX);
    let marker = fs::read_to_string(root.join(MARKER)).unwrap_or_default();
    if !root.join(&exe_name).is_file() || marker.trim() != tag {
        return Err(UpdateError::Incomplete("the game"));
    }
    let version = Version::parse(tag).ok_or(UpdateError::BadReply)?;
    let destination = dir.join(RELEASES).join(version.to_string());
    File::create(lease_path(&destination))?;
    fs::rename(root, &destination)?;
    Ok(destination.join(exe_name))
}

/// Streams `body` to `path`, returning its SHA-256 as lowercase hex.
fn save_hashed(
    mut body: impl Read,
    path: &Path,
    expected_len: u64,
    progress: &dyn Fn(u8),
) -> Result<String, UpdateError> {
    let mut out = BufWriter::new(File::create(path)?);
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    let mut shown = u8::MAX;
    loop {
        let n = body.read(&mut buf)?;
        if n == 0 {
            break;
        }
        done += n as u64;
        hash.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        if let Some(p) = done.saturating_mul(100).checked_div(expected_len) {
            let p = p.min(100) as u8;
            if p != shown {
                shown = p;
                progress(p);
            }
        }
    }
    out.flush()?;
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The checksum `sha256sum` printed for `name`.
fn expected_sum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

#[cfg(test)]
mod tests {
    use super::zip::tests::{Member, build, scratch};
    use super::*;
    use serde_json::json;

    #[test]
    fn versions_parse_and_order() {
        assert_eq!(Version::parse("v1.2.3"), Some(Version(1, 2, 3)));
        assert_eq!(Version::parse("0.10.0"), Some(Version(0, 10, 0)));
        for bad in [
            "",
            "v1.2",
            "1.2.3.4",
            "v1.2.3-rc1",
            "1.x.3",
            "v1..3",
            "+1.2.3",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert!(Version(0, 10, 0) > Version(0, 9, 9));
        assert_eq!(Version(1, 2, 3).to_string(), "v1.2.3");
        assert!(Version::parse(&Version::current().to_string()).is_some());
    }

    #[test]
    fn repository_comes_from_the_cargo_manifest() {
        assert_eq!(repository(), "Loopback-Games/scrapburn");
    }

    fn release_json(tag: &str, assets: &[&str]) -> serde_json::Value {
        let base = format!(
            "https://github.com/{}/releases/download/{tag}",
            repository()
        );
        json!({
            "tag_name": tag, "draft": false, "prerelease": false,
            "assets": assets.iter().map(|n| json!({
                "name": n, "size": 10, "browser_download_url": format!("{base}/{n}"),
                "digest": "sha256:ABCD",
            })).collect::<Vec<_>>(),
        })
    }

    #[test]
    fn offers_only_newer_complete_releases_for_this_platform() {
        let name = "scrapburn-v0.2.0-linux-x86_64.zip";
        let now = Version(0, 1, 0);
        let json = release_json("v0.2.0", &[name, SUMS]);
        let release = parse_release(&json, now, name).unwrap().unwrap();
        assert_eq!(release.version, Version(0, 2, 0));
        assert_eq!(release.archive.digest.as_deref(), Some("abcd"));
        assert_eq!(parse_release(&json, Version(0, 2, 0), name).unwrap(), None);
        let other = release_json("v0.2.0", &["scrapburn-v0.2.0-windows-x86_64.zip", SUMS]);
        assert_eq!(parse_release(&other, now, name).unwrap(), None);
        let unsummed = release_json("v0.2.0", &[name]);
        assert!(matches!(
            parse_release(&unsummed, now, name),
            Err(UpdateError::Incomplete(_))
        ));
        let mut pre = json.clone();
        pre["prerelease"] = json!(true);
        assert_eq!(parse_release(&pre, now, name).unwrap(), None);
        let mut elsewhere = json;
        elsewhere["assets"][0]["browser_download_url"] = json!("https://example.com/x.zip");
        assert_eq!(parse_release(&elsewhere, now, name).unwrap(), None);
    }

    #[test]
    fn finds_the_checksum_line() {
        let a = "a".repeat(64);
        let b = "B".repeat(64);
        let sums = format!("{a}  other.zip\n{b} *game.zip\nshort  game.zip\n");
        assert_eq!(expected_sum(&sums, "game.zip"), Some("b".repeat(64)));
        assert_eq!(expected_sum(&sums, "missing.zip"), None);
    }

    #[test]
    fn hashes_while_saving_and_reports_progress() {
        let dir = scratch("update-hash");
        let seen = std::cell::RefCell::new(Vec::new());
        let sum = save_hashed(&b"abc"[..], &dir.join("f"), 3, &|p| {
            seen.borrow_mut().push(p)
        })
        .unwrap();
        assert_eq!(
            sum,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(seen.into_inner(), vec![100]);
        assert_eq!(fs::read(dir.join("f")).unwrap(), b"abc");
    }

    #[test]
    fn publishes_the_whole_release_and_preserves_the_original() {
        let dir = scratch("update-swap");
        let exe = format!("scrapburn{}", std::env::consts::EXE_SUFFIX);
        fs::write(dir.join(&exe), b"old game").unwrap();
        fs::write(dir.join(MARKER), b"v0.1.0").unwrap();
        fs::create_dir_all(dir.join("assets")).unwrap();
        fs::write(dir.join("assets/gone.png"), b"old").unwrap();
        fs::write(dir.join("notes.txt"), b"mine").unwrap();
        let root = "scrapburn-v0.2.0-test";
        let exe_path = format!("{root}/{exe}");
        let marker_path = format!("{root}/{MARKER}");
        let asset_path = format!("{root}/assets/new.png");
        let archive = dir.join(format!("{root}.zip"));
        fs::write(
            &archive,
            build(&[
                Member(&exe_path, b"new game", 0o100_755, true),
                Member(&marker_path, b"v0.2.0\n", 0o100_644, false),
                Member(&asset_path, b"new", 0o100_644, false),
            ]),
        )
        .unwrap();
        let installed = publish(&archive, "v0.2.0", &dir).unwrap();
        let selected = game_exe(&super::installed(&dir).unwrap().pop().unwrap().1);
        assert_eq!(selected, installed);
        assert_eq!(package_root(&selected).unwrap(), dir);
        assert_eq!(fs::read(&selected).unwrap(), b"new game");
        let active = selected.parent().unwrap();
        assert!(active.join("assets/new.png").is_file());
        assert!(!active.join("assets/gone.png").exists());
        assert_eq!(fs::read(dir.join(&exe)).unwrap(), b"old game");
        assert_eq!(fs::read(dir.join("notes.txt")).unwrap(), b"mine");
        let lease = File::open(lease_path(active)).unwrap();
        lease.lock_shared().unwrap();
        let staging = dir.join(RELEASES).join(STAGING);
        assert!(retire(active, &staging).is_err());
        drop(lease);
        retire(active, &staging).unwrap();
        assert!(super::installed(&dir).unwrap().is_empty());
    }

    #[test]
    fn refuses_an_archive_for_a_different_tag() {
        let dir = scratch("update-tag");
        let exe = format!("scrapburn{}", std::env::consts::EXE_SUFFIX);
        fs::write(dir.join(&exe), b"old game").unwrap();
        let root = "scrapburn-v0.3.0-test";
        let archive = dir.join(format!("{root}.zip"));
        let exe_path = format!("{root}/{exe}");
        let marker_path = format!("{root}/{MARKER}");
        fs::write(
            &archive,
            build(&[
                Member(&exe_path, b"new", 0o100_755, false),
                Member(&marker_path, b"v0.3.0", 0o100_644, false),
            ]),
        )
        .unwrap();
        assert!(matches!(
            publish(&archive, "v0.2.0", &dir),
            Err(UpdateError::Incomplete(_))
        ));
        assert_eq!(fs::read(dir.join(&exe)).unwrap(), b"old game");
    }

    #[test]
    fn interrupted_staging_is_invisible_and_locked_against_concurrent_writers() {
        let dir = scratch("update-interrupted");
        let lock = install_lock(&dir).unwrap();
        let staging = dir.join(RELEASES).join(STAGING);
        fs::create_dir_all(staging.join("new")).unwrap();
        fs::write(game_exe(&staging), b"incomplete").unwrap();
        assert!(install_lock(&dir).is_err());
        assert!(installed(&dir).unwrap().is_empty());
        drop(lock);
        let _retry = install_lock(&dir).unwrap();
        clear_staging(&staging).unwrap();
        assert!(!staging.exists());
    }
}
