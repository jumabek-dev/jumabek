//! Updating JumaBek by command.
//!
//! The same way the installers do it: look up the latest GitHub release, fetch
//! the archive built for this system, check it against the published checksum,
//! and put the new program and the shipped skill where the installer would. The
//! running program is never overwritten: the old file is renamed aside and the
//! new one moved into its place (which Windows allows for a program that is
//! running), so the old one stays as `<name>.previous` for `--rollback`.
//!
//! `prompt.md` is not touched here. The new build carries its own copy, and the
//! next start reconciles it with the user's file by the rules of
//! `core::prompt_version`: an untouched prompt moves forward, an edited one is
//! never overwritten.
//!
//! Nothing in here is reachable by the model: it is a command the person types.

use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};

/// The version running now.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// How long the lookup at startup may take. It runs beside everything else and
/// is dropped without a word if it is slower.
pub const STARTUP_PATIENCE: Duration = Duration::from_secs(2);
const LOOKUP_PATIENCE: Duration = Duration::from_secs(15);
const DOWNLOAD_PATIENCE: Duration = Duration::from_secs(300);
const NOTICE_EVERY: chrono::Duration = chrono::Duration::hours(24);
const NOTES_LINES: usize = 40;

/// Where releases are looked up and downloaded from.
#[derive(Clone, Debug)]
pub struct Source {
    /// `https://api.github.com/repos/<owner>/<repo>`
    api: String,
    /// `https://raw.githubusercontent.com/<owner>/<repo>`
    raw: String,
    /// `https://github.com/<owner>/<repo>/releases/download`
    downloads: String,
}

impl Source {
    pub fn new(api: &str, raw: &str, downloads: &str) -> Source {
        Source {
            api: api.trim_end_matches('/').to_string(),
            raw: raw.trim_end_matches('/').to_string(),
            downloads: downloads.trim_end_matches('/').to_string(),
        }
    }

    /// The repository the package was published from; `JUMABEK_REPO` points the
    /// lookup somewhere else, as it does for the installers.
    pub fn github() -> Source {
        let repo = std::env::var("JUMABEK_REPO").unwrap_or_else(|_| {
            env!("CARGO_PKG_REPOSITORY")
                .trim_start_matches("https://github.com/")
                .trim_end_matches('/')
                .trim_end_matches(".git")
                .to_string()
        });
        Source::new(
            &format!("https://api.github.com/repos/{repo}"),
            &format!("https://raw.githubusercontent.com/{repo}"),
            &format!("https://github.com/{repo}/releases/download"),
        )
    }
}

/// A release newer than the one running.
#[derive(Clone, Debug, PartialEq)]
pub struct Available {
    pub current: String,
    pub latest: String,
    pub tag: String,
    /// What the changelog says about the versions in between.
    pub notes: Vec<String>,
}

impl Available {
    /// What to show the person before asking.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "JumaBek {} -> {} is available",
            self.current, self.latest
        )];
        if !self.notes.is_empty() {
            lines.push(String::new());
            lines.push("What changed:".to_string());
            lines.extend(self.notes.iter().cloned());
        }
        lines
    }
}

fn numbers(version: &str) -> Option<(u64, u64, u64)> {
    let core = version
        .trim()
        .trim_start_matches('v')
        .split(['-', '+'])
        .next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    Some((
        parts.next()??,
        parts.next()??,
        parts.next().unwrap_or(Some(0))?,
    ))
}

