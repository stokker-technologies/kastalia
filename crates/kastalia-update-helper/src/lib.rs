/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The update helper. Windows will not let a running program's files be replaced, so the app stages a
// verified update in a folder of its own, starts this helper from there and quits. The helper waits
// for the app's process to end, moves the installed files aside, copies the staged ones in, puts
// everything back if any step fails, and starts the app again when asked. It depends on nothing but
// the standard library (and the Win32 wait call), so it stays small and starts at once.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

// Third Party Imports

// Local Imports

/* === Constants === */

/// The helper's own executable name, without the `.exe` Windows adds.
pub const NAME: &str = "kastalia-update-helper";

/// Where the installed files that are being replaced wait, inside the install folder, until the
/// new ones are all in place.
pub const BACKUP: &str = ".kastalia-update-backup";

/// The lock file a running helper holds beside the staged update, so two never swap at once.
pub const LOCK: &str = "helper.lock";

/// The file a helper leaves when its swap failed, so the app drops the staged update instead of
/// trying it on every launch.
pub const FAILED: &str = "failed";

/// How long the helper waits for the app to exit before it gives up.
const EXIT_WAIT: Duration = Duration::from_secs(60);

/// How long a move may keep failing, as when a virus scanner holds a file for a moment.
const MOVE_WAIT: Duration = Duration::from_secs(10);

/// A lock older than this belongs to a helper that died, and is taken over.
pub const STALE_LOCK: Duration = Duration::from_secs(5 * 60);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// What one run of the helper does, from its command line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// The app's process, to wait for.
    pub wait: Option<u32>,
    /// The staged update's files.
    pub source: PathBuf,
    /// The install folder they replace.
    pub target: PathBuf,
    /// The program to start once the swap is done, or failed.
    pub launch: Option<PathBuf>,
    /// The version being installed, written to the uninstall entry.
    pub version: Option<String>,
    /// The uninstall entry's key under `HKCU\…\Uninstall`, whose `DisplayVersion` follows the update.
    pub uninstall: Option<String>,
    /// The folder that holds the lock, the log and the failure mark: the staged update's parent.
    pub state: PathBuf,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Plan {
    /// Reads `--wait <pid> --source <dir> --target <dir> [--launch <exe>] [--version <v>]
    /// [--uninstall <key>]`. The state folder is the source's parent.
    pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut plan = Self::default();
        let mut arguments = arguments.into_iter();
        while let Some(flag) = arguments.next() {
            let flag = flag.to_string_lossy().into_owned();
            let value = arguments.next().ok_or_else(|| format!("{flag} needs a value"))?;
            match flag.as_str() {
                "--wait" => plan.wait = Some(value.to_string_lossy().parse().map_err(|_| "--wait takes a process id".to_owned())?),
                "--source" => plan.source = value.into(),
                "--target" => plan.target = value.into(),
                "--launch" => plan.launch = Some(value.into()),
                "--version" => plan.version = Some(value.to_string_lossy().into_owned()),
                "--uninstall" => plan.uninstall = Some(value.to_string_lossy().into_owned()),
                _ => return Err(format!("unknown argument {flag}")),
            }
        }
        if plan.source.as_os_str().is_empty() || plan.target.as_os_str().is_empty() {
            return Err("--source and --target are required".to_owned());
        }
        plan.state = plan.source.parent().map(Path::to_owned).unwrap_or_default();
        Ok(plan)
    }

    /// Waits for the app, swaps the files and starts the app again. A failed swap leaves the install
    /// as it was, marks the staged update failed, and still starts the (old) app when asked, so a
    /// restart never ends with no app at all.
    pub fn run(&self, log: &mut dyn Write) -> Result<(), String> {
        let Some(_lock) = Lock::take(&self.state.join(LOCK)) else {
            return Err("another update helper is already running".to_owned());
        };
        let result = self.install(log);
        match &result {
            Ok(()) => writeln!(log, "installed {}", self.version.as_deref().unwrap_or("the update")).ok(),
            Err(error) => {
                File::create(self.state.join(FAILED)).and_then(|mut file| file.write_all(error.as_bytes())).ok();
                writeln!(log, "failed: {error}").ok()
            }
        };
        if let Some(program) = &self.launch
            && let Err(error) = Command::new(program).current_dir(&self.target).spawn()
        {
            writeln!(log, "cannot start {}: {error}", program.display()).ok();
        }
        result
    }

    fn install(&self, log: &mut dyn Write) -> Result<(), String> {
        if let Some(pid) = self.wait {
            writeln!(log, "waiting for process {pid} to exit").ok();
            if !wait_for_exit(pid, EXIT_WAIT) {
                return Err(format!("the app (process {pid}) did not exit"));
            }
        }
        let moved = swap(&self.source, &self.target).map_err(|error| format!("cannot replace the installed files: {error}"))?;
        writeln!(log, "replaced {moved} files in {}", self.target.display()).ok();
        if let (Some(key), Some(version)) = (&self.uninstall, &self.version) {
            uninstall_version(key, version);
        }
        Ok(())
    }
}

