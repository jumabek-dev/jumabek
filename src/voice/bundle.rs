use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::process::Command;

use crate::embedding::model::{self, Progress};
use crate::skill_layer::environment;
use crate::voice::components::{Kind, Platform, Unit};
use crate::voice::installed;
use crate::voice::unpack::{self, Limits};

pub const SERVER_SCRIPT: &str = include_str!("piper_server.py");
const RENAME_TRIES: u32 = 10;
const LIMITS: Limits = Limits {
    bytes: 1_500_000_000,
    entries: 100_000,
};

pub fn present(unit: &Unit, home: &Path) -> bool {
    installed::present(home, &unit.name, &unit.version)
}

pub async fn install(
    unit: &Unit,
    home: &Path,
    platform: Platform,
    say: &mut (dyn FnMut(String) + Send),
    progress: &mut (dyn FnMut(&Progress) + Send),
) -> Result<(), String> {
    if present(unit, home) {
        say(format!(
            "{} {} is already installed",
            unit.name, unit.version
        ));
        return Ok(());
    }
    for part in &unit.parts {
        if !part.verified(home) {
            say(format!("downloading {}", part.file_name()));
            model::download(&part.spec(), &part.dir(home), progress)
                .await
                .map_err(|e| format!("{}: {e}", part.name))?;
        }
    }

    let place = unit.dir(home);
    let mut name = place.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    let staging = place.with_file_name(name);
    for leftover in [&staging, &place] {
        if leftover.exists() {
            std::fs::remove_dir_all(leftover)
                .map_err(|e| format!("cannot clear {}: {e}", leftover.display()))?;
        }
    }
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("cannot make {}: {e}", staging.display()))?;

    say(format!("installing {} {}", unit.name, unit.version));
    let filled = fill(unit, home, platform, &staging).await;
    if let Err(e) = filled {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("{} could not be installed: {e}", unit.name));
    }
    put_in_place(&staging, &place).await?;
    installed::add(home, &unit.name, &unit.version, &files_under(&place))?;
    for part in &unit.parts {
        let _ = std::fs::remove_dir_all(part.dir(home));
    }
    Ok(())
}

