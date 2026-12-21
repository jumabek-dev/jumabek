use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use tokio::process::Command;

use crate::error::{JumabekError, JumabekResult};
use crate::voice::latin;
use crate::voice::local_tts::{self, Ffplay, LOCAL_ENDPOINT, Player, Synth};
use crate::voice::numbers;
use crate::voice::sentences::{self, Lang};
use crate::voice::state::VoiceGate;

#[derive(Debug, Clone, PartialEq)]
pub enum Provider {
    System {
        voice_name: Option<String>,
    },
    Local {
        url: String,
        voices: BTreeMap<String, String>,
        language: Lang,
    },
}

impl Provider {
    pub fn from_config(
        name: &str,
        url: Option<&str>,
        voices: &BTreeMap<String, String>,
        voice_name: Option<&str>,
        language: &str,
    ) -> JumabekResult<Self> {
        match name.trim().to_lowercase().as_str() {
            "system" => Ok(Provider::System {
                voice_name: voice_name.map(str::to_string),
            }),
            "local" => {
                let url = url.map(str::trim).filter(|u| !u.is_empty());
                let url = url.unwrap_or(LOCAL_ENDPOINT);
                let parsed = reqwest::Url::parse(url).map_err(|e| {
                    JumabekError::ConfigError(format!(
                        "[agent] tts_url '{}' is not a valid address: {}",
                        url, e
                    ))
                })?;
                if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
                    return Err(JumabekError::ConfigError(format!(
                        "[agent] tts_url '{}' must be an http:// or https:// address",
                        url
                    )));
                }

                let mut checked = BTreeMap::new();
                for (code, voice) in voices {
                    let Some(lang) = Lang::parse(code) else {
                        return Err(JumabekError::ConfigError(format!(
                            "[agent] tts_voices has '{}', which is not a language; use kk, ru or en",
                            code
                        )));
                    };
                    if !voice.trim().is_empty() {
                        checked.insert(lang.code().to_string(), voice.trim().to_string());
                    }
                }

                Ok(Provider::Local {
                    url: url.to_string(),
                    voices: checked,
                    language: Lang::parse(language).unwrap_or(Lang::Ru),
                })
            }
            other => Err(JumabekError::ConfigError(format!(
                "[agent] tts_provider '{}' is not known; use \"system\" or \"local\"",
                other
            ))),
        }
    }
}

enum Engine {
    System {
        voice_name: Option<String>,
    },
    Local {
        synth: Synth,
        player: Arc<dyn Player>,
        language: Lang,
        last_failure: Mutex<Option<String>>,
    },
}

struct SpeakingGuard<'a>(&'a VoiceGate);

impl Drop for SpeakingGuard<'_> {
    fn drop(&mut self) {
        self.0.finish_speaking();
    }
}

pub struct Tts {
    gate: VoiceGate,
    engine: Engine,
}

impl Tts {
    pub fn new(gate: VoiceGate, provider: Provider) -> JumabekResult<Self> {
        Self::with_player(gate, provider, Arc::new(Ffplay))
    }

    pub fn with_player(
        gate: VoiceGate,
        provider: Provider,
        player: Arc<dyn Player>,
    ) -> JumabekResult<Self> {
        let engine = match provider {
            Provider::System { voice_name } => Engine::System { voice_name },
            Provider::Local {
                url,
                voices,
                language,
            } => Engine::Local {
                synth: Synth::new(url, voices)?,
                player,
                language,
                last_failure: Mutex::new(None),
            },
        };
        Ok(Tts { gate, engine })
    }

    #[cfg(test)]
    pub async fn speak(&self, text: &str) -> JumabekResult<()> {
        self.speak_as(text, None).await
    }

