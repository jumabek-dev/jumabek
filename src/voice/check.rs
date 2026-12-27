use std::path::PathBuf;
use std::time::Duration;

use tokio::process::Child;
use tokio::time::Instant;

use crate::configs::VoiceServer;
use crate::diag::ServerLog;
use crate::skill_layer::process_group::ProcessGroup;
use crate::voice::configure::{Part, any_port};
use crate::voice::local_tts::Synth;
use crate::voice::sentences::Lang;
use crate::voice::servers::{self, Address};
use crate::voice::stt::{Provider, Stt};
use crate::voice::vad;

const READY: Duration = Duration::from_secs(300);
const POLL: Duration = Duration::from_millis(500);
const SENTENCES: [(Lang, &str); 2] = [
    (
        Lang::Ru,
        "Сегодня хорошая погода, давайте пойдем гулять в парк.",
    ),
    (
        Lang::En,
        "The weather is nice today, let us go for a walk in the park.",
    ),
];

#[derive(Debug, Clone, Default)]
pub struct Servers {
    pub stt: Option<VoiceServer>,
    pub tts: Option<VoiceServer>,
}

#[async_trait::async_trait]
pub trait Checker: Send + Sync {
    async fn check(&self, servers: &Servers) -> Result<Vec<String>, String>;
}

pub struct Live {
    pub logs: PathBuf,
}

struct Running {
    url: String,
    log: ServerLog,
    child: Child,
    group: ProcessGroup,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.group.kill_all();
    }
}

fn on_port(server: &VoiceServer, port: u16) -> VoiceServer {
    let mut server = server.clone();
    if let Some(at) = server.args.iter().position(|arg| arg == "--port")
        && let Some(value) = server.args.get_mut(at + 1)
    {
        *value = port.to_string();
    }
    server
}

impl Live {
    async fn start(&self, part: Part, server: &VoiceServer) -> Result<Running, String> {
        let log = ServerLog::open_in(
            Some(self.logs.clone()),
            &format!("voice_server_{}", part.key()),
        );
        let failed = |why: String| format!("the {} server {why} · log {}", part.key(), log.shown());
        let port = any_port().ok_or_else(|| failed("has no free port".to_string()))?;
        let server = on_port(server, port);
        let (child, group) = servers::launch_once(&server, &log)
            .map_err(|e| failed(format!("could not be started ({e})")))?;
        let url = part.url_of(&server, port);
        let mut running = Running {
            url: url.clone(),
            log: log.clone(),
            child,
            group,
        };
        let address = Address::of(&url).ok_or_else(|| failed("has no address".to_string()))?;
        let deadline = Instant::now() + READY;
        loop {
            if let Ok(Some(status)) = running.child.try_wait() {
                tokio::time::sleep(POLL).await;
                return Err(failed(format!("stopped at once ({status})")));
            }
            if address.answers().await {
                break;
            }
            if Instant::now() >= deadline {
                return Err(failed("did not answer in time".to_string()));
            }
            tokio::time::sleep(POLL).await;
        }
        Ok(running)
    }
}

async fn recognise(running: &Running, lang: Lang, samples: &[i16]) -> Result<String, String> {
    let failed = |why: String| format!("recognition failed: {why} · log {}", running.log.shown());
    let stt = Stt::new(
        Provider::Local {
            url: running.url.clone(),
        },
        Some(lang.code().to_string()),
    )
    .map_err(|e| failed(e.to_string()))?;
    stt.transcribe(samples)
        .await
        .map_err(|e| failed(e.to_string()))
}

pub fn samples_of(audio: &[u8]) -> Result<Vec<i16>, String> {
    let bad = || "the speech server answered with audio that cannot be read".to_string();
    let mut rest = audio.get(12..).ok_or_else(bad)?;
    let mut rate = None;
    while rest.len() >= 8 {
        let size = u32::from_le_bytes(rest[4..8].try_into().map_err(|_| bad())?) as usize;
        let body = &rest[8..rest.len().min(8 + size)];
        if &rest[..4] == b"fmt " {
            let field = body.get(4..8).ok_or_else(bad)?;
            rate = Some(u32::from_le_bytes(field.try_into().map_err(|_| bad())?));
        } else if &rest[..4] == b"data" {
            let samples: Vec<i16> = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| i16::from_le_bytes(*pair))
                .collect();
            return Ok(resample(&samples, rate.ok_or_else(bad)?, vad::SAMPLE_RATE));
        }
        rest = rest.get(8 + size + size % 2..).unwrap_or_default();
    }
    Err(bad())
}