async fn put_in_place(staging: &Path, place: &Path) -> Result<(), String> {
    let mut tries = 0;
    loop {
        match std::fs::rename(staging, place) {
            Ok(()) => return Ok(()),
            Err(e) if tries == RENAME_TRIES => {
                return Err(format!("cannot put {} in place: {e}", place.display()));
            }
            Err(_) => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}

async fn fill(unit: &Unit, home: &Path, platform: Platform, into: &Path) -> Result<(), String> {
    let first = unit
        .parts
        .first()
        .ok_or_else(|| "there is nothing to install".to_string())?;
    match unit.kind {
        Kind::Files => {
            for part in &unit.parts {
                let from = part.file(home);
                let name = match part.file_name() {
                    "MODEL_CARD" => format!("{}.MODEL_CARD", part.name),
                    name => name.to_string(),
                };
                let to = into.join(name);
                std::fs::hard_link(&from, &to)
                    .or_else(|_| std::fs::copy(&from, &to).map(|_| ()))
                    .map_err(|e| format!("cannot place {}: {e}", to.display()))?;
            }
            Ok(())
        }
        Kind::Archive => extract(first.file(home), into.to_path_buf(), None).await,
        Kind::Programs(wanted) => {
            extract(first.file(home), into.to_path_buf(), Some(wanted)).await?;
            for name in wanted {
                if find(into, name).is_none() {
                    return Err(format!("the download holds no {name}"));
                }
            }
            Ok(())
        }
        Kind::Python => {
            extract(first.file(home), into.to_path_buf(), None).await?;
            let wheels: Vec<PathBuf> = unit.parts[1..].iter().map(|part| part.file(home)).collect();
            install_wheels(&python_in(into, platform), &wheels).await
        }
    }
}

async fn extract(
    archive: PathBuf,
    into: PathBuf,
    wanted: Option<&'static [&'static str]>,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let name = archive.to_string_lossy().to_lowercase();
        if name.ends_with(".zip") {
            unpack::zip(&archive, &into, LIMITS, &|path| {
                wanted.is_none_or(|wanted| {
                    path.file_name()
                        .is_some_and(|name| wanted.iter().any(|one| name == *one))
                })
            })
        } else {
            unpack::tar_gz(&archive, &into, LIMITS)
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

pub fn python_in(dir: &Path, platform: Platform) -> PathBuf {
    let python = dir.join("python");
    if platform == Platform::WindowsX64 {
        python.join("python.exe")
    } else {
        python.join("bin").join("python3")
    }
}

async fn install_wheels(python: &Path, wheels: &[PathBuf]) -> Result<(), String> {
    let mut command = Command::new(python);
    command
        .args([
            "-I",
            "-B",
            "-X",
            "utf8",
            "-m",
            "pip",
            "--isolated",
            "install",
        ])
        .args([
            "--no-index",
            "--no-deps",
            "--no-compile",
            "--no-cache-dir",
            "--disable-pip-version-check",
            "--no-warn-script-location",
        ])
        .args(wheels)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    environment::apply(&mut command, &Default::default());
    let output = command
        .output()
        .await
        .map_err(|e| format!("cannot run the private Python: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "pip failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

pub fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(entry.path());
            } else {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    files
}

pub fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    files_under(dir)
        .into_iter()
        .find(|file| file.file_name().is_some_and(|found| found == name))
}

pub fn script_dir(home: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};

    let short: String = model::hex(&Sha256::digest(SERVER_SCRIPT.as_bytes()))
        .chars()
        .take(12)
        .collect();
    home.join("voice").join("piper-server").join(short)
}

pub fn write_server_script(home: &Path) -> Result<PathBuf, String> {
    let dir = script_dir(home);
    let script = dir.join("server.py");
    if std::fs::read_to_string(&script).is_ok_and(|found| found == SERVER_SCRIPT) {
        return Ok(script);
    }
    let staging = dir.join("server.py.partial");
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&staging, SERVER_SCRIPT))
        .and_then(|()| std::fs::rename(&staging, &script))
        .map_err(|e| format!("cannot write the speech server: {e}"))?;
    let version = dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    installed::add(
        home,
        "piper-server",
        &version,
        std::slice::from_ref(&script),
    )?;
    Ok(script)
}

#[cfg(windows)]
pub fn free_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let existing = path.ancestors().find(|folder| folder.is_dir())?;
    let wide: Vec<u16> = existing.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    let done = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (done != 0).then_some(free)
}

#[cfg(unix)]
pub fn free_space(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;

    let existing = path.ancestors().find(|folder| folder.is_dir())?;
    let name = std::ffi::CString::new(existing.as_os_str().as_bytes()).ok()?;
    let mut found: libc::statvfs = unsafe { std::mem::zeroed() };
    let done = unsafe { libc::statvfs(name.as_ptr(), &mut found) };
    (done == 0).then(|| (found.f_bavail as u64).saturating_mul(found.f_frsize as u64))
}

#[derive(Debug, Clone, Default)]
pub struct Machine {
    pub missing_dlls: Vec<&'static str>,
    pub glibc: Option<(u32, u32)>,
    pub libgomp: bool,
    pub macos: Option<(u32, u32)>,
}

const RUNTIME_DLLS: &[&str] = &[
    "MSVCP140.dll",
    "VCRUNTIME140.dll",
    "VCRUNTIME140_1.dll",
    "VCOMP140.dll",
];
const RUNTIME_LINK: &str = "https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist";

impl Machine {
    pub fn inspect() -> Machine {
        Machine {
            missing_dlls: missing_dlls(),
            glibc: glibc(),
            libgomp: has_libgomp(),
            macos: macos(),
        }
    }