    pub async fn speak_as(&self, text: &str, stated: Option<Lang>) -> JumabekResult<()> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }

        self.gate.begin_speaking();
        let _speaking = SpeakingGuard(&self.gate);
        match &self.engine {
            Engine::System { voice_name } => run_system(voice_name, text).await,
            Engine::Local {
                synth,
                player,
                language,
                ..
            } => {
                let parts = sentences::plan(text, *language, stated)
                    .into_iter()
                    .map(|(sentence, lang)| {
                        let said = numbers::spoken(&sentence, lang);
                        (latin::cyrillic(&said, lang), lang)
                    })
                    .collect();
                local_tts::speak(synth, &**player, parts).await
            }
        }
    }

    pub fn keeps_lines(&self) -> bool {
        matches!(self.engine, Engine::Local { .. })
    }

    pub async fn speak_reporting(
        &self,
        text: &str,
        stated: Option<Lang>,
    ) -> JumabekResult<Option<String>> {
        let result = self.speak_as(text, stated).await;

        let Engine::Local { last_failure, .. } = &self.engine else {
            return result.map(|_| None);
        };
        let mut last = last_failure.lock().unwrap_or_else(|e| e.into_inner());

        match result {
            Ok(()) => {
                *last = None;
                Ok(None)
            }
            Err(e) => {
                let message = e.to_string();
                if last.as_deref() == Some(message.as_str()) {
                    Ok(None)
                } else {
                    *last = Some(message.clone());
                    Ok(Some(message))
                }
            }
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
struct Silencer {
    finished: bool,
}

#[cfg(all(unix, not(target_os = "macos")))]
impl Drop for Silencer {
    fn drop(&mut self) {
        if !self.finished {
            let _ = std::process::Command::new("spd-say")
                .arg("-C")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
    }
}

async fn run_system(voice_name: &Option<String>, text: &str) -> JumabekResult<()> {
    let command = build_command(voice_name, text)?;

    #[cfg(all(unix, not(target_os = "macos")))]
    let mut silencer = Silencer { finished: false };
    let result = run_command(command).await;
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        silencer.finished = true;
    }

    result
}

async fn run_command(mut command: Command) -> JumabekResult<()> {
    let output = command
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .await
        .map_err(|e| {
            JumabekError::InternalError(format!("cannot start the speech synthesiser: {}", e))
        })?;

    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.trim();
        return Err(JumabekError::InternalError(format!(
            "speech synthesiser exited with {}{}{}",
            output.status,
            if said.is_empty() { "" } else { ": " },
            said.lines().next().unwrap_or("")
        )));
    }

    Ok(())
}

#[cfg(target_os = "windows")]
fn build_command(voice_name: &Option<String>, text: &str) -> JumabekResult<Command> {
    let select_voice = match voice_name {
        Some(name) => format!("$s.SelectVoice('{}');", escape_ps(name)),
        None => String::new(),
    };

    let script = format!(
        "Add-Type -AssemblyName System.Speech; \
         $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
         {} $s.Speak('{}');",
        select_voice,
        escape_ps(text)
    );

    let mut command = Command::new("powershell");
    command.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    Ok(command)
}

#[cfg(target_os = "macos")]
fn build_command(voice_name: &Option<String>, text: &str) -> JumabekResult<Command> {
    let mut command = Command::new("say");
    if let Some(name) = voice_name {
        command.args(["-v", name]);
    }
    command.arg(text);
    Ok(command)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn build_command(voice_name: &Option<String>, text: &str) -> JumabekResult<Command> {
    let mut command = Command::new("spd-say");
    command.arg("--wait");
    if let Some(name) = voice_name {
        command.args(["-y", name]);
    }
    command.arg(text);
    Ok(command)
}

#[cfg(target_os = "windows")]
fn escape_ps(text: &str) -> String {
    text.replace('\'', "''")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::local_tts::support::*;
    use crate::voice::state::VoiceState;

    use std::time::Duration;

    fn local(url: &str) -> Provider {
        Provider::Local {
            url: url.to_string(),
            voices: BTreeMap::new(),
            language: Lang::Ru,
        }
    }

    fn none() -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn every_quote_is_doubled() {
        let raw = "it's fine'; Remove-Item; '";
        let escaped = escape_ps(raw);
        assert_eq!(
            escaped.matches('\'').count(),
            raw.matches('\'').count() * 2,
            "escaping left an odd quote: {escaped}"
        );
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn injected_powershell_is_treated_as_plain_text() {
        let payload = "hello'; Write-Output 'PWNED";
        let script = format!("Write-Output '{}'", escape_ps(payload));

        let output = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
            .await
            .unwrap();

        let stdout = String::from_utf8_lossy(&output.stdout);
        let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();

        assert_eq!(
            lines,
            vec![payload],
            "the payload executed instead of being spoken verbatim"
        );
    }

    #[tokio::test]
    async fn empty_text_does_not_touch_the_gate() {
        let gate = VoiceGate::new();
        gate.begin_listening();

        let tts = Tts::new(gate.clone(), Provider::System { voice_name: None }).unwrap();
        tts.speak("   ").await.unwrap();

        assert_eq!(gate.state(), VoiceState::Listening);
        assert!(gate.is_capturing());
    }

    #[test]
    fn a_config_without_the_new_keys_selects_the_system_voice() {
        let agent: crate::configs::AgentSection =
            toml::from_str("voice_name = \"Microsoft Irina Desktop\"\n").unwrap();
        assert_eq!(agent.tts_provider, "system");
        assert_eq!(agent.tts_url, None);
        assert!(agent.tts_voices.is_empty());

        let provider = Provider::from_config(
            &agent.tts_provider,
            agent.tts_url.as_deref(),
            &agent.tts_voices,
            agent.voice_name.as_deref(),
            &agent.language,
        )
        .unwrap();

        assert_eq!(
            provider,
            Provider::System {
                voice_name: Some("Microsoft Irina Desktop".to_string())
            }
        );
    }

    #[test]
    fn the_local_provider_defaults_to_the_documented_address() {
        let provider =
            Provider::from_config("Local", None, &none(), Some("os voice"), "kk").unwrap();
        assert_eq!(
            provider,
            Provider::Local {
                url: "http://127.0.0.1:8090/v1/audio/speech".to_string(),
                voices: none(),
                language: Lang::Kk,
            }
        );
    }

    #[test]
    fn the_local_provider_takes_per_language_voices() {
        let voices = BTreeMap::from([
            ("KK".to_string(), " aigul ".to_string()),
            ("en".to_string(), "amy".to_string()),
        ]);
        let provider =
            Provider::from_config("local", Some(" http://10.0.0.5:9/x "), &voices, None, "ru")
                .unwrap();

        let Provider::Local { url, voices, .. } = provider else {
            panic!("not local");
        };
        assert_eq!(url, "http://10.0.0.5:9/x");
        assert_eq!(voices.get("kk").map(String::as_str), Some("aigul"));
        assert_eq!(voices.get("en").map(String::as_str), Some("amy"));
    }

    #[test]
    fn an_unknown_provider_is_refused_by_name() {
        let err = Provider::from_config("piper", None, &none(), None, "ru")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("piper") && err.contains("tts_provider"),
            "{err}"
        );
    }

    #[test]
    fn an_address_that_is_not_a_url_is_refused() {
        let err = Provider::from_config("local", Some("not a url"), &none(), None, "ru")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("tts_url") && err.contains("not a url"),
            "{err}"
        );
    }

    #[test]
    fn an_address_that_is_not_http_is_refused() {
        let err = Provider::from_config("local", Some("ftp://host/x"), &none(), None, "ru")
            .unwrap_err()
            .to_string();
        assert!(err.contains("http://"), "{err}");
    }

    #[test]
    fn a_voice_for_a_language_that_is_not_supported_is_refused() {
        let voices = BTreeMap::from([("de".to_string(), "hans".to_string())]);
        let err = Provider::from_config("local", None, &voices, None, "ru")
            .unwrap_err()
            .to_string();
        assert!(err.contains("tts_voices") && err.contains("de"), "{err}");
    }

    #[test]
    fn the_system_provider_ignores_the_server_address() {
        let provider =
            Provider::from_config("system", Some("http://127.0.0.1:1/x"), &none(), None, "ru")
                .unwrap();
        assert_eq!(provider, Provider::System { voice_name: None });
    }

    #[tokio::test]
    async fn the_microphone_stays_deaf_between_sentences_and_for_the_tail_after() {
        let (url, _) = stub(|b| {
            let mut reply = ok_reply(b["input"].as_str().unwrap());
            reply.delay_ms = 60;
            reply
        })
        .await;
        let gate = VoiceGate::with_tail(Duration::from_millis(150));
        gate.begin_listening();
        let player = Arc::new(Recorder {
            hold_ms: 40,
            ..Recorder::default()
        });
        let tts = Tts::with_player(gate.clone(), local(&url), player.clone()).unwrap();

        let watcher = gate.clone();
        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = Arc::clone(&finished);
        let heard = tokio::spawn(async move {
            let mut leaked = false;
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                leaked |= watcher.is_capturing();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            leaked
        });
        tts.speak("One. Two. Three.").await.unwrap();
        finished.store(true, std::sync::atomic::Ordering::SeqCst);
        let after = gate.is_capturing();

        assert!(!after, "the tail after the last sentence was skipped");
        assert!(!heard.await.unwrap(), "the microphone opened mid-reply");
        assert_eq!(player.played.lock().unwrap().len(), 3);
    }

    fn slow_stub_reply(_: &serde_json::Value) -> Reply {
        Reply {
            delay_ms: 10_000,
            ..ok_reply("x")
        }
    }

    #[tokio::test]
    async fn an_abandoned_reply_releases_the_gate_with_the_echo_tail() {
        let (url, _) = stub(slow_stub_reply).await;
        let gate = VoiceGate::new();
        gate.begin_listening();
        let tts = Arc::new(
            Tts::with_player(gate.clone(), local(&url), Arc::new(Recorder::default())).unwrap(),
        );
        let worker = Arc::clone(&tts);
        let task = tokio::spawn(async move { worker.speak("Hello there.").await });

        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(gate.state(), VoiceState::Speaking);
        task.abort();
        let _ = task.await;

        assert_eq!(gate.state(), VoiceState::Listening);
        assert!(!gate.is_capturing(), "the echo tail was skipped");
    }

    #[tokio::test]
    async fn a_hushed_gate_stays_idle_when_the_abandoned_reply_is_dropped() {
        let (url, _) = stub(slow_stub_reply).await;
        let gate = VoiceGate::new();
        let tts = Arc::new(
            Tts::with_player(gate.clone(), local(&url), Arc::new(Recorder::default())).unwrap(),
        );
        let worker = Arc::clone(&tts);
        let task = tokio::spawn(async move { worker.speak("Hello there.").await });

        tokio::time::sleep(Duration::from_millis(100)).await;
        gate.idle();
        task.abort();
        let _ = task.await;

        assert_eq!(gate.state(), VoiceState::Idle);
    }

    #[tokio::test]
    async fn dropping_the_system_speech_ends_the_process() {
        let dir = std::env::temp_dir().join(format!("jumabek-tts-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let started = dir.join("started");
        let finished = dir.join("finished");

        #[cfg(target_os = "windows")]
        let command = {
            let mut c = Command::new("powershell");
            c.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &format!(
                    "Set-Content '{}' x; Start-Sleep -Seconds 3; Set-Content '{}' x",
                    started.display(),
                    finished.display()
                ),
            ]);
            c
        };
        #[cfg(not(target_os = "windows"))]
        let command = {
            let mut c = Command::new("sh");
            c.args([
                "-c",
                &format!(
                    "touch '{}'; sleep 3; touch '{}'",
                    started.display(),
                    finished.display()
                ),
            ]);
            c
        };

        let running = tokio::spawn(run_command(command));
        for _ in 0..200 {
            if started.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(started.exists(), "the child never started");
        running.abort();
        let _ = running.await;
        tokio::time::sleep(Duration::from_millis(4500)).await;

        let survived = finished.exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            !survived,
            "the child kept running after the future was dropped"
        );
    }

    struct Panicker;

    #[async_trait::async_trait]
    impl Player for Panicker {
        async fn play(&self, _wav: Vec<u8>) -> JumabekResult<()> {
            panic!("the player blew up")
        }
    }

    #[tokio::test]
    async fn a_player_that_panics_still_releases_the_gate() {
        let (url, _) = stub(|b| ok_reply(b["input"].as_str().unwrap())).await;
        let gate = VoiceGate::new();
        gate.begin_listening();
        let tts =
            Arc::new(Tts::with_player(gate.clone(), local(&url), Arc::new(Panicker)).unwrap());
        let worker = Arc::clone(&tts);

        let outcome = tokio::spawn(async move { worker.speak("Hello there.").await }).await;

        assert!(outcome.unwrap_err().is_panic());
        assert_eq!(gate.state(), VoiceState::Listening);
    }

    #[test]
    fn a_blank_voice_in_the_template_is_not_sent_as_a_voice() {
        let voices = BTreeMap::from([
            ("kk".to_string(), "".to_string()),
            ("ru".to_string(), "  ".to_string()),
            ("en".to_string(), "amy".to_string()),
        ]);
        let Provider::Local { voices, .. } =
            Provider::from_config("local", None, &voices, None, "ru").unwrap()
        else {
            panic!("not local");
        };

        assert_eq!(
            voices,
            BTreeMap::from([("en".to_string(), "amy".to_string())])
        );
    }

    #[tokio::test]
    async fn a_server_failure_is_reported_once_with_its_address_and_the_session_goes_on() {
        let (url, seen) = stub(|_| Reply {
            delay_ms: 0,
            status: "500 Internal Server Error",
            headers: "content-type: application/json\r\n",
            body: br#"{"error":{"message":"model not loaded"}}"#.to_vec(),
        })
        .await;
        let gate = VoiceGate::new();
        let player = Arc::new(Recorder::default());
        let tts = Tts::with_player(gate.clone(), local(&url), player.clone()).unwrap();

        let first = tts
            .speak_reporting("One. Two. Three. Four.", None)
            .await
            .unwrap()
            .expect("the failure was not reported");
        let again = tts.speak_reporting("One. Two.", None).await.unwrap();

        assert!(
            first.contains(&url) && first.contains("model not loaded"),
            "{first}"
        );
        assert!(!first.contains("system voice"), "{first}");
        assert_eq!(again, None, "the same failure was reported twice");
        assert_eq!(seen.lock().unwrap().len(), 2, "one request per reply");
        assert!(
            player.played.lock().unwrap().is_empty(),
            "something was played"
        );
        assert_eq!(gate.state(), VoiceState::Listening);
    }

    #[tokio::test]
    async fn a_failure_is_reported_again_after_the_server_has_worked() {
        let healthy = Arc::new(Mutex::new(false));
        let switch = Arc::clone(&healthy);
        let (url, _) = stub(move |b| {
            if *switch.lock().unwrap() {
                ok_reply(b["input"].as_str().unwrap())
            } else {
                Reply {
                    delay_ms: 0,
                    status: "500 Internal Server Error",
                    headers: "",
                    body: b"down".to_vec(),
                }
            }
        })
        .await;
        let tts =
            Tts::with_player(VoiceGate::new(), local(&url), Arc::new(Recorder::default())).unwrap();

        assert!(tts.speak_reporting("Hi.", None).await.unwrap().is_some());
        *healthy.lock().unwrap() = true;
        assert_eq!(tts.speak_reporting("Hi.", None).await.unwrap(), None);
        *healthy.lock().unwrap() = false;

        assert!(tts.speak_reporting("Hi.", None).await.unwrap().is_some());
    }

    async fn requests_for(text: &str, stated: Option<Lang>) -> Vec<(String, String)> {
        let (url, seen) = stub(|b| ok_reply(b["input"].as_str().unwrap())).await;
        let tts =
            Tts::with_player(VoiceGate::new(), local(&url), Arc::new(Recorder::default())).unwrap();

        tts.speak_reporting(text, stated).await.unwrap();

        let seen = seen.lock().unwrap().clone();
        seen.iter()
            .map(|raw| {
                let body: serde_json::Value =
                    serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap();
                (
                    body["input"].as_str().unwrap().to_string(),
                    body["language"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }

    #[tokio::test]
    async fn the_language_the_model_stated_reaches_the_request() {
        let stated = requests_for("Терезені жаптым.", Some(Lang::Kk)).await;
        let guessed = requests_for("Терезені жаптым.", None).await;

        assert_eq!(
            stated,
            vec![("Терезені жаптым.".to_string(), "kk".to_string())]
        );
        assert_eq!(guessed[0].1, "ru");
    }

    #[tokio::test]
    async fn a_stated_language_that_contradicts_the_text_is_not_sent() {
        let sent = requests_for("Open the window.", Some(Lang::Kk)).await;
        assert_eq!(sent[0].1, "en");
    }

    #[tokio::test]
    async fn the_local_voice_gets_numbers_in_words_of_the_sentences_language() {
        let sent = requests_for("Сейчас -5°. Сегодня ясно. Қазір -5°. It is -5°.", None).await;

        assert_eq!(
            sent,
            vec![
                ("Сейчас минус 5 градусов.".to_string(), "ru".to_string()),
                ("Сегодня ясно.".to_string(), "ru".to_string()),
                ("Қазір минус бес градус.".to_string(), "kk".to_string()),
                ("It is minus 5 degrees.".to_string(), "en".to_string()),
            ]
        );
    }

    #[tokio::test]
    async fn a_server_that_is_down_leaves_the_reply_unspoken_without_any_other_voice() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1/audio/speech", listener.local_addr().unwrap());
        drop(listener);
        let player = Arc::new(Recorder::default());
        let tts = Tts::with_player(VoiceGate::new(), local(&url), player.clone()).unwrap();

        let said = tts
            .speak_reporting("Hello there. Bye.", None)
            .await
            .unwrap()
            .unwrap();

        assert!(said.contains(&url), "{said}");
        assert!(player.played.lock().unwrap().is_empty());
    }
}
