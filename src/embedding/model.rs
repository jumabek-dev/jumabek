use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

pub const NAME: &str = "multilingual-e5-small";
pub const APPROX_SIZE: &str = "470 MB";
const REPO_URL: &str = "https://huggingface.co/intfloat/multilingual-e5-small/resolve";
const REVISION: &str = "614241f622f53c4eeff9890bdc4f31cfecc418b3";
const REVISION_MARK: &str = "REVISION";
const CONNECT_PATIENCE: Duration = Duration::from_secs(30);
const STALL_PATIENCE: Duration = Duration::from_secs(60);
const RETRY_PAUSE: Duration = Duration::from_secs(2);
const RETRIES: u32 = 8;

#[derive(Clone, Debug)]
pub struct FileSpec {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct ModelSpec {
    pub name: String,
    pub revision: String,
    pub base_url: String,
    pub files: Vec<FileSpec>,
}

impl ModelSpec {
    pub fn e5_small() -> ModelSpec {
        let file = |name: &str, size: u64, sha256: &str| FileSpec {
            name: name.to_string(),
            size,
            sha256: sha256.to_string(),
        };
        ModelSpec {
            name: NAME.to_string(),
            revision: REVISION.to_string(),
            base_url: format!("{REPO_URL}/{REVISION}"),
            files: vec![
                file(
                    "config.json",
                    655,
                    "69137736cab8b8903a07fe8afaafdda25aac55415a12a55d1bffa9f581abf959",
                ),
                file(
                    "tokenizer.json",
                    17_082_730,
                    "0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39",
                ),
                file(
                    "model.safetensors",
                    470_641_600,
                    "1a55775f53449dac10a2bcbc312469fac40b96d53198c407081a831f81c98477",
                ),
            ],
        }
    }

    pub fn tag(&self) -> String {
        let short: String = self.revision.chars().take(8).collect();
        format!("{}@{}", self.name, short)
    }
}

pub fn models_root() -> Option<PathBuf> {
    crate::configs::jumabek_dir().map(|home| home.join("models"))
}

pub fn model_dir(root: &Path, spec: &ModelSpec) -> PathBuf {
    root.join(&spec.name)
}

pub fn consent_file(root: &Path) -> PathBuf {
    root.join("consent.json")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Missing,
    Outdated { found: String },
    Incomplete(String),
    Installed,
}

impl Status {
    pub fn describe(&self, spec: &ModelSpec) -> String {
        match self {
            Status::Missing => format!("{} is not installed", spec.name),
            Status::Outdated { found } => format!(
                "{} is installed at revision {} but this JumaBek wants {}",
                spec.name,
                found.chars().take(8).collect::<String>(),
                spec.revision.chars().take(8).collect::<String>()
            ),
            Status::Incomplete(why) => format!("{} is damaged: {}", spec.name, why),
            Status::Installed => format!("{} is installed", spec.tag()),
        }
    }
}

pub fn status(dir: &Path, spec: &ModelSpec) -> Status {
    if !dir.is_dir() {
        return Status::Missing;
    }
    let Ok(found) = std::fs::read_to_string(dir.join(REVISION_MARK)) else {
        return Status::Incomplete("it has no revision mark".to_string());
    };
    let found = found.trim();
    if found != spec.revision {
        return Status::Outdated {
            found: found.to_string(),
        };
    }
    for file in &spec.files {
        match std::fs::metadata(dir.join(&file.name)) {
            Ok(meta) if meta.len() == file.size => {}
            Ok(_) => return Status::Incomplete(format!("{} has the wrong size", file.name)),
            Err(_) => return Status::Incomplete(format!("{} is missing", file.name)),
        }
    }
    Status::Installed
}

pub fn remove(dir: &Path) -> std::io::Result<bool> {
    if !dir.exists() {
        return Ok(false);
    }
    std::fs::remove_dir_all(dir)?;
    Ok(true)
}

pub struct Progress<'a> {
    pub file: &'a str,
    pub done: u64,
    pub total: u64,
}

fn staging_of(dir: &Path) -> PathBuf {
    let mut name = dir.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    dir.with_file_name(name)
}