    pub fn lacks(&self, platform: Platform, recognition: bool) -> Option<String> {
        match platform {
            Platform::MacArm64 => self.macos.is_none_or(|found| found < (14, 0)).then(|| {
                "speech output needs macOS 14 or newer; update macOS, or use your own server"
                    .to_string()
            }),
            Platform::WindowsX64 => {
                let missing: Vec<&str> = self
                    .missing_dlls
                    .iter()
                    .copied()
                    .filter(|dll| recognition || *dll != "VCOMP140.dll")
                    .collect();
                (!missing.is_empty()).then(|| {
                    format!(
                        "the Microsoft Visual C++ 2015-2022 runtime is missing ({}). Install the \
                         x64 package from {RUNTIME_LINK} and run this again",
                        missing.join(", ")
                    )
                })
            }
            Platform::LinuxX64 => {
                let needed = if recognition { (2, 34) } else { (2, 28) };
                let mut lacking = Vec::new();
                if self.glibc.is_none_or(|found| found < needed) {
                    lacking.push(format!("glibc {}.{} or newer", needed.0, needed.1));
                }
                if recognition && !self.libgomp {
                    lacking
                        .push("libgomp (apt install libgomp1, or dnf install libgomp)".to_string());
                }
                (!lacking.is_empty()).then(|| format!("this needs {}", lacking.join(" and ")))
            }
            _ => None,
        }
    }
}

fn macos() -> Option<(u32, u32)> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let output = std::process::Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut numbers = text.trim().split('.').map(|part| part.parse().ok());
    Some((numbers.next()??, numbers.next().flatten().unwrap_or(0)))
}

#[cfg(windows)]
fn missing_dlls() -> Vec<&'static str> {
    let system = std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32"))
        .unwrap_or_else(|| PathBuf::from("C:\\Windows\\System32"));
    RUNTIME_DLLS
        .iter()
        .copied()
        .filter(|dll| !system.join(dll).is_file())
        .collect()
}

