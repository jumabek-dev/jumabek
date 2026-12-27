use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::multipart::{Form, Part};
use tokio::sync::watch;

use crate::error::{JumabekError, JumabekResult};
use crate::voice::builtin::{self, Model};
use crate::voice::local_tts::check_wav;
use crate::voice::speakers::{Book, Print};
use crate::voice::vad::SAMPLE_RATE;
use crate::voice::wav;

pub const DEFAULT_THRESHOLD: f32 = 0.45;
pub const DEFAULT_MARGIN: f32 = 0.15;
pub const WAIT_AFTER_TEXT: Duration = Duration::from_secs(1);
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const PENDING_LIMIT: usize = 8;
const HEARD_EXPIRES: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq)]
pub struct Speaker {
    pub name: Option<String>,
    pub score: f32,
}

impl Speaker {
    pub fn unknown(score: f32) -> Speaker {
        Speaker { name: None, score }
    }

    pub fn hint(&self) -> String {
        match &self.name {
            Some(name) => format!(
                "speaker: {} ({:.2}) [unconfirmed hint from the voice, not proof of who it is]",
                name, self.score
            ),
            None => "speaker: unknown [unconfirmed hint from the voice]".to_string(),
        }
    }

    pub fn event_text(&self) -> String {
        match &self.name {
            Some(name) => format!("speaker: {} ({:.2})", name, self.score),
            None => format!("speaker: unknown (best {:.2})", self.score),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    BuiltIn(PathBuf),
    Server(String),
}

impl Source {
    fn from_url(url: Option<&str>) -> JumabekResult<Source> {
        let Some(url) = url.map(str::trim).filter(|u| !u.is_empty()) else {
            return crate::configs::jumabek_dir()
                .map(Source::BuiltIn)
                .ok_or_else(|| {
                    JumabekError::ConfigError("cannot resolve the home directory".to_string())
                });
        };
        let parsed = reqwest::Url::parse(url).map_err(|e| {
            JumabekError::ConfigError(format!(
                "[agent] speaker_url '{}' is not a valid address: {}",
                url, e
            ))
        })?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err(JumabekError::ConfigError(format!(
                "[agent] speaker_url '{}' must be an http:// or https:// address",
                url
            )));
        }
        Ok(Source::Server(url.to_string()))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub source: Source,
    pub threshold: f32,
    pub margin: f32,
}

impl Settings {
    pub fn from_config(
        provider: &str,
        url: Option<&str>,
        threshold: Option<f32>,
        margin: Option<f32>,
    ) -> JumabekResult<Option<Settings>> {
        match provider.trim().to_lowercase().as_str() {
            "" | "off" => Ok(None),
            "local" => {
                let source = Source::from_url(url)?;
                let threshold = threshold.unwrap_or(DEFAULT_THRESHOLD);
                let margin = margin.unwrap_or(DEFAULT_MARGIN);
                for (key, value) in [("speaker_threshold", threshold), ("speaker_margin", margin)] {
                    if !(0.0..=1.0).contains(&value) {
                        return Err(JumabekError::ConfigError(format!(
                            "[agent] {} {} must be between 0 and 1",
                            key, value
                        )));
                    }
                }
                Ok(Some(Settings {
                    source,
                    threshold,
                    margin,
                }))
            }
            other => Err(JumabekError::ConfigError(format!(
                "[agent] speaker_provider '{}' is not known; use \"off\" or \"local\"",
                other
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Embedding {
    pub model: String,
    pub vector: Vec<f32>,
}

pub struct Client {
    http: reqwest::Client,
    url: String,
    max_bytes: usize,
}

impl Client {
    #[cfg(test)]
    pub fn with_limit(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    pub fn new(url: &str) -> JumabekResult<Self> {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| JumabekError::InternalError(format!("cannot build http client: {}", e)))?;
        Ok(Client {
            http,
            url: url.to_string(),
            max_bytes: MAX_RESPONSE_BYTES,
        })
    }

    pub async fn embed(&self, samples: &[i16]) -> JumabekResult<Embedding> {
        self.embed_wav(wav::pcm_to_wav(samples)).await
    }

    pub async fn embed_wav(&self, audio: Vec<u8>) -> JumabekResult<Embedding> {
        let part = Part::bytes(audio)
            .file_name("speech.wav")
            .mime_str("audio/wav")
            .map_err(|e| JumabekError::InternalError(format!("bad audio part: {}", e)))?;

        let mut response = self
            .http
            .post(&self.url)
            .multipart(Form::new().part("file", part))
            .send()
            .await
            .map_err(|e| {
                JumabekError::InternalError(format!(
                    "speaker recognition at {} did not answer ({}). Start the fingerprint \
                     server, or change or remove [agent] speaker_url (removed, the built-in \
                     engine is used), or set speaker_provider = \"off\". \
                     The phrase counts as an unknown speaker and no audio went anywhere else",
                    self.url, e
                ))
            })?;

        let status = response.status();
        if status.is_redirection() {
            return Err(JumabekError::ConfigError(format!(
                "speaker recognition at {} answered with a redirect ({}); redirects are not \
                 followed so audio cannot be sent elsewhere. Set [agent] speaker_url to the \
                 final address",
                self.url, status
            )));
        }

        if response
            .content_length()
            .is_some_and(|n| n > self.max_bytes as u64)
        {
            return Err(self.too_large());
        }

        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| {
            JumabekError::InternalError(format!(
                "speaker recognition at {} broke off while answering: {}",
                self.url, e
            ))
        })? {
            if body.len() + chunk.len() > self.max_bytes {
                return Err(self.too_large());
            }
            body.extend_from_slice(&chunk);
        }

        parse_embedding(&self.url, status.as_u16(), &body)
    }

    fn too_large(&self) -> JumabekError {
        JumabekError::InternalError(format!(
            "speaker recognition at {} answered with more than {} bytes",
            self.url, self.max_bytes
        ))
    }
}

fn parse_embedding(url: &str, status: u16, body: &[u8]) -> JumabekResult<Embedding> {
    let text = String::from_utf8_lossy(body);
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
        JumabekError::InternalError(format!(
            "speaker recognition at {} returned non-JSON ({}): {} — {}",
            url,
            status,
            e,
            text.chars().take(200).collect::<String>()
        ))
    })?;

    if let Some(message) = value
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
    {
        return Err(JumabekError::InternalError(format!(
            "speaker recognition at {} failed ({}): {}",
            url, status, message
        )));
    }

    if !(200..300).contains(&status) {
        return Err(JumabekError::InternalError(format!(
            "speaker recognition at {} failed ({})",
            url, status
        )));
    }

    let model = value
        .get("model")
        .and_then(|m| m.as_str())
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .ok_or_else(|| {
            JumabekError::InternalError(format!(
                "speaker recognition at {} answered without a 'model'",
                url
            ))
        })?;

    let vector: Option<Vec<f32>> = value
        .get("embedding")
        .and_then(|e| e.as_array())
        .map(|items| {
            items
                .iter()
                .map(|v| v.as_f64().map(|f| f as f32))
                .collect::<Option<Vec<f32>>>()
        })
        .unwrap_or(None);

    match vector {
        Some(vector)
            if !vector.is_empty()
                && vector.iter().all(|v| v.is_finite())
                && vector.iter().any(|v| *v != 0.0) =>
        {
            Ok(Embedding {
                model: model.to_string(),
                vector,
            })
        }
        _ => Err(JumabekError::InternalError(format!(
            "speaker recognition at {} answered without a usable 'embedding'",
            url
        ))),
    }
}

pub fn read_wav(path: &std::path::Path) -> JumabekResult<Vec<u8>> {
    let bytes = std::fs::read(path)
        .map_err(|e| JumabekError::ConfigError(format!("cannot read {}: {}", path.display(), e)))?;
    check_wav(&bytes).map_err(|why| {
        JumabekError::ConfigError(format!(
            "{} cannot be used for a fingerprint: {} (it needs 16-bit mono PCM WAV)",
            path.display(),
            why
        ))
    })?;
    Ok(bytes)
}

fn length(vector: &[f32]) -> f32 {
    vector.iter().map(|v| v * v).sum::<f32>().sqrt()
}

pub fn normalised(vector: &[f32]) -> Vec<f32> {
    let norm = length(vector);
    if norm == 0.0 {
        return vector.to_vec();
    }
    vector.iter().map(|v| v / norm).collect()
}

pub fn cosine(a: &[f32], b: &[f32]) -> Option<f32> {
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    let (la, lb) = (length(a), length(b));
    if la == 0.0 || lb == 0.0 {
        return None;
    }
    Some(a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>() / (la * lb))
}

pub fn mean_fingerprint(samples: &[Embedding]) -> JumabekResult<Embedding> {
    let Some(first) = samples.first() else {
        return Err(JumabekError::ConfigError(
            "no phrase was recorded, so there is nothing to enrol".to_string(),
        ));
    };
    if samples
        .iter()
        .any(|e| e.model != first.model || e.vector.len() != first.vector.len())
    {
        return Err(JumabekError::InternalError(
            "the fingerprint server answered with different models or sizes for the phrases; \
             enrol again once it is stable"
                .to_string(),
        ));
    }

    let mut sum = vec![0.0f32; first.vector.len()];
    for sample in samples {
        for (total, value) in sum.iter_mut().zip(normalised(&sample.vector)) {
            *total += value;
        }
    }
    Ok(Embedding {
        model: first.model.clone(),
        vector: normalised(&sum),
    })
}

pub fn decide(prints: &[Print], probe: &Embedding, threshold: f32, margin: f32) -> Speaker {
    let mut scored: Vec<(&str, f32)> = prints
        .iter()
        .filter(|p| p.model == probe.model)
        .filter_map(|p| cosine(&p.vector, &probe.vector).map(|s| (p.name.as_str(), s)))
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));

    let Some(&(best_name, best)) = scored.first() else {
        return Speaker::unknown(0.0);
    };
    let runner_up = scored
        .iter()
        .find(|(name, _)| *name != best_name)
        .map(|(_, score)| *score);

    let clear = runner_up.is_none_or(|second| best - second >= margin);
    if best >= threshold && clear {
        Speaker {
            name: Some(best_name.to_string()),
            score: best,
        }
    } else {
        Speaker::unknown(best)
    }
}

fn outdated(prints: &[Print], model: &str) -> Vec<(String, String)> {
    let current: BTreeSet<&str> = prints
        .iter()
        .filter(|p| p.model == model)
        .map(|p| p.name.as_str())
        .collect();
    let mut stale: Vec<(String, String)> = prints
        .iter()
        .filter(|p| p.model != model && !current.contains(p.name.as_str()))
        .map(|p| (p.name.clone(), p.model.clone()))
        .collect();
    stale.sort();
    stale.dedup();
    stale
}

static HEARD: Mutex<Vec<(String, Speaker, Instant)>> = Mutex::new(Vec::new());

pub fn remember(text: &str, speaker: Speaker) {
    remember_at(text, speaker, Instant::now());
}

fn remember_at(text: &str, speaker: Speaker, at: Instant) {
    if let Ok(mut heard) = HEARD.lock() {
        if heard.len() >= PENDING_LIMIT {
            heard.remove(0);
        }
        heard.push((text.trim().to_string(), speaker, at));
    }
}

pub fn claim(text: &str) -> Option<Speaker> {
    claim_at(text, Instant::now())
}

pub fn discard(text: &str) {
    let _ = claim(text);
}

fn claim_at(text: &str, now: Instant) -> Option<Speaker> {
    let mut heard = HEARD.lock().ok()?;
    heard.retain(|(_, _, at)| now.saturating_duration_since(*at) <= HEARD_EXPIRES);
    let at = heard.iter().position(|(said, _, _)| said == text.trim())?;
    Some(heard.remove(at).1)
}

pub struct Outcome {
    pub speaker: Speaker,
    pub notes: Vec<String>,
}

struct Judged {
    speaker: Speaker,
    notes: Vec<String>,
}

type Loaded = Result<Arc<dyn Model>, String>;

pub enum Backend {
    Server(Client),
    BuiltIn(watch::Receiver<Option<Loaded>>),
}

impl Backend {
    pub fn open(source: &Source) -> JumabekResult<Backend> {
        match source {
            Source::Server(url) => Ok(Backend::Server(Client::new(url)?)),
            Source::BuiltIn(home) => {
                let home = home.clone();
                Ok(Backend::loading(move || builtin::load(&home)))
            }
        }
    }

    pub fn loading(
        load: impl FnOnce() -> JumabekResult<Arc<dyn Model>> + Send + 'static,
    ) -> Backend {
        let (done, loaded) = watch::channel(None);
        std::thread::spawn(move || {
            let outcome = load().map_err(|e| e.to_string());
            let _ = done.send(Some(outcome));
        });
        Backend::BuiltIn(loaded)
    }

    fn label(&self) -> String {
        match self {
            Backend::Server(client) => format!("speaker recognition at {}", client.url),
            Backend::BuiltIn(_) => "built-in speaker recognition".to_string(),
        }
    }

    fn failed_to_load(&self) -> Option<String> {
        match self {
            Backend::Server(_) => None,
            Backend::BuiltIn(loaded) => match loaded.borrow().as_ref() {
                Some(Err(why)) => Some(why.clone()),
                _ => None,
            },
        }
    }

    async fn model(loaded: &watch::Receiver<Option<Loaded>>) -> JumabekResult<Arc<dyn Model>> {
        let mut loaded = loaded.clone();
        let outcome = loaded
            .wait_for(Option::is_some)
            .await
            .map_err(|_| {
                JumabekError::InternalError(
                    "the built-in speaker model stopped while loading".to_string(),
                )
            })?
            .clone();
        match outcome {
            Some(Ok(model)) => Ok(model),
            Some(Err(why)) => Err(JumabekError::ConfigError(why)),
            None => Err(JumabekError::InternalError(
                "the built-in speaker model is not loaded".to_string(),
            )),
        }
    }

    pub async fn ready(&self) -> JumabekResult<()> {
        match self {
            Backend::Server(_) => Ok(()),
            Backend::BuiltIn(loaded) => Self::model(loaded).await.map(|_| ()),
        }
    }

    async fn run(
        loaded: &watch::Receiver<Option<Loaded>>,
        wave: Vec<f32>,
        rate: u32,
    ) -> JumabekResult<Embedding> {
        let model = Self::model(loaded).await?;
        tokio::task::spawn_blocking(move || model.embed(&wave, rate))
            .await
            .map_err(|_| {
                JumabekError::InternalError(
                    "built-in speaker recognition stopped unexpectedly".to_string(),
                )
            })?
    }

    pub async fn embed(&self, samples: &[i16]) -> JumabekResult<Embedding> {
        match self {
            Backend::Server(client) => client.embed(samples).await,
            Backend::BuiltIn(loaded) => {
                let wave = samples.iter().map(|&s| f32::from(s) / 32768.0).collect();
                Self::run(loaded, wave, SAMPLE_RATE).await
            }
        }
    }

    pub async fn embed_wav(&self, audio: Vec<u8>) -> JumabekResult<Embedding> {
        match self {
            Backend::Server(client) => client.embed_wav(audio).await,
            Backend::BuiltIn(loaded) => {
                let audio = builtin::audio::parse(&audio)
                    .map_err(|why| JumabekError::ConfigError(why.to_string()))?;
                Self::run(loaded, audio.samples, audio.rate).await
            }
        }
    }
}

pub struct Identifier {
    backend: Backend,
    book: Arc<Book>,
    threshold: f32,
    margin: f32,
    failure: Mutex<Option<String>>,
    told: Mutex<BTreeSet<String>>,
}

impl Identifier {
    pub fn new(settings: &Settings, book: Arc<Book>) -> JumabekResult<Arc<Self>> {
        Ok(Self::with(Backend::open(&settings.source)?, settings, book))
    }

    fn with(backend: Backend, settings: &Settings, book: Arc<Book>) -> Arc<Self> {
        Arc::new(Identifier {
            backend,
            book,
            threshold: settings.threshold,
            margin: settings.margin,
            failure: Mutex::new(None),
            told: Mutex::new(BTreeSet::new()),
        })
    }

    pub fn start(self: &Arc<Self>, samples: Vec<i16>) -> Pending {
        let me = Arc::clone(self);
        Pending {
            owner: Arc::clone(self),
            task: tokio::spawn(async move { me.judge(samples).await }),
        }
    }

    async fn judge(&self, samples: Vec<i16>) -> JumabekResult<Judged> {
        if let Some(why) = self.backend.failed_to_load() {
            return Err(JumabekError::ConfigError(why));
        }
        let prints = self.book.prints()?;
        if prints.is_empty() {
            return Ok(Judged {
                speaker: Speaker::unknown(0.0),
                notes: Vec::new(),
            });
        }
        let probe = self.backend.embed(&samples).await?;
        let notes = outdated(&prints, &probe.model)
            .into_iter()
            .map(|(name, old)| {
                format!(
                    "the fingerprint of {} was made by model {} and the model in use is now \
                     {}, so {} is not recognised until you enrol again: /voice enroll {}",
                    name, old, probe.model, name, name
                )
            })
            .collect();
        Ok(Judged {
            speaker: decide(&prints, &probe, self.threshold, self.margin),
            notes,
        })
    }

    fn fresh(&self, notes: Vec<String>) -> Vec<String> {
        let Ok(mut told) = self.told.lock() else {
            return notes;
        };
        notes
            .into_iter()
            .filter(|note| told.insert(note.clone()))
            .collect()
    }

    fn worked(&self) {
        if let Ok(mut failure) = self.failure.lock() {
            *failure = None;
        }
    }

    fn failed(&self, message: String) -> Outcome {
        let repeat = match self.failure.lock() {
            Ok(mut last) => {
                let same = last.as_deref() == Some(message.as_str());
                *last = Some(message.clone());
                same
            }
            Err(_) => false,
        };
        Outcome {
            speaker: Speaker::unknown(0.0),
            notes: if repeat { Vec::new() } else { vec![message] },
        }
    }
}

pub struct Pending {
    owner: Arc<Identifier>,
    task: tokio::task::JoinHandle<JumabekResult<Judged>>,
}

impl Pending {
    pub async fn settle(mut self, wait: Duration) -> Outcome {
        let owner = Arc::clone(&self.owner);
        match tokio::time::timeout(wait, &mut self.task).await {
            Ok(Ok(Ok(judged))) => {
                owner.worked();
                Outcome {
                    speaker: judged.speaker,
                    notes: owner.fresh(judged.notes),
                }
            }
            Ok(Ok(Err(e))) => owner.failed(e.to_string()),
            Ok(Err(_)) => owner.failed(format!("{} stopped unexpectedly", owner.backend.label())),
            Err(_) => owner.failed(format!(
                "{} was still working {} s after the text was ready; the phrase counts as an \
                 unknown speaker",
                owner.backend.label(),
                wait.as_secs_f32()
            )),
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::voice::local_tts::support::{Reply, Seen, stub};
    use crate::voice::speakers::scratch::Dir;

    fn print(name: &str, model: &str, vector: &[f32]) -> Print {
        Print {
            name: name.to_string(),
            model: model.to_string(),
            vector: vector.to_vec(),
        }
    }

    fn probe(model: &str, vector: &[f32]) -> Embedding {
        Embedding {
            model: model.to_string(),
            vector: vector.to_vec(),
        }
    }

    fn answer(model: &str, vector: &[f32]) -> Reply {
        Reply {
            delay_ms: 0,
            status: "200 OK",
            headers: "content-type: application/json\r\n",
            body: serde_json::json!({"model": model, "embedding": vector})
                .to_string()
                .into_bytes(),
        }
    }

    fn text_reply(status: &'static str, headers: &'static str, body: &str) -> Reply {
        Reply {
            delay_ms: 0,
            status,
            headers,
            body: body.as_bytes().to_vec(),
        }
    }

    fn own_voice() -> Vec<f32> {
        vec![1.0, 0.0, 0.0]
    }

    fn book_with_aibar(dir: &Dir) -> Arc<Book> {
        let book = Book::open(&dir.path().join("jumabek.db")).unwrap();
        book.enroll("Айбар", "m1", &own_voice()).unwrap();
        Arc::new(book)
    }

    fn settings(url: &str) -> Settings {
        Settings {
            source: Source::Server(url.to_string()),
            threshold: 0.5,
            margin: 0.05,
        }
    }

    struct Fixed(Vec<f32>);

    impl Model for Fixed {
        fn embed(&self, _: &[f32], _: u32) -> JumabekResult<Embedding> {
            Ok(probe("m1", &self.0))
        }
    }

    fn built_in_home() -> Source {
        Source::BuiltIn(crate::configs::jumabek_dir().unwrap())
    }

    #[tokio::test]
    async fn without_a_speaker_url_the_voice_is_judged_inside_jumabek_with_no_request() {
        let dir = Dir::new();
        let (_url, seen) = stub(|_| answer("m1", &[0.0, 1.0, 0.0])).await;
        let found = Settings::from_config("local", None, None, None)
            .unwrap()
            .unwrap();
        assert_eq!(found.source, built_in_home());
        let backend = Backend::loading(|| Ok(Arc::new(Fixed(own_voice())) as Arc<dyn Model>));
        backend.ready().await.unwrap();
        let identifier = Identifier::with(backend, &found, book_with_aibar(&dir));

        let outcome = identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;

        assert_eq!(outcome.speaker.name.as_deref(), Some("Айбар"));
        assert_eq!(requests(&seen), 0);
    }

    #[tokio::test]
    async fn with_a_speaker_url_the_server_is_asked() {
        let dir = Dir::new();
        let (url, seen) = stub(|_| answer("m1", &[1.0, 0.0, 0.0])).await;
        let found = Settings::from_config("local", Some(&url), None, None)
            .unwrap()
            .unwrap();
        let identifier = Identifier::new(&found, book_with_aibar(&dir)).unwrap();

        identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;

        assert_eq!(requests(&seen), 1);
    }

    #[tokio::test]
    async fn a_missing_model_gives_one_note_naming_the_command_and_an_unknown_speaker() {
        let dir = Dir::new();
        let home = Dir::new();
        let found = Settings {
            source: Source::BuiltIn(home.path().to_path_buf()),
            ..settings("")
        };
        let identifier = Identifier::new(&found, book_with_aibar(&dir)).unwrap();

        let first = identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;
        let second = identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;

        assert_eq!(first.speaker.name, None);
        assert_eq!(second.speaker.name, None);
        assert_eq!(first.notes.len(), 1);
        assert!(
            first.notes[0].contains("jumabek voice setup speaker"),
            "{:?}",
            first.notes
        );
        assert!(second.notes.is_empty(), "{:?}", second.notes);
    }

    #[tokio::test]
    async fn a_model_still_loading_holds_the_text_no_longer_than_a_second() {
        let dir = Dir::new();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let started = Instant::now();
        let backend = Backend::loading(move || {
            let _ = held.recv_timeout(Duration::from_secs(10));
            Ok(Arc::new(Fixed(own_voice())) as Arc<dyn Model>)
        });
        let identifier = Identifier::with(backend, &settings(""), book_with_aibar(&dir));

        let outcome = identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;
        let took = started.elapsed();
        drop(release);

        assert_eq!(outcome.speaker.name, None);
        assert!(took < Duration::from_secs(3), "{took:?}");
    }

    fn dead_url() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/v1/audio/embeddings",
            listener.local_addr().unwrap()
        );
        drop(listener);
        url
    }

    fn requests(seen: &Seen) -> usize {
        seen.lock().unwrap().len()
    }

    #[test]
    fn a_voice_above_the_threshold_is_named() {
        let prints = [print("Айбар", "m1", &[1.0, 0.0])];
        let heard = decide(&prints, &probe("m1", &[0.9, 0.1]), 0.5, 0.05);
        assert_eq!(heard.name.as_deref(), Some("Айбар"));
        assert!(heard.score > 0.9);
    }

    #[test]
    fn a_voice_below_the_threshold_is_unknown() {
        let prints = [print("Айбар", "m1", &[1.0, 0.0])];
        let heard = decide(&prints, &probe("m1", &[0.3, 1.0]), 0.5, 0.05);
        assert_eq!(heard.name, None);
        assert!(heard.score < 0.5);
    }

    #[test]
    fn a_voice_between_two_people_is_unknown_when_the_margin_is_small() {
        let prints = [
            print("Айбар", "m1", &[1.0, 0.0]),
            print("Дана", "m1", &[0.8, 0.6]),
        ];
        let heard = decide(&prints, &probe("m1", &[0.9, 0.3]), 0.5, 0.05);
        assert_eq!(heard.name, None);
    }

    #[test]
    fn a_voice_clearly_closer_to_one_of_two_people_is_named() {
        let prints = [
            print("Айбар", "m1", &[1.0, 0.0]),
            print("Дана", "m1", &[0.0, 1.0]),
        ];
        let heard = decide(&prints, &probe("m1", &[1.0, 0.1]), 0.5, 0.05);
        assert_eq!(heard.name.as_deref(), Some("Айбар"));
    }

    #[test]
    fn a_fingerprint_of_another_model_is_never_compared() {
        let prints = [print("Айбар", "old", &[1.0, 0.0])];
        let heard = decide(&prints, &probe("new", &[1.0, 0.0]), 0.5, 0.05);
        assert_eq!(heard, Speaker::unknown(0.0));
    }

    #[test]
    fn a_person_enrolled_with_an_old_model_is_listed_as_outdated() {
        let prints = [
            print("Айбар", "old", &[1.0]),
            print("Дана", "new", &[1.0]),
            print("Дана", "old", &[1.0]),
        ];
        assert_eq!(
            outdated(&prints, "new"),
            vec![("Айбар".to_string(), "old".to_string())]
        );
    }

    #[test]
    fn vectors_of_different_lengths_are_not_comparable() {
        assert_eq!(cosine(&[1.0, 0.0], &[1.0, 0.0, 0.0]), None);
    }

    #[test]
    fn the_fingerprint_of_a_person_is_the_normalised_mean_of_the_phrases() {
        let phrases = [probe("m1", &[2.0, 0.0]), probe("m1", &[0.0, 5.0])];
        let mean = mean_fingerprint(&phrases).unwrap();
        let expected = 0.5f32.sqrt();
        assert!((mean.vector[0] - expected).abs() < 1e-6, "{:?}", mean);
        assert!((mean.vector[1] - expected).abs() < 1e-6, "{:?}", mean);
        assert!((length(&mean.vector) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_raw_unnormalised_server_vector_still_scores_within_minus_one_and_one_and_matches() {
        let phrases = [
            probe("m1", &[30.0, 4.0, 0.0]),
            probe("m1", &[50.0, -3.0, 2.0]),
        ];
        let enrolled = mean_fingerprint(&phrases).unwrap();
        assert!((length(&enrolled.vector) - 1.0).abs() < 1e-6);
        let prints = [Print {
            name: "Айбар".to_string(),
            model: "m1".to_string(),
            vector: enrolled.vector,
        }];
        let raw = probe("m1", &[400.0, 20.0, 10.0]);

        let score = cosine(&prints[0].vector, &raw.vector).unwrap();
        let heard = decide(&prints, &raw, DEFAULT_THRESHOLD, DEFAULT_MARGIN);

        assert!((-1.0..=1.0).contains(&score), "{score}");
        assert_eq!(heard.name.as_deref(), Some("Айбар"));
    }

    #[test]
    fn phrases_answered_by_different_models_are_not_averaged() {
        let phrases = [probe("m1", &[1.0, 0.0]), probe("m2", &[1.0, 0.0])];
        assert!(mean_fingerprint(&phrases).is_err());
    }

    #[test]
    fn the_hint_says_it_is_unconfirmed_and_names_the_speaker_or_none() {
        let named = Speaker {
            name: Some("Айбар".to_string()),
            score: 0.824,
        }
        .hint();
        assert!(named.starts_with("speaker: Айбар (0.82)"), "{named}");
        assert!(named.contains("unconfirmed"), "{named}");
        let unknown = Speaker::unknown(0.2).hint();
        assert!(unknown.starts_with("speaker: unknown"), "{unknown}");
        assert!(unknown.contains("unconfirmed"), "{unknown}");
    }

    #[test]
    fn a_heard_phrase_hands_its_speaker_over_once() {
        let said = "уникальная фраза для проверки передачи";
        remember(said, Speaker::unknown(0.1));

        assert_eq!(claim(&format!(" {} ", said)), Some(Speaker::unknown(0.1)));
        assert_eq!(claim(said), None);
    }

    #[test]
    fn a_phrase_heard_long_ago_is_not_claimed() {
        let said = "фраза давно забытая";
        let then = Instant::now();
        remember_at(said, Speaker::unknown(0.1), then);

        assert_eq!(claim_at(said, then + HEARD_EXPIRES * 2), None);
    }

    #[test]
    fn a_phrase_used_as_an_answer_to_a_question_is_never_claimed_by_a_later_request() {
        let said = "да, конечно, разрешаю";
        remember(said, Speaker::unknown(0.1));

        crate::voice::speaker::discard(said);

        assert_eq!(claim(said), None);
    }

    #[test]
    fn a_typed_request_claims_no_speaker() {
        remember("сказано голосом", Speaker::unknown(0.1));
        assert_eq!(claim("набрано руками"), None);
        assert!(claim("сказано голосом").is_some());
    }

    #[test]
    fn without_a_provider_there_is_no_fingerprinting() {
        assert_eq!(
            Settings::from_config("off", None, None, None).unwrap(),
            None
        );
        let agent: crate::configs::AgentSection = toml::from_str("mode = \"auto\"\n").unwrap();
        assert_eq!(agent.speaker_provider, "off");
        assert_eq!(agent.speaker_url, None);
        assert_eq!(agent.speaker_threshold, None);
        assert_eq!(agent.speaker_margin, None);
    }

    #[test]
    fn the_local_provider_takes_its_defaults() {
        let found = Settings::from_config("Local", None, None, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            found,
            Settings {
                source: built_in_home(),
                threshold: DEFAULT_THRESHOLD,
                margin: DEFAULT_MARGIN
            }
        );
    }

    #[test]
    fn the_local_provider_uses_the_configured_values() {
        let found =
            Settings::from_config("local", Some(" http://10.0.0.5:9/x "), Some(0.7), Some(0.1))
                .unwrap()
                .unwrap();
        assert_eq!(
            found,
            Settings {
                source: Source::Server("http://10.0.0.5:9/x".to_string()),
                threshold: 0.7,
                margin: 0.1
            }
        );
    }

    #[test]
    fn an_unknown_provider_an_odd_address_or_a_threshold_out_of_range_is_refused() {
        let err = Settings::from_config("cloud", None, None, None)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("cloud") && err.contains("speaker_provider"),
            "{err}"
        );
        let err = Settings::from_config("local", Some("ftp://h/x"), None, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("http://"), "{err}");
        let err = Settings::from_config("local", Some("not a url"), None, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("speaker_url"), "{err}");
        let err = Settings::from_config("local", None, Some(1.5), None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("speaker_threshold"), "{err}");
    }

    #[tokio::test]
    async fn the_client_posts_the_wav_as_the_file_field_without_credentials() {
        let (url, seen) = stub(|_| answer("m1", &[0.5, 0.5])).await;
        let client = Client::new(&url).unwrap();

        let got = client.embed(&[100i16; 1600]).await.unwrap();

        assert_eq!(got, probe("m1", &[0.5, 0.5]));
        let request = seen.lock().unwrap()[0].clone();
        let head = request.split("\r\n\r\n").next().unwrap().to_lowercase();
        assert!(head.starts_with("post "), "{head}");
        assert!(!head.contains("authorization"), "{head}");
        assert!(head.contains("multipart/form-data"), "{head}");
        assert!(request.contains("name=\"file\""), "no file field");
    }

    #[tokio::test]
    async fn a_server_error_is_reported_with_its_message_and_address() {
        let (url, _) = stub(|_| {
            text_reply(
                "500 Internal Server Error",
                "content-type: application/json\r\n",
                r#"{"error":{"message":"model is loading"}}"#,
            )
        })
        .await;

        let err = Client::new(&url)
            .unwrap()
            .embed(&[0i16; 1600])
            .await
            .unwrap_err()
            .to_string();

        assert!(
            err.contains("model is loading") && err.contains(&url),
            "{err}"
        );
    }

    #[tokio::test]
    async fn an_answer_without_an_embedding_is_refused() {
        let (url, _) = stub(|_| {
            text_reply(
                "200 OK",
                "content-type: application/json\r\n",
                r#"{"model":"m1"}"#,
            )
        })
        .await;

        let err = Client::new(&url)
            .unwrap()
            .embed(&[0i16; 1600])
            .await
            .unwrap_err()
            .to_string();

        assert!(err.contains("embedding"), "{err}");
    }

    #[tokio::test]
    async fn an_answer_without_a_model_is_refused_because_it_could_not_be_compared() {
        let (url, _) = stub(|_| {
            text_reply(
                "200 OK",
                "content-type: application/json\r\n",
                r#"{"embedding":[1.0]}"#,
            )
        })
        .await;

        let err = Client::new(&url)
            .unwrap()
            .embed(&[0i16; 1600])
            .await
            .unwrap_err()
            .to_string();

        assert!(err.contains("model"), "{err}");
    }

    #[tokio::test]
    async fn a_server_that_redirects_is_an_error_and_is_not_followed() {
        let (url, seen) = stub(|_| {
            text_reply(
                "302 Found",
                "location: http://127.0.0.1:1/elsewhere\r\n",
                "{}",
            )
        })
        .await;

        let err = Client::new(&url)
            .unwrap()
            .embed(&[0i16; 1600])
            .await
            .unwrap_err()
            .to_string();

        assert!(err.contains("redirect") && err.contains(&url), "{err}");
        assert_eq!(requests(&seen), 1);
    }

    #[tokio::test]
    async fn an_answer_declared_larger_than_the_cap_is_refused() {
        let (url, _) = stub(|_| answer("m1", &[0.5; 64])).await;
        let client = Client::new(&url).unwrap().with_limit(100);

        let err = client.embed(&[0i16; 1600]).await.unwrap_err().to_string();

        assert!(err.contains("more than 100 bytes"), "{err}");
    }

    #[tokio::test]
    async fn an_answer_streamed_past_the_cap_without_a_length_is_refused() {
        let (url, _) = stub(|_| Reply {
            headers: "content-type: application/json\r\ntransfer-encoding: chunked\r\n",
            ..answer("m1", &[0.5; 256])
        })
        .await;
        let client = Client::new(&url).unwrap().with_limit(100);

        let err = client.embed(&[0i16; 1600]).await.unwrap_err().to_string();

        assert!(err.contains("more than 100 bytes"), "{err}");
    }

    #[tokio::test]
    #[ignore = "run by the proxy test in a child process"]
    async fn child_request_with_a_dead_proxy_in_the_environment() {
        let (url, _) = stub(|_| answer("m1", &[1.0])).await;
        let got = Client::new(&url)
            .unwrap()
            .embed(&[0i16; 1600])
            .await
            .unwrap();
        assert_eq!(got.model, "m1");
    }

    #[test]
    fn the_client_ignores_proxy_settings_in_the_environment() {
        let exe = std::env::current_exe().unwrap();
        let output = std::process::Command::new(exe)
            .args([
                "--exact",
                "voice::speaker::tests::child_request_with_a_dead_proxy_in_the_environment",
                "--ignored",
            ])
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .env("http_proxy", "http://127.0.0.1:1")
            .env("ALL_PROXY", "http://127.0.0.1:1")
            .env("all_proxy", "http://127.0.0.1:1")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout).to_string();

        assert!(output.status.success(), "{said}");
        assert!(said.contains("1 passed"), "the child did not run: {said}");
    }

    #[tokio::test]
    async fn the_owner_voice_above_the_threshold_gets_its_name() {
        let dir = Dir::new();
        let (url, _) = stub(|_| answer("m1", &[0.95, 0.1, 0.0])).await;
        let identifier = Identifier::new(&settings(&url), book_with_aibar(&dir)).unwrap();

        let outcome = identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;

        assert_eq!(outcome.speaker.name.as_deref(), Some("Айбар"));
        assert!(outcome.notes.is_empty());
    }

    #[tokio::test]
    async fn a_stranger_below_the_threshold_is_unknown() {
        let dir = Dir::new();
        let (url, _) = stub(|_| answer("m1", &[0.1, 1.0, 0.0])).await;
        let identifier = Identifier::new(&settings(&url), book_with_aibar(&dir)).unwrap();

        let outcome = identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;

        assert_eq!(outcome.speaker.name, None);
    }

    #[tokio::test]
    async fn a_server_that_is_down_gives_an_unknown_speaker_and_one_note_with_its_address() {
        let dir = Dir::new();
        let url = dead_url();
        let identifier = Identifier::new(&settings(&url), book_with_aibar(&dir)).unwrap();

        let first = identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;
        let second = identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;

        assert_eq!(first.speaker.name, None);
        assert_eq!(first.notes.len(), 1);
        assert!(first.notes[0].contains(&url), "{:?}", first.notes);
        assert_eq!(second.speaker.name, None);
        assert!(second.notes.is_empty(), "{:?}", second.notes);
    }

    #[tokio::test]
    async fn a_server_that_does_not_answer_in_time_gives_an_unknown_speaker_and_a_note() {
        let dir = Dir::new();
        let (url, _) = stub(|_| Reply {
            delay_ms: 5_000,
            ..answer("m1", &[1.0, 0.0, 0.0])
        })
        .await;
        let identifier = Identifier::new(&settings(&url), book_with_aibar(&dir)).unwrap();
        let started = std::time::Instant::now();

        let outcome = identifier
            .start(vec![100; 1600])
            .settle(Duration::from_millis(150))
            .await;

        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(outcome.speaker.name, None);
        assert_eq!(outcome.notes.len(), 1);
        assert!(outcome.notes[0].contains(&url), "{:?}", outcome.notes);
    }

    #[tokio::test]
    async fn the_failure_is_told_again_after_the_server_has_worked() {
        let dir = Dir::new();
        let identifier = Identifier::new(&settings(&dead_url()), book_with_aibar(&dir)).unwrap();
        let down = identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;
        identifier.worked();
        let down_again = identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;

        assert_eq!(down.notes.len(), 1);
        assert_eq!(down_again.notes.len(), 1);
    }

    #[tokio::test]
    async fn a_fingerprint_of_another_model_is_not_compared_and_the_user_is_told_once() {
        let dir = Dir::new();
        let (url, _) = stub(|_| answer("m2", &[1.0, 0.0, 0.0])).await;
        let identifier = Identifier::new(&settings(&url), book_with_aibar(&dir)).unwrap();

        let first = identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;
        let second = identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;

        assert_eq!(first.speaker.name, None);
        assert_eq!(first.notes.len(), 1);
        assert!(
            first.notes[0].contains("/voice enroll Айбар"),
            "{:?}",
            first.notes
        );
        assert!(second.notes.is_empty());
    }

    #[tokio::test]
    async fn with_nobody_enrolled_the_server_is_not_asked() {
        let dir = Dir::new();
        let (url, seen) = stub(|_| answer("m1", &[1.0, 0.0, 0.0])).await;
        let book = Arc::new(Book::open(&dir.path().join("jumabek.db")).unwrap());
        let identifier = Identifier::new(&settings(&url), book).unwrap();

        let outcome = identifier
            .start(vec![100; 1600])
            .settle(WAIT_AFTER_TEXT)
            .await;

        assert_eq!(outcome.speaker.name, None);
        assert_eq!(requests(&seen), 0);
    }

    #[tokio::test]
    async fn listening_leaves_no_file_behind_except_the_database() {
        let dir = Dir::new();
        let (url, _) = stub(|_| answer("m1", &[1.0, 0.0, 0.0])).await;
        let identifier = Identifier::new(&settings(&url), book_with_aibar(&dir)).unwrap();
        let before: BTreeSet<String> = files_in(dir.path());

        identifier
            .start(vec![100; 16_000])
            .settle(WAIT_AFTER_TEXT)
            .await;

        assert_eq!(files_in(dir.path()), before);
        let audio_free = before.iter().all(|name| name.starts_with("jumabek.db"));
        assert!(audio_free, "{before:?}");
    }

    fn files_in(path: &std::path::Path) -> BTreeSet<String> {
        std::fs::read_dir(path)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect()
    }

    #[tokio::test]
    #[ignore = "needs a fingerprint server, JUMABEK_LIVE_URL, JUMABEK_LIVE_DB and JUMABEK_LIVE_WAVS (';' separated)"]
    async fn live_server_identifies_the_given_wavs() {
        let db = std::env::var("JUMABEK_LIVE_DB").expect("JUMABEK_LIVE_DB");
        let wavs = std::env::var("JUMABEK_LIVE_WAVS").expect("JUMABEK_LIVE_WAVS");
        let url = std::env::var("JUMABEK_LIVE_URL").expect("JUMABEK_LIVE_URL");
        let book = Book::open(std::path::Path::new(&db)).unwrap();
        let prints = book.prints().unwrap();
        let client = Client::new(&url).unwrap();

        for path in wavs.split(';').filter(|p| !p.is_empty()) {
            let audio = read_wav(std::path::Path::new(path)).unwrap();
            let probe = client.embed_wav(audio).await.unwrap();
            let heard = decide(&prints, &probe, DEFAULT_THRESHOLD, DEFAULT_MARGIN);
            println!("LIVE {} -> {:?}", path, heard);
        }
    }

    #[test]
    fn a_wav_file_that_is_not_mono_pcm16_is_refused_before_it_is_sent() {
        let dir = Dir::new();
        let good = dir.path().join("good.wav");
        let bad = dir.path().join("bad.wav");
        std::fs::write(&good, wav::pcm_to_wav(&[1, 2, 3])).unwrap();
        std::fs::write(&bad, b"not audio at all").unwrap();

        assert!(read_wav(&good).is_ok());
        let err = read_wav(&bad).unwrap_err().to_string();
        assert!(err.contains("bad.wav"), "{err}");
    }
}