fn resample(samples: &[i16], from: u32, to: u32) -> Vec<i16> {
    if from == 0 || samples.is_empty() {
        return Vec::new();
    }
    let length = (samples.len() as u64 * to as u64 / from as u64) as usize;
    (0..length)
        .map(|at| {
            let position = at as f64 * from as f64 / to as f64;
            let low = position as usize;
            let high = (low + 1).min(samples.len() - 1);
            let part = position - low as f64;
            (samples[low] as f64 * (1.0 - part) + samples[high] as f64 * part) as i16
        })
        .collect()
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() > 2)
        .map(str::to_string)
        .collect()
}

pub fn heard_the_sentence(said: &str, heard: &str) -> bool {
    let heard = words(heard);
    let said = words(said);
    let found = said.iter().filter(|word| heard.contains(word)).count();
    !said.is_empty() && found * 2 >= said.len()
}

#[cfg(unix)]
async fn interrupted() {
    use tokio::signal::unix::{SignalKind, signal};

    async fn arrival(kind: SignalKind) {
        match signal(kind) {
            Ok(mut arriving) => {
                arriving.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    }

    tokio::select! {
        _ = arrival(SignalKind::interrupt()) => {}
        _ = arrival(SignalKind::terminate()) => {}
        _ = arrival(SignalKind::hangup()) => {}
    }
}

#[cfg(not(unix))]
async fn interrupted() {
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn unless<T>(
    stop: impl std::future::Future<Output = ()>,
    work: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::select! {
        biased;
        _ = stop => Err("interrupted: the servers started for the trial were stopped".to_string()),
        done = work => done,
    }
}

#[async_trait::async_trait]
impl Checker for Live {
    async fn check(&self, servers: &Servers) -> Result<Vec<String>, String> {
        unless(interrupted(), self.trial(servers)).await
    }
}

impl Live {
    async fn trial(&self, servers: &Servers) -> Result<Vec<String>, String> {
        let tts = match &servers.tts {
            Some(server) => Some(self.start(Part::Tts, server).await?),
            None => None,
        };
        let stt = match &servers.stt {
            Some(server) => Some(self.start(Part::Stt, server).await?),
            None => None,
        };
        let mut said = Vec::new();

        let Some(tts) = tts else {
            if let Some(stt) = &stt {
                let silence = vec![0i16; vad::SAMPLE_RATE as usize];
                recognise(stt, Lang::En, &silence).await?;
                said.push(
                    "recognition answered a test request (one second of silence)".to_string(),
                );
            }
            return Ok(said);
        };
        let failed = |why: String| format!("speech output failed: {why} · log {}", tts.log.shown());
        let synth =
            Synth::new(tts.url.clone(), Default::default()).map_err(|e| failed(e.to_string()))?;
        for (lang, sentence) in SENTENCES {
            let audio = synth
                .synthesise(sentence, lang)
                .await
                .map_err(|e| failed(e.to_string()))?;
            said.push(format!(
                "speech output ({}): {} bytes of audio for \"{sentence}\"",
                lang.code(),
                audio.len()
            ));
            if let Some(stt) = &stt {
                let samples = samples_of(&audio).map_err(failed)?;
                let heard = recognise(stt, lang, &samples).await?;
                if !heard_the_sentence(sentence, &heard) {
                    return Err(format!(
                        "recognition ({}) heard \"{heard}\" instead of \"{sentence}\" · log {}",
                        lang.code(),
                        stt.log.shown()
                    ));
                }
                said.push(format!(
                    "recognition ({}) heard: \"{}\"",
                    lang.code(),
                    heard.trim()
                ));
            }
        }
        Ok(said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::wav;

    const SAID: &str = "Сегодня хорошая погода, давайте пойдем гулять в парк.";

    #[test]
    fn a_sentence_heard_with_one_wrong_word_passes() {
        assert!(heard_the_sentence(
            SAID,
            "сегодня хорошая погода давайте пойдем гулять в пак"
        ));
    }

    #[test]
    fn a_single_matching_word_is_not_enough() {
        assert!(!heard_the_sentence(SAID, "Сегодня было холодно."));
    }

    #[test]
    fn short_words_are_counted_in_characters_and_ignored() {
        assert!(!heard_the_sentence(
            "он да мы в парк сегодня вечером",
            "он да мы"
        ));
    }

    struct Flag(std::sync::Arc<std::sync::atomic::AtomicBool>);

    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn an_interrupted_trial_drops_what_it_started() {
        let dropped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let guard = Flag(std::sync::Arc::clone(&dropped));
        let work = async move {
            let _guard = guard;
            std::future::pending::<Result<(), String>>().await
        };

        let done = unless(tokio::time::sleep(Duration::from_millis(20)), work).await;

        assert!(done.is_err() && dropped.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn synthesized_audio_is_brought_down_to_the_recognition_rate() {
        let mut audio = wav::pcm_to_wav(&[100i16; 3200]);
        audio[24..28].copy_from_slice(&(vad::SAMPLE_RATE * 2).to_le_bytes());

        assert_eq!(samples_of(&audio).unwrap(), vec![100i16; 1600]);
    }
}