#[cfg(not(windows))]
fn missing_dlls() -> Vec<&'static str> {
    RUNTIME_DLLS.to_vec()
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn glibc() -> Option<(u32, u32)> {
    let text = unsafe { std::ffi::CStr::from_ptr(libc::gnu_get_libc_version()) };
    let (major, minor) = text.to_str().ok()?.split_once('.')?;
    Some((major.parse().ok()?, minor.split('.').next()?.parse().ok()?))
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn glibc() -> Option<(u32, u32)> {
    let output = std::process::Command::new("getconf")
        .arg("GNU_LIBC_VERSION")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (major, minor) = text.split_whitespace().nth(1)?.split_once('.')?;
    Some((major.parse().ok()?, minor.split('.').next()?.parse().ok()?))
}

#[cfg(target_os = "linux")]
fn has_libgomp() -> bool {
    let handle = unsafe { libc::dlopen(c"libgomp.so.1".as_ptr(), libc::RTLD_LAZY) };
    if handle.is_null() {
        return false;
    }
    unsafe { libc::dlclose(handle) };
    true
}

#[cfg(not(target_os = "linux"))]
fn has_libgomp() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::process::{Child, Command, Stdio};

    use crate::voice::speakers::scratch::Dir;

    const STUB: &str = "class SynthesisConfig:\n    def __init__(self, **kwargs):\n        pass\n\n\nclass PiperVoice:\n    @staticmethod\n    def load(path, config_path=None):\n        return PiperVoice()\n\n    def synthesize_wav(self, text, out, syn_config=None):\n        out.setnchannels(1)\n        out.setsampwidth(2)\n        out.setframerate(22050)\n        out.writeframes(b'\\x00\\x00' * 100)\n";
    const RUN: &str = "import runpy, sys\nsys.path.insert(0, sys.argv[1])\nsys.argv = sys.argv[2:]\nrunpy.run_path(sys.argv[0], run_name='__main__')";

    struct Speech {
        child: Child,
        address: String,
        _home: Dir,
    }

    impl Drop for Speech {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn python() -> &'static str {
        ["python3", "python", "py"]
            .into_iter()
            .find(|name| {
                Command::new(name)
                    .args(["-I", "-c", "pass"])
                    .output()
                    .is_ok_and(|output| output.status.success())
            })
            .expect("these tests need Python 3")
    }

    fn start() -> Speech {
        let home = Dir::new();
        std::fs::write(home.path().join("piper.py"), STUB).unwrap();
        let script = write_server_script(home.path()).unwrap();
        let mut child = Command::new(python())
            .args(["-I", "-B", "-X", "utf8", "-c", RUN])
            .arg(home.path())
            .arg(script)
            .args(["--port", "0", "--voices"])
            .arg(home.path())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let address = lines
            .by_ref()
            .map_while(Result::ok)
            .find_map(|line| {
                line.split_once("listening on ")
                    .map(|(_, at)| at.trim().to_string())
            })
            .expect("the server never listened");
        std::thread::spawn(move || lines.for_each(drop));
        Speech {
            child,
            address,
            _home: home,
        }
    }

    fn post(server: &Speech, body: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(&server.address).unwrap();
        let head = format!(
            "POST /v1/audio/speech HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            server.address,
            body.len()
        );
        stream.write_all(head.as_bytes()).unwrap();
        stream.write_all(body.as_bytes()).unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).unwrap();
        let answer = String::from_utf8_lossy(&answer).into_owned();
        let status = answer.split(' ').nth(1).unwrap().parse().unwrap();
        let body = answer.split_once("\r\n\r\n").unwrap().1.to_string();
        (status, body)
    }

    fn refusal(body: &str) -> (u16, String) {
        let (status, answered) = post(&start(), body);
        let message =
            serde_json::from_str::<serde_json::Value>(&answered).unwrap()["error"]["message"]
                .as_str()
                .unwrap()
                .to_string();
        (status, message)
    }

    #[test]
    fn the_speech_server_refuses_a_body_that_is_not_json() {
        assert_eq!(refusal("{not json").0, 400);
    }

    #[test]
    fn the_speech_server_refuses_a_voice_it_does_not_have() {
        let (status, message) = refusal(r#"{"input":"a","voice":"nobody","language":"en"}"#);

        assert_eq!(status, 400, "{message}");
    }

    #[test]
    fn the_speech_server_refuses_an_oversized_body() {
        let body = format!(r#"{{"input":"{}"}}"#, "a".repeat(100_000));

        assert_eq!(refusal(&body).0, 413);
    }

    #[test]
    fn the_speech_server_answers_a_sentence_with_a_wav() {
        let (status, body) = post(&start(), r#"{"input":"a","voice":"en","language":"en"}"#);

        assert!(status == 200 && body.starts_with("RIFF"), "{status}");
    }

    #[test]
    fn the_speech_server_listens_on_loopback_only() {
        assert!(start().address.starts_with("127.0.0.1:"));
    }

    #[test]
    fn a_machine_without_the_runtime_is_told_where_to_get_it() {
        let machine = Machine {
            missing_dlls: vec!["VCOMP140.dll"],
            ..Machine::default()
        };

        let said = machine.lacks(Platform::WindowsX64, true).unwrap();

        assert!(said.contains(RUNTIME_LINK), "{said}");
    }

    #[test]
    fn a_mac_older_than_14_is_told_why_speech_is_not_installed() {
        let machine = Machine {
            macos: Some((13, 6)),
            ..Machine::default()
        };

        let said = machine.lacks(Platform::MacArm64, false).unwrap();

        assert!(said.contains("macOS 14"), "{said}");
    }

    #[test]
    fn an_old_glibc_is_named_for_recognition() {
        let machine = Machine {
            glibc: Some((2, 31)),
            libgomp: true,
            ..Machine::default()
        };

        let said = machine.lacks(Platform::LinuxX64, true).unwrap();

        assert!(said.contains("glibc 2.34"), "{said}");
    }
}