/// Whether `latest` is a later version than `current`. A version that cannot
/// be read is never newer: an update is never offered on a guess.
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (numbers(latest), numbers(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

/// The changelog sections for versions after `current` up to `latest`.
pub fn excerpt(changelog: &str, current: &str, latest: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut inside = false;
    for line in changelog.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            let version = heading.split_whitespace().next().unwrap_or("");
            inside = is_newer(version, current) && !is_newer(version, latest);
        }
        if inside {
            out.push(line.trim_end().to_string());
        }
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    if out.len() > NOTES_LINES {
        out.truncate(NOTES_LINES);
        out.push("... (the rest is in CHANGELOG.md)".to_string());
    }
    out
}

fn client(patience: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(patience)
        .user_agent(concat!("jumabek/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("cannot start the lookup: {e}"))
}

fn unreachable_host(url: &str, why: &reqwest::Error) -> String {
    let host = url.split('/').nth(2).unwrap_or(url);
    if why.is_timeout() {
        format!(
            "cannot reach {host} (no answer in time): check the network connection and try again"
        )
    } else {
        format!("cannot reach {host} ({why}): check the network connection and try again")
    }
}

/// The tag of the newest release.
async fn latest_tag(source: &Source, patience: Duration) -> Result<String, String> {
    let url = format!("{}/releases/latest", source.api);
    let response = client(patience)?
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| unreachable_host(&url, &e))?;
    match response.status().as_u16() {
        200 => {}
        404 => return Err("no release has been published yet".to_string()),
        403 | 429 => {
            return Err("GitHub is limiting requests from here: try again in a while".to_string());
        }
        other => return Err(format!("GitHub answered {other} to the lookup")),
    }
    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("GitHub's answer could not be read: {e}"))?;
    body.get("tag_name")
        .and_then(|t| t.as_str())
        .map(str::to_string)
        .ok_or_else(|| "GitHub's answer names no release".to_string())
}

/// Whether a newer release exists, and what it changes.
pub async fn check(
    source: &Source,
    current: &str,
    patience: Duration,
) -> Result<Option<Available>, String> {
    let tag = latest_tag(source, patience).await?;
    let latest = tag.trim_start_matches('v').to_string();
    if !is_newer(&latest, current) {
        return Ok(None);
    }
    let notes = match client(patience)?
        .get(format!("{}/{}/CHANGELOG.md", source.raw, tag))
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => response
            .text()
            .await
            .map(|text| excerpt(&text, current, &latest))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    Ok(Some(Available {
        current: current.to_string(),
        latest,
        tag,
        notes,
    }))
}

/// How this copy of the program is installed.
#[derive(Debug, PartialEq)]
pub enum Install {
    /// The program of an installed release.
    Release,
    /// Built from a source checkout: `target/<profile>/` inside a Cargo project.
    Dev { checkout: PathBuf },
}

pub fn install_kind(exe: &Path) -> Install {
    for ancestor in exe.ancestors().skip(1) {
        if ancestor.file_name().is_some_and(|n| n == "target")
            && let Some(checkout) = ancestor.parent()
            && checkout.join("Cargo.toml").is_file()
        {
            return Install::Dev {
                checkout: checkout.to_path_buf(),
            };
        }
    }
    Install::Release
}

/// What to say instead of updating a build somebody made themselves.
pub fn dev_message(checkout: &Path) -> Vec<String> {
    vec![
        format!(
            "this JumaBek runs from a source checkout ({}), so there is nothing to replace.",
            checkout.display()
        ),
        "update it the way you built it:  git pull && cargo build --release".to_string(),
    ]
}

fn payload_target() -> Result<(&'static str, &'static str), String> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        other => return Err(format!("no build is published for {other}")),
    };
    match (std::env::consts::OS, arch) {
        ("windows", "x86_64") => Ok(("x86_64-pc-windows-msvc", "zip")),
        ("linux", "x86_64") => Ok(("x86_64-unknown-linux-gnu", "tar.gz")),
        ("macos", "x86_64") => Ok(("x86_64-apple-darwin", "tar.gz")),
        ("macos", "aarch64") => Ok(("aarch64-apple-darwin", "tar.gz")),
        (os, arch) => Err(format!(
            "no build is published for {arch} on {os}: build from source with cargo install"
        )),
    }
}

fn aside(file: &Path, suffix: &str) -> PathBuf {
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(suffix);
    file.with_file_name(name)
}

/// Puts `new` where `target` is. The file that was there is renamed to
/// `<target>.previous` first and the new one moved in, so a program that is
/// running (which Windows will not let anybody overwrite) is replaced without
/// being touched. If the move fails the old file is put back.
pub fn replace_binary(new: &Path, target: &Path) -> io::Result<()> {
    let staged = aside(target, "new");
    let previous = aside(target, "previous");
    std::fs::copy(new, &staged)?;
    if previous.exists() {
        std::fs::remove_file(&previous).inspect_err(|_| {
            let _ = std::fs::remove_file(&staged);
        })?;
    }
    let had_one = target.exists();
    if had_one {
        std::fs::rename(target, &previous).inspect_err(|_| {
            let _ = std::fs::remove_file(&staged);
        })?;
    }
    if let Err(e) = std::fs::rename(&staged, target) {
        if had_one {
            let _ = std::fs::rename(&previous, target);
        }
        let _ = std::fs::remove_file(&staged);
        return Err(e);
    }
    Ok(())
}