/// A lock file, removed when dropped.
struct Lock(PathBuf);

impl Lock {
    /// Takes the lock at `path`, or none when a live helper holds it.
    fn take(path: &Path) -> Option<Self> {
        for _ in 0..2 {
            match OpenOptions::new().write(true).create_new(true).open(path) {
                Ok(_) => return Some(Self(path.to_owned())),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && is_stale(path) => {
                    let _ = std::fs::remove_file(path);
                }
                Err(_) => return None,
            }
        }
        None
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/* === Public Functions === */

/// Whether a helper is working on the update staged in `state` right now.
pub fn is_running(state: &Path) -> bool {
    let lock = state.join(LOCK);
    lock.exists() && !is_stale(&lock)
}

/// Replaces the files in `target` with every file in `source`, keeping folders and files `source`
/// does not have. Each installed file is moved into a backup folder before its new copy goes in;
/// if any step fails, the new copies are removed and the old files moved back. Returns how many
/// files were written.
pub fn swap(source: &Path, target: &Path) -> io::Result<usize> {
    let mut files = Vec::new();
    collect(source, Path::new(""), &mut files)?;
    let backup = target.join(BACKUP);
    // A Backup Left by an Earlier Run That Died Is Stale: Every File Is About to Be Written Again.
    let _ = std::fs::remove_dir_all(&backup);
    let mut moved: Vec<PathBuf> = Vec::new();
    let mut written: Vec<PathBuf> = Vec::new();
    let result = (|| {
        for relative in &files {
            let installed = target.join(relative);
            if installed.exists() {
                let aside = backup.join(relative);
                std::fs::create_dir_all(aside.parent().unwrap_or(&backup))?;
                retry(|| std::fs::rename(&installed, &aside))?;
                moved.push(relative.clone());
            }
            if let Some(parent) = installed.parent() {
                std::fs::create_dir_all(parent)?;
            }
            retry(|| std::fs::copy(source.join(relative), &installed).map(drop))?;
            written.push(relative.clone());
        }
        Ok(())
    })();
    if let Err(error) = result {
        for relative in &written {
            let _ = std::fs::remove_file(target.join(relative));
        }
        for relative in &moved {
            let _ = retry(|| std::fs::rename(backup.join(relative), target.join(relative)));
        }
        let _ = std::fs::remove_dir_all(&backup);
        return Err(error);
    }
    // A File Windows Still Maps Cannot Be Deleted Yet; the Next Update Clears It.
    let _ = std::fs::remove_dir_all(&backup);
    Ok(files.len())
}

/// Whether process `pid` ended within `limit`.
pub fn wait_for_exit(pid: u32, limit: Duration) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
        #[allow(unsafe_code)]
        // SAFETY: The handle comes from `OpenProcess`, is checked for null, waited on and closed once.
        unsafe {
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if handle.is_null() {
                // The Process Is Already Gone.
                return true;
            }
            let waited = WaitForSingleObject(handle, u32::try_from(limit.as_millis()).unwrap_or(u32::MAX));
            CloseHandle(handle);
            waited == WAIT_OBJECT_0
        }
    }
    #[cfg(not(windows))]
    {
        let start = Instant::now();
        while start.elapsed() < limit {
            let alive = Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success());
            if !alive {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }
}

/* === Private Functions === */

/// Every file under `folder`, relative to the source root.
fn collect(root: &Path, relative: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(root.join(relative))?.collect::<io::Result<_>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = relative.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            collect(root, &path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

/// Runs `step` until it succeeds or has failed for [`MOVE_WAIT`].
fn retry(mut step: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let start = Instant::now();
    loop {
        match step() {
            Ok(()) => return Ok(()),
            Err(error) if start.elapsed() >= MOVE_WAIT || error.kind() == io::ErrorKind::NotFound => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Whether the file at `path` was last written longer than [`STALE_LOCK`] ago.
fn is_stale(path: &Path) -> bool {
    let age =
        std::fs::metadata(path).and_then(|metadata| metadata.modified()).ok().and_then(|time| SystemTime::now().duration_since(time).ok());
    age.is_none_or(|age| age > STALE_LOCK)
}

/// Points the Windows uninstall entry's version at the one just installed, when the entry exists.
fn uninstall_version(key: &str, version: &str) {
    if !cfg!(windows) || key.contains(['\\', '/', '"']) {
        return;
    }
    let key = format!(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{key}");
    let quiet = |command: &mut Command| -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            // `CREATE_NO_WINDOW`, So No Console Flashes Up.
            command.creation_flags(0x0800_0000);
        }
        command.status().is_ok_and(|status| status.success())
    };
    if quiet(Command::new("reg").args(["query", &key])) {
        quiet(Command::new("reg").args(["add", &key, "/v", "DisplayVersion", "/t", "REG_SZ", "/d", version, "/f"]));
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn reads_its_command_line() {
        let arguments =
            ["--wait", "42", "--source", "/c/updates/0.2.0/k", "--target", "/app", "--launch", "/app/k.exe", "--version", "0.2.0"];
        let plan = Plan::parse(arguments.map(OsString::from)).unwrap();
        assert_eq!(plan.wait, Some(42));
        assert_eq!(plan.state, PathBuf::from("/c/updates/0.2.0"));
        assert_eq!(plan.launch, Some(PathBuf::from("/app/k.exe")));
        assert!(Plan::parse(["--source", "/s"].map(OsString::from)).is_err());
        assert!(Plan::parse(["--wait"].map(OsString::from)).is_err());
        assert!(Plan::parse(["--bogus", "x"].map(OsString::from)).is_err());
    }

    #[test]
    fn swaps_every_staged_file_and_keeps_the_rest() {
        let folder = tempfile::tempdir().unwrap();
        let (source, target) = (folder.path().join("staged"), folder.path().join("app"));
        write(&source.join("kastalia.exe"), "new");
        write(&source.join("organization/organization.toml"), "new theme");
        write(&source.join("kastalia-update-helper.exe"), "helper");
        write(&target.join("kastalia.exe"), "old");
        write(&target.join("organization/organization.toml"), "old theme");
        write(&target.join("uninstall.exe"), "uninstaller");

        assert_eq!(swap(&source, &target).unwrap(), 3);
        assert_eq!(read(&target.join("kastalia.exe")), "new");
        assert_eq!(read(&target.join("organization/organization.toml")), "new theme");
        assert_eq!(read(&target.join("kastalia-update-helper.exe")), "helper");
        assert_eq!(read(&target.join("uninstall.exe")), "uninstaller", "files the update does not carry stay");
        assert!(!target.join(BACKUP).exists());
        assert_eq!(read(&source.join("kastalia.exe")), "new", "the staged files are copied, so the running helper stays put");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_swap_puts_the_old_files_back() {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = tempfile::tempdir().unwrap();
        let (source, target) = (folder.path().join("staged"), folder.path().join("app"));
        write(&source.join("a.exe"), "new a");
        write(&source.join("b/c.txt"), "new c");
        write(&target.join("a.exe"), "old a");
        write(&target.join("b/c.txt"), "old c");
        // `b/c.txt` Cannot Be Read, So the Swap Fails After `a.exe` Is Already Replaced.
        std::fs::set_permissions(source.join("b/c.txt"), std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(source.join("b/c.txt")).is_ok() {
            return; // Running as root, which reads anything.
        }
        assert!(swap(&source, &target).is_err());
        assert_eq!(read(&target.join("a.exe")), "old a");
        assert_eq!(read(&target.join("b/c.txt")), "old c");
        assert!(!target.join(BACKUP).exists());
    }

    #[test]
    fn a_run_marks_failure_and_holds_a_lock() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path().join("0.2.0");
        let plan = Plan {
            source: state.join("missing"),
            target: folder.path().join("app"),
            state: state.clone(),
            ..Plan::default()
        };
        std::fs::create_dir_all(&state).unwrap();
        let mut log = Vec::new();
        assert!(plan.run(&mut log).is_err());
        assert!(state.join(FAILED).exists());
        assert!(!state.join(LOCK).exists(), "the lock goes when the helper ends");

        std::fs::write(state.join(LOCK), "").unwrap();
        assert!(is_running(&state));
        assert!(plan.run(&mut log).unwrap_err().contains("already running"));
    }

    #[test]
    fn waits_for_a_process_to_exit() {
        let mut child = Command::new(if cfg!(windows) { "cmd" } else { "sleep" })
            .args(if cfg!(windows) { vec!["/C", "ping -n 2 127.0.0.1 >NUL"] } else { vec!["1"] })
            .spawn()
            .unwrap();
        let pid = child.id();
        let reaper = std::thread::spawn(move || child.wait());
        assert!(wait_for_exit(pid, Duration::from_secs(10)));
        reaper.join().unwrap().unwrap();
    }
}
