//! Finds, downloads and installs new versions from the GitHub releases.

use gittree_core::{Error, Result};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::http::{HttpClient, Request};

const RELEASES: &str = "https://api.github.com/repos/giannoccarol/gittree/releases?per_page=10";
pub const RELEASE_PAGE: &str = "https://github.com/giannoccarol/gittree/releases/latest";

/// How this copy of GitTree was installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Package {
    Pacman,
    Deb,
    AppImage,
    WindowsInstaller,
    DiskImage,
    /// Built from source or packaged by somebody else.
    Unknown,
}

impl Package {
    pub fn current() -> Self {
        if cfg!(windows) {
            return Self::WindowsInstaller;
        }
        if cfg!(target_os = "macos") {
            return Self::DiskImage;
        }
        if app_image().is_some() {
            return Self::AppImage;
        }
        let read = || {
            let program = std::env::current_exe().ok()?;
            let file = program.parent()?.join("resources/package-type");
            fs::read_to_string(file).ok()
        };
        match read().as_deref().map(str::trim) {
            Some("pacman") => Self::Pacman,
            Some("deb") => Self::Deb,
            _ => Self::Unknown,
        }
    }

    /// Whether a downloaded update goes in place by itself when GitTree is
    /// closed. The others need a password or the hand of the user.
    pub fn installs_on_quit(self) -> bool {
        matches!(self, Self::AppImage | Self::WindowsInstaller)
    }

    /// Whether the package manager of the system installs the update.
    pub fn is_system_package(self) -> bool {
        matches!(self, Self::Pacman | Self::Deb)
    }

    /// The file of a release for this package and processor. A file that is
    /// still being uploaded has no digest yet and does not count.
    fn asset(self, release: &Value) -> Option<Asset> {
        release["assets"].as_array()?.iter().find_map(|asset| {
            let name = asset["name"].as_str()?;
            let wanted = is_plain(name) && self.matches(name, std::env::consts::ARCH);
            wanted.then_some(Asset {
                name: name.to_owned(),
                url: asset["browser_download_url"].as_str()?.to_owned(),
                sha256: asset["digest"]
                    .as_str()?
                    .strip_prefix("sha256:")?
                    .to_lowercase(),
            })
        })
    }

    /// Whether a release file is for this package and processor.
    fn matches(self, file: &str, architecture: &str) -> bool {
        let extension = match self {
            Self::Pacman => ".pacman",
            Self::Deb => ".deb",
            Self::AppImage => ".AppImage",
            Self::WindowsInstaller => ".exe",
            Self::DiskImage => ".dmg",
            Self::Unknown => return false,
        };
        let names: &[&str] = match architecture {
            "x86_64" => &["x64", "x86_64", "amd64"],
            "aarch64" => &["arm64", "aarch64"],
            other => &[other],
        };
        let stem = file.strip_suffix(extension);
        stem.is_some_and(|stem| names.iter().any(|name| stem.ends_with(&format!("-{name}"))))
    }
}

/// Set by the AppImage runtime.
fn app_image() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    /// Development build.
    Disabled,
    Idle,
    Checking,
    Available,
    /// Per cent.
    Downloading(u8),
    Downloaded,
    Installing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateState {
    pub status: UpdateStatus,
    pub current: Version,
    /// The newer version, once found.
    pub available: Option<Version>,
    pub error: Option<String>,
    pub package: Package,
}

/// What GitTree has to do after an installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// Start the new version and close this one.
    Restart(PathBuf),
    /// Close: an installer takes over.
    Quit,
    /// Nothing: the user finishes in the window that opened.
    Continue,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Asset {
    name: String,
    url: String,
    sha256: String,
}

/// Kept beside a downloaded package, to offer it again without the network.
#[derive(Serialize, Deserialize)]
struct Saved {
    version: String,
    asset: Asset,
}

const SAVED: &str = "update.json";

pub struct UpdateService {
    http: Arc<dyn HttpClient>,
    cache: PathBuf,
    notify: Box<dyn Fn(UpdateState) + Send + Sync>,
    inner: Mutex<Inner>,
}

struct Inner {
    state: UpdateState,
    asset: Option<Asset>,
    /// The user asked for the download and has not started the installation.
    on_quit: bool,
}

