//! Downloads the package of this system, checks its SHA-256, and puts the
//! new version where the running one is. The running app keeps its old
//! files open, so it goes on until the user restarts it.
//!
//! - macOS mounts the `.dmg`, copies `Eldir.app` next to the running app,
//!   and swaps the two folders.
//! - Windows takes `eldir.exe` from the `.zip`, and Linux takes
//!   `bin/eldir` from the `.tar.gz`. `self-replace` puts it in place of
//!   the running exe. Windows does not let a running exe be overwritten, but
//!   it lets one be renamed, and `self-replace` does that.
//!
//! The package layout comes from `.github/workflows/release.yml`.

use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use async_channel::Sender;
use sha2::{Digest as _, Sha256};

use super::Package;

/// How far an install is, for the title bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Downloading { received: u64, total: Option<u64> },
    Installing,
}

/// The new version is in place. The restart opens it from here.
#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    /// The app folder on macOS, the exe on Windows and Linux.
    path: PathBuf,
}

/// The title bar shows the progress this often at most.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Blocks until the new version is in place or the install fails. The
/// error is a sentence for the user.
pub fn install(package: &Package, progress: &Sender<Step>) -> Result<Installed, String> {
    // Find out first whether this copy can change itself, so that the user
    // does not wait for a download that cannot be installed.
    let target = target()?;
    // A new folder with a random name that only this user can open, so that
    // no other user can change the package after its check. It goes away
    // when this function returns.
    let dir = tempfile::Builder::new()
        .prefix("eldir-update-")
        .tempdir()
        .map_err(|err| format!("Could not make a temporary folder: {err}."))?;
    let file = download(package, dir.path(), progress)?;
    let _ = progress.force_send(Step::Installing);
    put_in_place(&file, dir.path(), &target)?;
    Ok(Installed { path: target })
}

/// Downloads the package into `dir` and checks its SHA-256 on the way.
fn download(package: &Package, dir: &Path, progress: &Sender<Step>) -> Result<PathBuf, String> {
    let failed = |err: &dyn std::fmt::Display| format!("Could not download the update: {err}.");
    // No limit for the whole body: a slow link takes long. A link that
    // stops sending fails after a minute.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .build()
        .into();
    let mut response = agent.get(&package.url).call().map_err(|err| failed(&err))?;
    let total = response.body().content_length();
    let mut body = response.body_mut().as_reader();

    let name = package.url.rsplit('/').next().unwrap_or("package");
    let path = dir.join(name);
    let mut file = File::create(&path).map_err(|err| failed(&err))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    let (mut received, mut shown) = (0, Instant::now());
    let _ = progress.force_send(Step::Downloading { received, total });
    loop {
        let read = body.read(&mut buffer).map_err(|err| failed(&err))?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
        file.write_all(&buffer[..read])
            .map_err(|err| failed(&err))?;
        received += read as u64;
        if shown.elapsed() >= PROGRESS_INTERVAL {
            shown = Instant::now();
            let _ = progress.force_send(Step::Downloading { received, total });
        }
    }
    file.flush().map_err(|err| failed(&err))?;

    if !hex(&hash.finalize()).eq_ignore_ascii_case(package.sha256.trim()) {
        return Err(
            "The download does not match the SHA-256 checksum of the release, so Eldir did \
             not install it."
                .into(),
        );
    }
    Ok(path)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Starts the new version once this process has ended, so that the two
/// versions never run at the same time. The caller then quits the app.
pub fn relaunch(installed: &Installed) -> Result<(), String> {
    #[cfg(unix)]
    let mut command = {
        let start = if cfg!(target_os = "macos") {
            r#"exec open "$app" --args "$@""#
        } else {
            r#"exec "$app" "$@""#
        };
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(format!(
                r#"pid=$1 app=$2; shift 2; while kill -0 "$pid" 2>/dev/null; do sleep 0.1; done; {start}"#
            ))
            .arg("sh")
            .arg(std::process::id().to_string())
            .arg(&installed.path)
            .args(std::env::args_os().skip(1));
        command
    };
    // Windows has no shell to wait in. The new version starts at once,
    // while this one quits. It gets no arguments: a serial port that they
    // name is still open in this process, and Windows lets only one
    // process open it.
    #[cfg(windows)]
    let mut command = Command::new(&installed.path);
    command
        .stdin(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|err| format!("Could not start the new version: {err}. Open Eldir again."))
}

/// Fails when this folder does not let the app change it.
fn check_writable(dir: &Path) -> Result<(), String> {
    let probe = dir.join(".eldir-update-check");
    match File::create_new(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::ReadOnlyFilesystem => Err(format!(
            "Eldir runs from a read-only disk ({}), such as its disk image. Move it to \
             Applications or another folder of yours, open it from there, and try again.",
            dir.display()
        )),
        Err(err) => Err(format!(
            "Eldir cannot change {}: {err}. Download the update in the browser.",
            dir.display()
        )),
    }
}

/// The app folder `Eldir.app` that holds the running exe.
#[cfg(target_os = "macos")]
fn target() -> Result<PathBuf, String> {
    // The path can be a symbolic link. The swap must change the real app.
    let exe = std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|err| format!("Could not find the running app: {err}."))?;
    let app = exe
        .ancestors()
        .nth(3)
        .filter(|app| app.extension().is_some_and(|ext| ext == "app"))
        .ok_or("This copy of Eldir is not in an app folder, so it cannot update itself.")?;
    // macOS runs an app that was never moved from the folder of its
    // download from a random read-only copy ("App Translocation").
    if app.to_string_lossy().contains("/AppTranslocation/") {
        return Err(
            "macOS runs this copy of Eldir from a temporary place. Drag Eldir \
                    to Applications, open it from there, and try again."
                .into(),
        );
    }
    check_writable(app.parent().unwrap_or(Path::new("/")))?;
    Ok(app.to_path_buf())
}