pub async fn download(
    spec: &ModelSpec,
    dir: &Path,
    progress: &mut (dyn FnMut(&Progress) + Send),
) -> Result<(), String> {
    let staging = staging_of(dir);
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("cannot make a place for the download: {e}"))?;

    let outcome = fetch_all(spec, &staging, progress).await;
    let outcome = match outcome {
        Ok(()) => swap_in(&staging, dir),
        Err(e) => Err(e),
    };
    if outcome.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    outcome
}

fn swap_in(staging: &Path, dir: &Path) -> Result<(), String> {
    let mut name = dir.file_name().unwrap_or_default().to_os_string();
    name.push(".previous");
    let previous = dir.with_file_name(name);
    let _ = std::fs::remove_dir_all(&previous);

    let had_one = dir.exists();
    if had_one {
        std::fs::rename(dir, &previous)
            .map_err(|e| format!("cannot move the earlier copy of the model aside: {e}"))?;
    }
    if let Err(e) = std::fs::rename(staging, dir) {
        if had_one {
            let _ = std::fs::rename(&previous, dir);
        }
        return Err(format!("cannot put the model in place: {e}"));
    }
    let _ = std::fs::remove_dir_all(&previous);
    Ok(())
}

async fn fetch_all(
    spec: &ModelSpec,
    staging: &Path,
    progress: &mut (dyn FnMut(&Progress) + Send),
) -> Result<(), String> {
    let http = reqwest::Client::builder()
        .connect_timeout(CONNECT_PATIENCE)
        .user_agent(concat!("jumabek/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("cannot start the download: {e}"))?;

    for file in &spec.files {
        fetch_one(&http, spec, file, staging, progress).await?;
    }

    std::fs::write(staging.join(REVISION_MARK), &spec.revision)
        .map_err(|e| format!("cannot mark the model's revision: {e}"))
}

async fn fetch_one(
    http: &reqwest::Client,
    spec: &ModelSpec,
    file: &FileSpec,
    staging: &Path,
    progress: &mut (dyn FnMut(&Progress) + Send),
) -> Result<(), String> {
    let url = format!("{}/{}", spec.base_url, file.name);
    let path = staging.join(&file.name);
    let mut transfer = fresh(&path, &file.name).await?;
    let mut failures = 0;

    progress(&Progress {
        file: &file.name,
        done: 0,
        total: file.size,
    });

    loop {
        let mut request = http.get(&url);
        if transfer.done > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={}-", transfer.done));
        }
        let response = match request.send().await {
            Ok(response) => response,
            Err(e) => {
                failures += 1;
                if failures > RETRIES {
                    let host = url.split('/').nth(2).unwrap_or(&url);
                    return Err(format!(
                        "cannot reach {host} ({e}): check the network connection and try again"
                    ));
                }
                tokio::time::sleep(RETRY_PAUSE).await;
                continue;
            }
        };
        let status = response.status();
        if !status.is_success() {
            return Err(format!(
                "the download of {} failed ({status}): {url}",
                file.name
            ));
        }
        if transfer.done > 0 && status != reqwest::StatusCode::PARTIAL_CONTENT {
            transfer = fresh(&path, &file.name).await?;
        }

        match pump(response, &mut transfer, file, progress).await {
            Ok(()) if transfer.done >= file.size => break,
            Ok(()) => failures += 1,
            Err(Trouble::Fatal(why)) => return Err(why),
            Err(Trouble::Again(why)) => {
                failures += 1;
                if failures > RETRIES {
                    return Err(why);
                }
            }
        }
        if failures > RETRIES {
            return Err(format!("the download of {} keeps ending early", file.name));
        }
        tokio::time::sleep(RETRY_PAUSE).await;
    }

    transfer
        .out
        .flush()
        .await
        .map_err(|e| format!("cannot save {}: {e}", file.name))?;

    if transfer.done != file.size {
        return Err(format!(
            "{} came to {} bytes, expected {}: nothing was installed",
            file.name, transfer.done, file.size
        ));
    }
    let digest = hex(&transfer.hasher.finalize());
    if digest != file.sha256 {
        return Err(format!(
            "checksum mismatch for {}: the download is not what was pinned, nothing was installed",
            file.name
        ));
    }
    progress(&Progress {
        file: &file.name,
        done: transfer.done,
        total: file.size,
    });
    Ok(())
}

struct Transfer {
    out: tokio::fs::File,
    hasher: Sha256,
    done: u64,
    reported: u64,
}

enum Trouble {
    Again(String),
    Fatal(String),
}

async fn fresh(path: &Path, name: &str) -> Result<Transfer, String> {
    let out = tokio::fs::File::create(path)
        .await
        .map_err(|e| format!("cannot save {name}: {e}"))?;
    Ok(Transfer {
        out,
        hasher: Sha256::new(),
        done: 0,
        reported: 0,
    })
}

async fn pump(
    response: reqwest::Response,
    transfer: &mut Transfer,
    file: &FileSpec,
    progress: &mut (dyn FnMut(&Progress) + Send),
) -> Result<(), Trouble> {
    let step = (file.size / 100).max(1);
    let mut stream = response.bytes_stream();
    loop {
        let next = tokio::time::timeout(STALL_PATIENCE, stream.next())
            .await
            .map_err(|_| Trouble::Again(format!("the download of {} stalled", file.name)))?;
        let Some(chunk) = next else {
            return Ok(());
        };
        let chunk = chunk
            .map_err(|e| Trouble::Again(format!("the download of {} broke off: {e}", file.name)))?;
        transfer.hasher.update(&chunk);
        transfer
            .out
            .write_all(&chunk)
            .await
            .map_err(|e| Trouble::Fatal(format!("cannot save {}: {e}", file.name)))?;
        transfer.done += chunk.len() as u64;
        if transfer.done > file.size {
            return Err(Trouble::Fatal(format!(
                "{} is bigger than pinned: nothing was installed",
                file.name
            )));
        }
        if transfer.done - transfer.reported >= step {
            transfer.reported = transfer.done;
            progress(&Progress {
                file: &file.name,
                done: transfer.done,
                total: file.size,
            });
        }
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    fn sha(bytes: &[u8]) -> String {
        hex(&Sha256::digest(bytes))
    }

    fn fixture_spec(base: &str, files: &[(&str, &[u8])]) -> ModelSpec {
        ModelSpec {
            name: "tiny".to_string(),
            revision: "abc123def456".to_string(),
            base_url: base.to_string(),
            files: files
                .iter()
                .map(|(name, body)| FileSpec {
                    name: name.to_string(),
                    size: body.len() as u64,
                    sha256: sha(body),
                })
                .collect(),
        }
    }

    async fn serve(routes: Vec<(&'static str, Vec<u8>)>) -> String {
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
                        None => ("404 Not Found", Vec::new()),
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                });
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    fn scratch(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("jumabek-model-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_pinned_revision_is_a_full_commit_hash() {
        let spec = ModelSpec::e5_small();
        assert_eq!(spec.revision.len(), 40);
        assert!(spec.revision.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(spec.base_url.ends_with(&spec.revision));
    }

    #[test]
    fn every_pinned_checksum_is_a_sha256() {
        for file in ModelSpec::e5_small().files {
            assert_eq!(file.sha256.len(), 64, "{}", file.name);
            assert!(file.sha256.chars().all(|c| c.is_ascii_hexdigit()));
        }
    }

    #[test]
    fn a_folder_that_does_not_exist_is_reported_missing_without_any_network() {
        let root = scratch("missing");
        let spec = ModelSpec::e5_small();
        assert_eq!(status(&model_dir(&root, &spec), &spec), Status::Missing);
    }

    #[test]
    fn a_folder_without_a_revision_mark_is_reported_damaged() {
        let root = scratch("unmarked");
        let spec = ModelSpec::e5_small();
        let dir = model_dir(&root, &spec);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(matches!(status(&dir, &spec), Status::Incomplete(_)));
    }

    #[test]
    fn a_model_of_another_revision_is_reported_outdated() {
        let root = scratch("outdated");
        let spec = ModelSpec::e5_small();
        let dir = model_dir(&root, &spec);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(REVISION_MARK), "0000000").unwrap();
        assert_eq!(
            status(&dir, &spec),
            Status::Outdated {
                found: "0000000".to_string()
            }
        );
    }

    #[tokio::test]
    async fn a_download_that_matches_its_checksums_is_installed_and_reported_so() {
        let body = b"hello model".to_vec();
        let base = serve(vec![("/a.bin", body.clone())]).await;
        let spec = fixture_spec(&base, &[("a.bin", &body)]);
        let root = scratch("good");
        let dir = model_dir(&root, &spec);

        download(&spec, &dir, &mut |_| {}).await.unwrap();

        assert_eq!(status(&dir, &spec), Status::Installed);
        assert!(!staging_of(&dir).exists());
    }

    #[tokio::test]
    async fn a_download_with_the_wrong_checksum_is_refused_and_leaves_nothing_behind() {
        let base = serve(vec![("/a.bin", b"tampered!!!".to_vec())]).await;
        let spec = fixture_spec(&base, &[("a.bin", b"hello model")]);
        let root = scratch("bad");
        let dir = model_dir(&root, &spec);

        let failure = download(&spec, &dir, &mut |_| {}).await.unwrap_err();

        assert!(failure.contains("checksum mismatch"), "{failure}");
        assert!(!dir.exists());
        assert!(!staging_of(&dir).exists());
    }

    #[tokio::test]
    async fn a_failed_download_leaves_an_earlier_working_copy_alone() {
        let good = b"hello model".to_vec();
        let base = serve(vec![("/a.bin", good.clone())]).await;
        let spec = fixture_spec(&base, &[("a.bin", &good)]);
        let root = scratch("keep");
        let dir = model_dir(&root, &spec);
        download(&spec, &dir, &mut |_| {}).await.unwrap();

        let broken = serve(vec![("/a.bin", b"tampered!!!".to_vec())]).await;
        let mut again = spec.clone();
        again.base_url = broken;
        assert!(download(&again, &dir, &mut |_| {}).await.is_err());

        assert_eq!(status(&dir, &spec), Status::Installed);
    }

    #[tokio::test]
    async fn a_connection_that_breaks_off_midway_is_resumed_and_still_verified() {
        let body: Vec<u8> = (0..4000u32).map(|n| (n % 251) as u8).collect();
        let served = body.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut first = true;
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut buffer = vec![0u8; 4096];
                let n = stream.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..n]).to_lowercase();
                let from = request
                    .lines()
                    .find_map(|l| l.strip_prefix("range: bytes="))
                    .and_then(|r| r.trim_end_matches('-').trim().parse::<usize>().ok())
                    .unwrap_or(0);
                let rest = &served[from..];
                let status = if from > 0 {
                    "206 Partial Content"
                } else {
                    "200 OK"
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    rest.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                if first {
                    first = false;
                    let _ = stream.write_all(&rest[..rest.len() / 2]).await;
                } else {
                    let _ = stream.write_all(rest).await;
                }
            }
        });
        let spec = fixture_spec(&format!("http://127.0.0.1:{port}"), &[("a.bin", &body)]);
        let root = scratch("resume");
        let dir = model_dir(&root, &spec);

        let outcome = download(&spec, &dir, &mut |_| {}).await;

        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(status(&dir, &spec), Status::Installed);
    }

    #[tokio::test]
    async fn a_file_the_server_does_not_have_fails_the_download_cleanly() {
        let base = serve(Vec::new()).await;
        let spec = fixture_spec(&base, &[("a.bin", b"hello model")]);
        let root = scratch("absent");
        let dir = model_dir(&root, &spec);

        let failure = download(&spec, &dir, &mut |_| {}).await.unwrap_err();

        assert!(failure.contains("404"), "{failure}");
        assert!(!dir.exists());
        assert!(!staging_of(&dir).exists());
    }

    #[test]
    fn a_swap_that_cannot_complete_puts_the_earlier_copy_back() {
        let root = scratch("swap");
        let dir = root.join("m");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("f"), "old").unwrap();

        let failure = swap_in(&root.join("missing.partial"), &dir);

        assert!(failure.is_err());
        assert_eq!(std::fs::read_to_string(dir.join("f")).unwrap(), "old");
    }

    #[test]
    fn removing_the_model_deletes_its_folder_and_says_whether_there_was_one() {
        let root = scratch("remove");
        let dir = root.join("m");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("f"), "x").unwrap();

        assert!(remove(&dir).unwrap());
        assert!(!dir.exists());
        assert!(!remove(&dir).unwrap());
    }
}