impl UpdateService {
    pub fn new(
        http: Arc<dyn HttpClient>,
        cache: impl Into<PathBuf>,
        current: Version,
        package: Package,
        enabled: bool,
        notify: impl Fn(UpdateState) + Send + Sync + 'static,
    ) -> Self {
        let status = if enabled {
            UpdateStatus::Idle
        } else {
            UpdateStatus::Disabled
        };
        let state = UpdateState {
            status,
            current,
            available: None,
            error: None,
            package,
        };
        let inner = Mutex::new(Inner {
            state,
            asset: None,
            on_quit: false,
        });
        Self {
            http,
            cache: cache.into(),
            notify: Box::new(notify),
            inner,
        }
    }

    pub fn state(&self) -> UpdateState {
        self.inner().state.clone()
    }

    /// Offers again a system package that was downloaded and not installed.
    pub fn restore(&self) {
        let state = self.state();
        if state.status != UpdateStatus::Idle || !state.package.is_system_package() {
            return;
        }
        let Ok(bytes) = fs::read(self.cache.join(SAVED)) else {
            return;
        };
        let saved = serde_json::from_slice::<Saved>(&bytes).ok();
        let usable = saved.and_then(|Saved { version, asset }| {
            let version = Version::parse(&version).ok()?;
            let fits = version > state.current
                && is_plain(&asset.name)
                && checksum(&self.cache.join(&asset.name)).is_ok_and(|sum| sum == asset.sha256);
            fits.then_some((version, asset))
        });
        let Some((version, asset)) = usable else {
            // Installed in the meantime, or damaged.
            let _ = fs::remove_dir_all(&self.cache);
            return;
        };
        self.inner().asset = Some(asset);
        self.change(|state| {
            state.status = UpdateStatus::Downloaded;
            state.available = Some(version);
        });
    }

    /// Asks GitHub for a newer version. Does nothing while an update is being
    /// downloaded or installed.
    pub fn check(&self) -> Result<()> {
        if !matches!(
            self.state().status,
            UpdateStatus::Idle | UpdateStatus::Available
        ) {
            return Ok(());
        }
        self.change(|state| (state.status, state.error) = (UpdateStatus::Checking, None));
        let found = self.newest();
        let mut asset = None;
        self.change(|state| {
            state.status = UpdateStatus::Idle;
            state.available = None;
            match &found {
                Ok(None) => {}
                Ok(Some((version, file))) => {
                    let ready = file.as_ref().is_some_and(|file| {
                        checksum(&self.cache.join(&file.name)).is_ok_and(|sum| sum == file.sha256)
                    });
                    asset.clone_from(file);
                    state.available = Some(version.clone());
                    state.status = if ready {
                        UpdateStatus::Downloaded
                    } else {
                        UpdateStatus::Available
                    };
                }
                Err(error) => state.error = Some(error.to_string()),
            }
        });
        self.inner().asset = asset;
        found.map(drop)
    }

    fn newest(&self) -> Result<Option<(Version, Option<Asset>)>> {
        let request = Request::new(ureq::http::Method::GET, RELEASES);
        let response = self.http.send(request)?;
        if !response.is_success() {
            return Err(Error::Io(format!(
                "GitHub answered with status {}",
                response.status
            )));
        }
        let releases: Vec<Value> = serde_json::from_str(&response.body)
            .map_err(|_| Error::Io("Unexpected answer from GitHub".to_owned()))?;
        let UpdateState {
            current, package, ..
        } = self.state();
        let newer = releases.iter().filter_map(|release| {
            let version =
                Version::parse(release["tag_name"].as_str()?.trim_start_matches('v')).ok()?;
            let preview = !version.pre.is_empty() || release["prerelease"] == true;
            let wanted = release["draft"] != true && (!preview || !current.pre.is_empty());
            let asset = package.asset(release);
            // Every system comes out when it is ready: a version is not
            // announced to those whose file is still to come.
            let ready = asset.is_some() || package == Package::Unknown;
            (wanted && ready && version > current).then_some((version, asset))
        });
        Ok(newer.max_by(|(a, _), (b, _)| a.cmp(b)))
    }

    /// False when there is no file for this installation: the user has to go
    /// to the release page.
    pub fn download(&self) -> Result<bool> {
        let asset = {
            let inner = self.inner();
            if inner.state.status != UpdateStatus::Available {
                return Err(Error::rejected("No update is ready to download"));
            }
            inner.asset.clone()
        };
        let Some(asset) = asset else { return Ok(false) };
        self.change(|state| (state.status, state.error) = (UpdateStatus::Downloading(0), None));
        let result = self.fetch(&asset);
        self.inner().on_quit = result.is_ok();
        self.change(|state| match &result {
            Ok(()) => state.status = UpdateStatus::Downloaded,
            Err(error) => {
                state.status = UpdateStatus::Available;
                state.error = Some(error.to_string());
            }
        });
        result.map(|()| true)
    }