/// The running exe. Linux reads the path from `/proc/self/exe`, which names
/// the old file once the new one replaces it, so take it now.
#[cfg(not(target_os = "macos"))]
fn target() -> Result<PathBuf, String> {
    let exe =
        std::env::current_exe().map_err(|err| format!("Could not find the running app: {err}."))?;
    check_writable(exe.parent().unwrap_or(Path::new("/")))?;
    Ok(exe)
}

/// Copies the app out of the disk image to a hidden folder next to the
/// running app, then swaps the two. The swap is two renames in one folder,
/// so a failure leaves the old app where it was.
#[cfg(target_os = "macos")]
fn put_in_place(dmg: &Path, dir: &Path, app: &Path) -> Result<(), String> {
    let failed = |err: &dyn std::fmt::Display| format!("Could not install the update: {err}.");
    let parent = app.parent().ok_or("The app folder has no parent.")?;
    // Names of this process only, so that an old folder that could not be
    // removed, or a second copy of the app, does not block the swap.
    let pid = std::process::id();
    let new = parent.join(format!(".eldir-update-{pid}.app"));
    let old = parent.join(format!(".eldir-old-{pid}.app"));
    let mount = dir.join("mount");
    run(Command::new("hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&mount)
        .arg(dmg))
    .map_err(|err| failed(&err))?;
    let _ = fs::remove_dir_all(&new);
    // ditto keeps the code signature and the file modes of the bundle.
    let copied = run(Command::new("ditto").arg(mount.join("Eldir.app")).arg(&new));
    let _ = run(Command::new("hdiutil")
        .arg("detach")
        .arg(&mount)
        .arg("-force"));
    copied.map_err(|err| failed(&err))?;

    let _ = fs::remove_dir_all(&old);
    if let Err(err) = fs::rename(app, &old) {
        let _ = fs::remove_dir_all(&new);
        // App Management (macOS 13 and later) can stop an app with no
        // Developer ID from changing an app folder, its own included.
        return Err(if err.kind() == io::ErrorKind::PermissionDenied {
            "macOS did not let Eldir replace itself. Turn on Eldir in System Settings > \
             Privacy & Security > App Management, then try again."
                .into()
        } else {
            failed(&err)
        });
    }
    if let Err(err) = fs::rename(&new, app) {
        let _ = fs::rename(&old, app);
        let _ = fs::remove_dir_all(&new);
        return Err(failed(&err));
    }
    // The running app keeps the files that it has open.
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

#[cfg(target_os = "macos")]
fn run(command: &mut Command) -> Result<(), String> {
    let output = command.output().map_err(|err| err.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let program = command.get_program().to_string_lossy().into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!("{program} failed: {}", stderr.trim()))
}

#[cfg(not(target_os = "macos"))]
fn put_in_place(package: &Path, dir: &Path, exe: &Path) -> Result<(), String> {
    let new = unpack(package, dir).map_err(|err| format!("Could not unpack the update: {err}."))?;
    self_replace::self_replace(&new).map_err(|err| {
        // On Windows, self-replace moves the running exe away before it
        // copies the new one. When the copy fails, put the checked new exe
        // there, so that the app still opens.
        if !exe.exists() {
            let _ = fs::copy(&new, exe);
        }
        format!("Could not install the update: {err}.")
    })
}

/// Takes `eldir.exe` out of the `.zip`.
#[cfg(windows)]
fn unpack(package: &Path, dir: &Path) -> io::Result<PathBuf> {
    let mut zip = zip::ZipArchive::new(File::open(package)?)?;
    for index in 0..zip.len() {
        let mut file = zip.by_index(index)?;
        if file
            .enclosed_name()
            .is_some_and(|name| name.file_name().is_some_and(|name| name == "eldir.exe"))
        {
            let path = dir.join("eldir.exe");
            io::copy(&mut file, &mut File::create(&path)?)?;
            return Ok(path);
        }
    }
    Err(io::Error::other("the package has no eldir.exe"))
}

/// Takes `bin/eldir` out of the `.tar.gz`.
#[cfg(target_os = "linux")]
fn unpack(package: &Path, dir: &Path) -> io::Result<PathBuf> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(File::open(package)?));
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry.path()?.ends_with("bin/eldir") {
            let path = dir.join("eldir");
            entry.unpack(&path)?;
            return Ok(path);
        }
    }
    Err(io::Error::other("the package has no bin/eldir"))
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::thread;

    use super::{Package, download};

    /// Serves `body` to one request and returns its URL.
    fn serve_once(body: &'static [u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/eldir-pkg.zip", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let _ = stream.read(&mut request);
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(body).unwrap();
        });
        url
    }

    #[test]
    fn keeps_a_download_only_when_its_sha256_matches() {
        let dir = std::env::temp_dir().join(format!("eldir-download-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // The SHA-256 of "abc", from FIPS 180-2.
        let abc = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
        let (progress, _steps) = async_channel::bounded(1);

        let good = Package {
            url: serve_once(b"abc"),
            sha256: abc.into(),
        };
        let path = download(&good, &dir, &progress).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");

        let changed = Package {
            url: serve_once(b"abd"),
            sha256: abc.into(),
        };
        let error = download(&changed, &dir, &progress).unwrap_err();
        assert!(error.contains("SHA-256"), "{error}");

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