/// Goes back to the program before the last update, and keeps the one that is
/// being left as the new "previous", so the swap can be undone too.
pub fn rollback(exe: &Path) -> Result<(), String> {
    let previous = aside(exe, "previous");
    if !previous.is_file() {
        return Err(format!(
            "there is no earlier version next to {} to go back to",
            exe.display()
        ));
    }
    let leaving = aside(exe, "leaving");
    let _ = std::fs::remove_file(&leaving);
    std::fs::rename(exe, &leaving)
        .map_err(|e| format!("cannot move the current one aside: {e}"))?;
    if let Err(e) = std::fs::rename(&previous, exe) {
        let _ = std::fs::rename(&leaving, exe);
        return Err(format!("cannot bring the earlier version back: {e}"));
    }
    std::fs::rename(&leaving, &previous)
        .map_err(|e| format!("went back, but could not keep the newer one: {e}"))
}

async fn sha256_of(file: &Path) -> Result<String, String> {
    let file = file.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let attempts: Vec<(&str, Vec<std::ffi::OsString>)> = if cfg!(windows) {
            vec![(
                "certutil",
                vec!["-hashfile".into(), file.clone().into(), "SHA256".into()],
            )]
        } else {
            vec![
                ("sha256sum", vec![file.clone().into()]),
                (
                    "shasum",
                    vec!["-a".into(), "256".into(), file.clone().into()],
                ),
            ]
        };
        for (tool, args) in attempts {
            let Ok(out) = std::process::Command::new(tool).args(&args).output() else {
                continue;
            };
            if !out.status.success() {
                continue;
            }
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            let hash = text
                .lines()
                .map(|l| l.split_whitespace().collect::<String>())
                .find(|l| l.len() == 64 && l.chars().all(|c| c.is_ascii_hexdigit()));
            if let Some(hash) = hash {
                return Ok(hash.to_lowercase());
            }
        }
        Err("no tool to check the download was found (sha256sum, shasum or certutil)".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn unpack(archive: &Path, into: &Path) -> Result<(), String> {
    // bsdtar, which Windows ships, reads a zip as well as a tarball.
    let output = tokio::process::Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(into)
        .output()
        .await
        .map_err(|e| format!("cannot run tar to unpack the download: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "the download could not be unpacked: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn exe_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

/// Downloads the release and puts it where the installer would have: the
/// program at `exe`, the shipped skill in `skills_dir`. `before_replacing` runs
/// once the download is checked and nothing has changed yet (the snapshot).
pub async fn install(
    source: &Source,
    available: &Available,
    exe: &Path,
    skills_dir: &Path,
    before_replacing: &(dyn Fn() -> Result<String, String> + Sync),
    say: &mut (dyn FnMut(&str) + Send),
) -> Result<(), String> {
    let (target, extension) = payload_target()?;
    let asset = format!("jumabek-{target}.{extension}");
    let url = format!("{}/{}/{}", source.downloads, available.tag, asset);

    let work = std::env::temp_dir().join(format!("jumabek-update-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&work).map_err(|e| format!("cannot make a place to unpack: {e}"))?;
    let job = Job {
        url: &url,
        asset: &asset,
        target,
        latest: &available.latest,
        work: &work,
        exe,
        skills_dir,
    };
    let result = fetch_and_replace(&job, before_replacing, say).await;
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// Where one update comes from and goes to.
struct Job<'a> {
    url: &'a str,
    asset: &'a str,
    target: &'a str,
    latest: &'a str,
    work: &'a Path,
    exe: &'a Path,
    skills_dir: &'a Path,
}

async fn fetch_and_replace(
    job: &Job<'_>,
    before_replacing: &(dyn Fn() -> Result<String, String> + Sync),
    say: &mut (dyn FnMut(&str) + Send),
) -> Result<(), String> {
    let Job {
        url,
        asset,
        target,
        latest,
        work,
        exe,
        skills_dir,
    } = *job;
    say(&format!("downloading {asset}"));
    let http = client(DOWNLOAD_PATIENCE)?;
    let response = http
        .get(url)
        .send()
        .await
        .map_err(|e| unreachable_host(url, &e))?;
    if !response.status().is_success() {
        return Err(format!(
            "download failed ({}): {url}
is there a release built for {target}?",
            response.status()
        ));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|e| format!("the download broke off: {e}"))?;
    let archive = work.join(asset);
    std::fs::write(&archive, &bytes).map_err(|e| format!("cannot save the download: {e}"))?;

    match http.get(format!("{url}.sha256")).send().await {
        Ok(published) if published.status().is_success() => {
            let text = published.text().await.unwrap_or_default();
            let expected = text.split_whitespace().next().unwrap_or("").to_lowercase();
            if sha256_of(&archive).await? != expected {
                return Err(
                    "checksum mismatch: the download is not what the release published, nothing was changed"
                        .to_string(),
                );
            }
            say("checksum ok");
        }
        _ => say("no checksum published, continuing without verification"),
    }

    say("unpacking");
    unpack(&archive, work).await?;
    let payload = work.join(format!("jumabek-{target}"));
    let new_exe = payload.join(exe_name("jumabek"));
    if !new_exe.is_file() {
        return Err("the download holds no program: nothing was changed".to_string());
    }

    let snapshot = before_replacing()?;
    say(&format!("snapshot {snapshot} taken first"));

    let skill = payload.join(exe_name("shell_executor"));
    if skill.is_file() {
        let place = skills_dir.join(exe_name("shell_executor"));
        let _ = std::fs::create_dir_all(skills_dir);
        match replace_binary(&skill, &place) {
            Ok(()) => say("updated the shell_executor skill"),
            Err(e) => say(&format!(
                "could not update the shell_executor skill ({e}); it is probably running, update again after closing JumaBek"
            )),
        }
    }
    replace_binary(&new_exe, exe).map_err(|e| {
        format!(
            "cannot replace {}: {e}. Nothing else was changed; close any other JumaBek and try again",
            exe.display()
        )
    })?;
    say(&format!(
        "installed JumaBek {latest}: restart it to use it. The version before is kept for `jumabek update --rollback`."
    ));
    Ok(())
}

/// A snapshot of the settings and skills, taken before anything is replaced.
pub fn snapshot_first(version: &str) -> Result<String, String> {
    crate::supervisor::Supervisor::open()
        .and_then(|s| s.snapshot(&format!("before-update-{version}")))
        .map(|s| s.id)
        .map_err(|e| format!("could not take a snapshot first, so nothing was changed: {e}"))
}

/// Whether a lookup at startup is due, and what to say if it finds something.
/// At most one lookup a day: the time is written before it is made, so a slow
/// or failed one is not repeated at every start either.
pub async fn startup_notice<F, Fut>(
    cache: &Path,
    now: DateTime<Utc>,
    current: &str,
    lookup: F,
) -> Option<String>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Option<String>>,
{
    let last = std::fs::read_to_string(cache)
        .ok()
        .and_then(|t| DateTime::parse_from_rfc3339(t.trim()).ok())
        .map(|t| t.with_timezone(&Utc));
    if last.is_some_and(|last| now - last < NOTICE_EVERY) {
        return None;
    }
    let _ = std::fs::write(cache, now.to_rfc3339());
    let latest = lookup().await?;
    is_newer(&latest, current).then(|| format!("JumaBek {latest} available — /update"))
}

/// The notice for this start, if it is time and there is one. Quiet about every
/// failure.
pub async fn startup_notice_now() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    if install_kind(&exe) != Install::Release {
        return None;
    }
    let cache = crate::configs::jumabek_dir()?.join("update-check");
    let source = Source::github();
    startup_notice(&cache, Utc::now(), CURRENT, || async {
        let tag = tokio::time::timeout(STARTUP_PATIENCE, latest_tag(&source, STARTUP_PATIENCE))
            .await
            .ok()?
            .ok()?;
        Some(tag.trim_start_matches('v').to_string())
    })
    .await
}

/// `/update` and `/update check`, from the terminal: the same lookup, the same
/// words, and a question before anything is installed.
pub async fn lookup_lines() -> Result<(Vec<String>, Option<Available>), String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot tell where I run from: {e}"))?;
    if let Install::Dev { checkout } = install_kind(&exe) {
        return Ok((dev_message(&checkout), None));
    }
    match check(&Source::github(), CURRENT, LOOKUP_PATIENCE).await? {
        None => Ok((
            vec![format!("JumaBek {CURRENT} is the latest version")],
            None,
        )),
        Some(found) => Ok((found.lines(), Some(found))),
    }
}

/// Installs what `lookup_lines` found, for the person who said yes.
pub async fn install_now(found: &Available) -> Result<Vec<String>, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot tell where I run from: {e}"))?;
    let skills = crate::skill_layer::loader::skills_dir()
        .ok_or_else(|| "cannot resolve the home directory".to_string())?;
    let version = found.latest.clone();
    let mut said: Vec<String> = Vec::new();
    install(
        &Source::github(),
        found,
        &exe,
        &skills,
        &move || snapshot_first(&version),
        &mut |line| said.push(line.to_string()),
    )
    .await?;
    Ok(said)
}

fn asked_yes(answer: &str) -> bool {
    matches!(
        answer.trim().to_lowercase().as_str(),
        "y" | "yes" | "д" | "да"
    )
}

/// `jumabek update [--check] [--yes] [--rollback]`.
pub async fn console(check_only: bool, yes: bool, back: bool) -> Result<(), String> {
    use std::io::{BufRead, IsTerminal, Write};

    let exe = std::env::current_exe().map_err(|e| format!("cannot tell where I run from: {e}"))?;
    if let Install::Dev { checkout } = install_kind(&exe) {
        for line in dev_message(&checkout) {
            println!("  {line}");
        }
        return Ok(());
    }
    if back {
        rollback(&exe)?;
        println!("  went back to the version before. Restart JumaBek to use it.");
        return Ok(());
    }

    let (lines, found) = lookup_lines().await?;
    println!();
    for line in lines {
        println!("  {line}");
    }
    println!();
    let Some(found) = found else {
        return Ok(());
    };
    if check_only {
        println!("  `jumabek update` installs it.");
        return Ok(());
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            return Err(
                "nobody is here to ask: run `jumabek update --yes` to install without asking"
                    .to_string(),
            );
        }
        print!("  Install it now? [y/N] ");
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        if !asked_yes(&answer) {
            println!("  left as it was.");
            return Ok(());
        }
    }
    for line in install_now(&found).await? {
        println!("  {line}");
    }
    println!();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A stand-in for GitHub on a local port: answers each path with its body.
    async fn serve(routes: Vec<(&'static str, String)>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let routes = routes.clone();
                tokio::spawn(async move {
                    let mut buffer = vec![0u8; 4096];
                    let n = stream.read(&mut buffer).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..n]).to_string();
                    let path = request
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_string();
                    let (status, body) = match routes.iter().find(|(p, _)| *p == path) {
                        Some((_, body)) => ("200 OK", body.clone()),
                        None => ("404 Not Found", String::new()),
                    };
                    let reply = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(reply.as_bytes()).await;
                });
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    fn source(base: &str) -> Source {
        Source::new(
            &format!("{base}/api"),
            &format!("{base}/raw"),
            &format!("{base}/download"),
        )
    }

    const CHANGELOG: &str = "# Changelog\n\n## 9.9.9\n\n### Added\n\n- the newest thing\n\n## 3.1.0\n\n- the middle thing\n\n## 3.0.0\n\n- what is installed already\n";

    #[tokio::test]
    async fn update_check_reports_a_newer_version() {
        let base = serve(vec![
            (
                "/api/releases/latest",
                r#"{"tag_name":"v9.9.9"}"#.to_string(),
            ),
            ("/raw/v9.9.9/CHANGELOG.md", CHANGELOG.to_string()),
        ])
        .await;

        let found = check(&source(&base), "3.0.0", Duration::from_secs(5))
            .await
            .expect("the lookup failed")
            .expect("a newer version was not reported");

        assert_eq!(
            (found.current.as_str(), found.latest.as_str()),
            ("3.0.0", "9.9.9")
        );
        let notes = found.notes.join("\n");
        assert!(notes.contains("the newest thing") && notes.contains("the middle thing"));
        assert!(
            !notes.contains("installed already"),
            "the installed version's notes were shown"
        );
        assert!(found.lines()[0].contains("3.0.0 -> 9.9.9"));

        let same = check(&source(&base), "9.9.9", Duration::from_secs(5)).await;
        assert_eq!(same, Ok(None), "the latest version was offered to itself");
    }

    #[tokio::test]
    async fn a_lookup_with_no_network_says_so_plainly() {
        // Nothing listens on this port.
        let said = check(
            &source("http://127.0.0.1:9"),
            "3.0.0",
            Duration::from_secs(2),
        )
        .await
        .expect_err("it cannot have worked");
        assert!(
            said.contains("cannot reach") && said.contains("network"),
            "{said}"
        );

        let base = serve(vec![]).await;
        let said = check(&source(&base), "3.0.0", Duration::from_secs(2))
            .await
            .expect_err("a 404 is not a release");
        assert!(said.contains("no release"), "{said}");
    }

    #[test]
    fn versions_are_compared_by_their_numbers_not_their_text() {
        assert!(is_newer("3.10.0", "3.9.0"));
        assert!(is_newer("v4.0.0", "3.9.9"));
        assert!(!is_newer("3.0.0", "3.0.0"));
        assert!(!is_newer("2.9.9", "3.0.0"));
        assert!(
            !is_newer("nightly", "3.0.0"),
            "a guess was taken for an update"
        );
    }

    #[test]
    fn update_in_a_dev_checkout_explains_git_pull() {
        let dir = std::env::temp_dir().join(format!("jumabek-dev-{}", uuid::Uuid::new_v4()));
        let built = dir.join("target").join("debug");
        std::fs::create_dir_all(&built).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]").unwrap();
        let exe = built.join("jumabek.exe");

        let kind = install_kind(&exe);
        assert_eq!(
            kind,
            Install::Dev {
                checkout: dir.clone()
            }
        );
        let said = dev_message(&dir).join("\n");
        assert!(
            said.contains("git pull") && said.contains("cargo build"),
            "{said}"
        );

        let installed = std::env::temp_dir()
            .join("home")
            .join(".jumabek")
            .join("bin");
        assert_eq!(
            install_kind(&installed.join("jumabek.exe")),
            Install::Release
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_replaces_the_binary_via_rename_on_windows_style_paths() {
        let dir = std::env::temp_dir().join(format!("jumabek-swap-{}", uuid::Uuid::new_v4()));
        let bin = dir
            .join("Users")
            .join("Some One")
            .join(".jumabek")
            .join("bin (x86)");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("jumabek.exe");
        std::fs::write(&exe, "old build").unwrap();
        let fresh = dir.join("jumabek-x86_64-pc-windows-msvc");
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::write(fresh.join("jumabek.exe"), "new build").unwrap();

        replace_binary(&fresh.join("jumabek.exe"), &exe).expect("the swap failed");

        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "new build");
        assert_eq!(
            std::fs::read_to_string(bin.join("jumabek.exe.previous")).unwrap(),
            "old build",
            "the old program was not kept"
        );
        assert!(
            !bin.join("jumabek.exe.new").exists(),
            "a staged copy was left behind"
        );

        rollback(&exe).expect("the rollback failed");
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old build");
        assert_eq!(
            std::fs::read_to_string(bin.join("jumabek.exe.previous")).unwrap(),
            "new build",
            "the newer one was thrown away"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rollback_with_nothing_to_go_back_to_says_so() {
        let dir = std::env::temp_dir().join(format!("jumabek-none-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("jumabek");
        std::fs::write(&exe, "only one").unwrap();
        let said = rollback(&exe).expect_err("there was nothing to go back to");
        assert!(said.contains("no earlier version"), "{said}");
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "only one");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_startup_update_notice_is_shown_at_most_once_a_day() {
        let dir = std::env::temp_dir().join(format!("jumabek-notice-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("update-check");
        let looked = AtomicUsize::new(0);
        let lookup = || async {
            looked.fetch_add(1, Ordering::SeqCst);
            Some("9.9.9".to_string())
        };
        let morning = Utc::now();

        let first = startup_notice(&cache, morning, "3.0.0", lookup).await;
        assert_eq!(first.as_deref(), Some("JumaBek 9.9.9 available — /update"));

        let later = morning + chrono::Duration::hours(3);
        assert_eq!(startup_notice(&cache, later, "3.0.0", lookup).await, None);
        assert_eq!(
            looked.load(Ordering::SeqCst),
            1,
            "it looked again within a day"
        );

        let tomorrow = morning + chrono::Duration::hours(25);
        assert!(
            startup_notice(&cache, tomorrow, "3.0.0", lookup)
                .await
                .is_some()
        );

        let current = morning + chrono::Duration::hours(60);
        assert_eq!(
            startup_notice(&cache, current, "9.9.9", lookup).await,
            None,
            "the version in use was announced as an update"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_failed_startup_lookup_is_silent_and_not_repeated_the_same_day() {
        let dir = std::env::temp_dir().join(format!("jumabek-quiet-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("update-check");
        let now = Utc::now();
        assert_eq!(
            startup_notice(&cache, now, "3.0.0", || async { None }).await,
            None
        );
        assert!(cache.is_file(), "the attempt was not written down");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