    fn fetch(&self, asset: &Asset) -> Result<()> {
        // Older downloads are of no use any more.
        let _ = fs::remove_dir_all(&self.cache);
        fs::create_dir_all(&self.cache)?;
        let partial = self.cache.join("download.part");
        let mut file = File::create(&partial)?;
        let mut hash = Sha256::new();
        let (mut done, mut shown) = (0_u64, 0);
        self.http.download(&asset.url, &mut |bytes, total| {
            file.write_all(bytes)?;
            hash.update(bytes);
            done += bytes.len() as u64;
            let percent = total.map_or(0, |total| (done * 100 / total.max(1)).min(100) as u8);
            if percent != shown {
                shown = percent;
                self.change(|state| state.status = UpdateStatus::Downloading(percent));
            }
            Ok(())
        })?;
        file.sync_all()?;
        drop(file);
        if hex(&hash.finalize()) != asset.sha256 {
            let _ = fs::remove_file(&partial);
            return Err(Error::Io(
                "The downloaded update is damaged: try again".to_owned(),
            ));
        }
        fs::rename(&partial, self.cache.join(&asset.name))?;
        let UpdateState {
            available, package, ..
        } = self.state();
        if let Some(version) = available.filter(|_| package.is_system_package()) {
            let saved = Saved {
                version: version.to_string(),
                asset: asset.clone(),
            };
            let written = serde_json::to_vec(&saved)
                .map_err(std::io::Error::from)
                .and_then(|json| fs::write(self.cache.join(SAVED), json));
            if let Err(error) = written {
                log::warn!("Could not remember the downloaded update: {error}");
            }
        }
        Ok(())
    }

    /// Installs the downloaded update. Waits for the authorization of the
    /// system where one is needed.
    pub fn install(&self) -> Result<Next> {
        let (package, asset) = {
            let mut inner = self.inner();
            inner.on_quit = false;
            let ready = inner.state.status == UpdateStatus::Downloaded;
            let asset = inner.asset.clone().filter(|_| ready);
            let asset = asset.ok_or_else(|| Error::rejected("No downloaded update is ready"))?;
            (inner.state.package, asset)
        };
        self.change(|state| (state.status, state.error) = (UpdateStatus::Installing, None));
        let result = self.run_installer(package, &asset, false);
        self.change(|state| {
            state.status = UpdateStatus::Downloaded;
            state.error = result.as_ref().err().map(ToString::to_string);
        });
        result
    }

    /// Puts the update in place while GitTree is closing, without a question
    /// and without opening it again. True when there was one to install.
    pub fn install_on_quit(&self) -> Result<bool> {
        let Some((package, asset)) = self.take_for_quit() else {
            return Ok(false);
        };
        self.run_installer(package, &asset, true).map(|_| true)
    }

    fn take_for_quit(&self) -> Option<(Package, Asset)> {
        let mut inner = self.inner();
        let wanted = std::mem::take(&mut inner.on_quit)
            && inner.state.status == UpdateStatus::Downloaded
            && inner.state.package.installs_on_quit();
        let asset = inner.asset.clone().filter(|_| wanted)?;
        Some((inner.state.package, asset))
    }

    fn run_installer(&self, package: Package, asset: &Asset, silent: bool) -> Result<Next> {
        let file = self.cache.join(&asset.name);
        // The file may have changed since the download.
        if checksum(&file)? != asset.sha256 {
            return Err(Error::Io(
                "The downloaded update is damaged: download it again".to_owned(),
            ));
        }
        let start = |program: &Path, arguments: &[&str]| {
            let mut command = Command::new(program);
            command
                .args(arguments)
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            command.spawn().map(drop)
        };
        match package {
            Package::Pacman | Package::Deb => {
                // Linux no longer knows this path once the file is replaced.
                let program = std::env::current_exe()?;
                let output = Command::new("pkexec")
                    .args(system_install(package))
                    .arg(&file)
                    .stdin(Stdio::null())
                    .output()?;
                if !output.status.success() {
                    let errors = String::from_utf8_lossy(&output.stderr);
                    return Err(Error::Io(install_error(output.status.code(), &errors)));
                }
                let _ = fs::remove_dir_all(&self.cache);
                Ok(Next::Restart(program))
            }
            Package::AppImage => {
                let target = app_image()
                    .ok_or_else(|| Error::Io("The AppImage file cannot be found".to_owned()))?;
                replace_program(&file, &target)?;
                Ok(Next::Restart(target))
            }
            Package::WindowsInstaller => {
                let arguments: &[&str] = match silent {
                    true => &["--updated", "/S"],
                    false => &["--updated"],
                };
                start(&file, arguments)?;
                Ok(Next::Quit)
            }
            Package::DiskImage => {
                start(Path::new("/usr/bin/open"), &[&file.to_string_lossy()])?;
                Ok(Next::Continue)
            }
            Package::Unknown => Err(Error::rejected("This installation cannot update itself")),
        }
    }

    fn change(&self, change: impl FnOnce(&mut UpdateState)) {
        let state = {
            let mut inner = self.inner();
            change(&mut inner.state);
            inner.state.clone()
        };
        (self.notify)(state);
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A name that stays in its folder and is no option for an installer.
fn is_plain(name: &str) -> bool {
    !name.contains(['/', '\\']) && !name.starts_with(['.', '-'])
}

/// Arguments for `pkexec`, before the package file.
fn system_install(package: Package) -> &'static [&'static str] {
    match package {
        // Pacman 7 cannot read files of the user from its sandbox. Icons of
        // early GitTree versions belong to no package and would conflict.
        Package::Pacman => &[
            "/usr/bin/pacman",
            "-U",
            "--noconfirm",
            "--disable-sandbox",
            "--overwrite",
            "usr/share/icons/hicolor/*",
        ],
        _ => &["/usr/bin/apt-get", "install", "--yes"],
    }
}

fn install_error(code: Option<i32>, errors: &str) -> String {
    if matches!(code, Some(126 | 127)) {
        return "The installation was not authorized".to_owned();
    }
    let lines: Vec<&str> = errors
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let is_error = |line: &&&str| {
        let line = line.to_lowercase();
        ["error:", "errore:", "e:"]
            .iter()
            .any(|start| line.starts_with(start))
    };
    let detail = lines
        .iter()
        .find(is_error)
        .or(lines.last())
        .copied()
        .unwrap_or_default();
    let detail: String = detail.chars().take(280).collect();
    format!("The installation failed. {detail}")
        .trim_end()
        .to_owned()
}

/// Puts the new program in place in one step: the old file stays usable by
/// the copy that is still running.
fn replace_program(new: &Path, target: &Path) -> Result<()> {
    let mut name = target.file_name().unwrap_or_default().to_owned();
    name.push(".new");
    let temporary = target.with_file_name(name);
    fs::copy(new, &temporary)?;
    #[cfg(unix)]
    fs::set_permissions(
        &temporary,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )?;
    fs::rename(&temporary, target).inspect_err(|_| drop(fs::remove_file(&temporary)))?;
    Ok(())
}

fn checksum(file: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut File::open(file)?, &mut HashWriter(&mut hash))?;
    Ok(hex(&hash.finalize()))
}

struct HashWriter<'a>(&'a mut Sha256);

impl Write for HashWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Notices that the program on disk was replaced, for example by the package
/// manager, while this copy is still running.
#[derive(Debug)]
pub struct InstallWatch {
    program: Option<(PathBuf, std::time::SystemTime)>,
}

impl InstallWatch {
    /// Remembers the program as it is now.
    pub fn start() -> Self {
        let program = app_image().or_else(|| std::env::current_exe().ok());
        Self::of(program)
    }

    fn of(program: Option<PathBuf>) -> Self {
        Self {
            program: program.and_then(|path| Some((path.clone(), modified(&path)?))),
        }
    }

    /// The new program, when there is one.
    pub fn replaced(&self) -> Option<&Path> {
        let (path, before) = self.program.as_ref()?;
        // Missing for a moment while a package is being installed.
        modified(path)
            .is_some_and(|now| now != *before)
            .then_some(path)
    }
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    path.metadata().ok()?.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::fake::{FakeHttp, answer};
    use serde_json::json;

    const NEW: &[u8] = b"new version";

    fn release(tag: &str, digest: &str) -> Value {
        let arch = if std::env::consts::ARCH == "x86_64" {
            "x64"
        } else {
            "arm64"
        };
        let asset = |name: String| {
            json!({ "name": name, "digest": digest,
                    "browser_download_url": format!("https://example.test/{name}") })
        };
        json!({ "tag_name": tag, "draft": false, "prerelease": false, "assets": [
            asset(format!("GitTree-linux-{arch}.deb")),
            asset("GitTree-linux-mips.pacman".into()),
            asset(format!("GitTree-linux-{arch}.pacman")),
            asset(format!("GitTree-linux-{arch}.AppImage")),
            asset(format!("GitTree-win-{arch}.exe")),
            asset(format!("GitTree-mac-{arch}.dmg")),
        ] })
    }

    struct Fixture {
        service: UpdateService,
        states: Arc<Mutex<Vec<UpdateStatus>>>,
        directory: tempfile::TempDir,
    }

    fn fixture(package: Package, releases: Value) -> Fixture {
        let directory = tempfile::tempdir().unwrap();
        let states = Arc::new(Mutex::new(Vec::new()));
        let seen = states.clone();
        let http = FakeHttp::new(
            move |request| match request.url.contains("api.github.com") {
                true => answer(200, &releases),
                false => answer(200, String::from_utf8_lossy(NEW)),
            },
        );
        let service = UpdateService::new(
            Arc::new(http),
            directory.path().join("updates"),
            Version::new(1, 2, 0),
            package,
            true,
            move |state| seen.lock().unwrap().push(state.status),
        );
        Fixture {
            service,
            states,
            directory,
        }
    }

    fn digest() -> String {
        format!("sha256:{}", hex(&Sha256::digest(NEW)))
    }

    #[test]
    fn a_new_version_is_downloaded_and_checked() {
        let releases = json!([
            release("v1.1.0", &digest()),
            release("v1.10.0", &digest()),
            release("v1.9.0", &digest()),
            release("v2.0.0-beta.1", &digest()),
        ]);
        let Fixture {
            service,
            states,
            directory,
        } = fixture(Package::Pacman, releases);
        assert!(service.download().is_err());
        service.check().unwrap();
        assert_eq!(service.state().available, Some(Version::new(1, 10, 0)));
        assert!(service.download().unwrap());
        assert_eq!(service.state().status, UpdateStatus::Downloaded);
        let arch = if std::env::consts::ARCH == "x86_64" {
            "x64"
        } else {
            "arm64"
        };
        let file = directory
            .path()
            .join(format!("updates/GitTree-linux-{arch}.pacman"));
        assert_eq!(fs::read(&file).unwrap(), NEW);
        assert!(
            states
                .lock()
                .unwrap()
                .contains(&UpdateStatus::Downloading(100))
        );

        // Known from the last time, so it is not downloaded again.
        service.change(|state| state.status = UpdateStatus::Idle);
        service.check().unwrap();
        assert_eq!(service.state().status, UpdateStatus::Downloaded);
        fs::write(&file, "changed").unwrap();
        assert!(
            service
                .install()
                .unwrap_err()
                .to_string()
                .contains("damaged")
        );
        assert!(service.state().error.is_some());
    }

    #[test]
    fn a_downloaded_package_is_offered_again_without_the_network() {
        let again = |fixture: &Fixture, current: Version, package| {
            let service = UpdateService::new(
                Arc::new(FakeHttp::new(|_| answer(500, "offline"))),
                fixture.directory.path().join("updates"),
                current,
                package,
                true,
                |_| {},
            );
            service.restore();
            service
        };
        let fixture = fixture(Package::Deb, json!([release("v1.3.0", &digest())]));
        // Nothing was downloaded yet.
        let service = again(&fixture, Version::new(1, 2, 0), Package::Deb);
        assert_eq!(service.state().status, UpdateStatus::Idle);
        fixture.service.check().unwrap();
        fixture.service.download().unwrap();

        let service = again(&fixture, Version::new(1, 2, 0), Package::Deb);
        assert_eq!(service.state().status, UpdateStatus::Downloaded);
        assert_eq!(service.state().available, Some(Version::new(1, 3, 0)));
        // The next check leaves it there.
        service.check().unwrap();
        assert_eq!(service.state().status, UpdateStatus::Downloaded);

        // Installed in the meantime: the file is of no use any more.
        let service = again(&fixture, Version::new(1, 3, 0), Package::Deb);
        assert_eq!(service.state().status, UpdateStatus::Idle);
        assert!(!fixture.directory.path().join("updates").exists());
    }

    #[test]
    fn only_a_download_of_this_session_is_installed_on_quit() {
        for (package, expected) in [
            (Package::AppImage, true),
            (Package::WindowsInstaller, true),
            (Package::Pacman, false),
            (Package::Deb, false),
            (Package::DiskImage, false),
        ] {
            let Fixture { service, .. } = fixture(package, json!([release("v1.3.0", &digest())]));
            service.check().unwrap();
            assert!(service.take_for_quit().is_none());
            service.download().unwrap();
            assert_eq!(service.take_for_quit().is_some(), expected, "{package:?}");
            // Once.
            assert!(service.take_for_quit().is_none());

            // Found on the disk, but nobody asked for it this time.
            service.change(|state| state.status = UpdateStatus::Idle);
            service.check().unwrap();
            assert_eq!(service.state().status, UpdateStatus::Downloaded);
            assert!(service.take_for_quit().is_none());
        }
    }

    #[test]
    fn a_damaged_download_is_refused() {
        let releases = json!([release("v2.0.0", "sha256:00")]);
        let Fixture {
            service, directory, ..
        } = fixture(Package::Deb, releases);
        service.check().unwrap();
        assert!(
            service
                .download()
                .unwrap_err()
                .to_string()
                .contains("damaged")
        );
        assert_eq!(service.state().status, UpdateStatus::Available);
        assert_eq!(
            fs::read_dir(directory.path().join("updates"))
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn nothing_new_or_nothing_to_install() {
        let Fixture { service, .. } = fixture(Package::Deb, json!([release("v1.2.0", &digest())]));
        service.check().unwrap();
        assert_eq!(
            (service.state().status, service.state().available),
            (UpdateStatus::Idle, None)
        );
        let Fixture { service, .. } =
            fixture(Package::Unknown, json!([release("v1.3.0", &digest())]));
        service.check().unwrap();
        assert!(!service.download().unwrap());
        let Fixture { service, .. } = fixture(Package::Deb, json!("broken"));
        assert!(service.check().is_err());
        assert!(service.state().error.is_some());
    }

    #[test]
    fn a_version_without_the_file_of_this_system_is_not_announced() {
        let without = |tag: &str, extension: &str| {
            let mut release = release(tag, &digest());
            let assets = release["assets"].as_array_mut().unwrap();
            assets.retain(|asset| !asset["name"].as_str().unwrap().ends_with(extension));
            release
        };
        let found = |package: Package, releases: Value| {
            let Fixture { service, .. } = fixture(package, releases);
            service.check().unwrap();
            service.state().available
        };
        let releases = json!([without("v2.0.2", ".dmg")]);
        assert_eq!(found(Package::DiskImage, releases.clone()), None);
        let new = Some(Version::new(2, 0, 2));
        assert_eq!(found(Package::WindowsInstaller, releases.clone()), new);
        // Whoever packages it alone is told anyway.
        assert_eq!(found(Package::Unknown, releases), new);
        // The one before has the file: it is better than nothing.
        let releases = json!([without("v2.0.2", ".dmg"), release("v2.0.1", &digest())]);
        let before = Some(Version::new(2, 0, 1));
        assert_eq!(found(Package::DiskImage, releases), before);
        // GitHub lists a file while it is being uploaded.
        let mut uploading = release("v2.0.2", &digest());
        for asset in uploading["assets"].as_array_mut().unwrap() {
            asset["digest"] = Value::Null;
        }
        assert_eq!(found(Package::DiskImage, json!([uploading])), None);
        let ready = json!([release("v2.0.2", &digest())]);
        assert_eq!(found(Package::DiskImage, ready), new);
    }

    #[test]
    fn installer_errors_are_readable() {
        assert_eq!(
            install_error(Some(126), "x"),
            "The installation was not authorized"
        );
        let text = "warning: a\nerror: failed to commit (conflicting files)\nlast\n";
        let expected = "The installation failed. error: failed to commit (conflicting files)";
        assert_eq!(install_error(Some(1), text), expected);
        assert_eq!(install_error(None, ""), "The installation failed.");
    }

    #[test]
    fn a_replaced_program_is_noticed() {
        let directory = tempfile::tempdir().unwrap();
        let program = directory.path().join("app");
        let new = directory.path().join("new");
        fs::write(&program, "1").unwrap();
        fs::write(&new, "2").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        let file = File::options().write(true).open(&program).unwrap();
        file.set_modified(old).unwrap();
        drop(file);
        let watch = InstallWatch::of(Some(program.clone()));
        assert_eq!(watch.replaced(), None);
        replace_program(&new, &program).unwrap();
        assert_eq!(watch.replaced(), Some(program.as_path()));
        fs::remove_file(&program).unwrap();
        assert_eq!(watch.replaced(), None);
    }
}
