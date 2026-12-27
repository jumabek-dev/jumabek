use std::collections::BTreeMap;
use std::process::Stdio;
use std::time::Duration;

use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::error::{JumabekError, JumabekResult};
use crate::voice::sentences::Lang;

pub const LOCAL_ENDPOINT: &str = "http://127.0.0.1:8090/v1/audio/speech";
const TIMEOUT: Duration = Duration::from_secs(120);
const MAX_AUDIO_BYTES: usize = 64 * 1024 * 1024;

pub struct Synth {
    http: reqwest::Client,
    url: String,
    voices: BTreeMap<String, String>,
    max_bytes: usize,
}

impl Synth {
    #[cfg(test)]
    pub fn with_limit(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    pub fn new(url: String, voices: BTreeMap<String, String>) -> JumabekResult<Self> {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| JumabekError::InternalError(format!("cannot build http client: {}", e)))?;

        Ok(Synth {
            http,
            url,
            voices,
            max_bytes: MAX_AUDIO_BYTES,
        })
    }

    pub async fn synthesise(&self, text: &str, lang: Lang) -> JumabekResult<Vec<u8>> {
        let voice = self
            .voices
            .get(lang.code())
            .map(String::as_str)
            .unwrap_or(lang.code());
        let body = json!({
            "model": "local",
            "input": text,
            "voice": voice,
            "language": lang.code(),
            "response_format": "wav",
        });

        let mut response = self
            .http
            .post(&self.url)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                JumabekError::InternalError(format!(
                    "local speech synthesis at {} did not answer ({}). Start the speech server, \
                     or change [agent] tts_url, or set tts_provider = \"system\". The reply is \
                     shown as text and nothing was sent to any other voice",
                    self.url, e
                ))
            })?;

        let status = response.status();
        if status.is_redirection() {
            return Err(JumabekError::ConfigError(format!(
                "local speech synthesis at {} answered with a redirect ({}); redirects are not \
                 followed so text cannot be sent elsewhere. Set [agent] tts_url to the final \
                 address",
                self.url, status
            )));
        }

        if response
            .content_length()
            .is_some_and(|n| n > self.max_bytes as u64)
        {
            return Err(self.too_large());
        }

        let mut audio = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| {
            JumabekError::InternalError(format!(
                "local speech synthesis at {} broke off while answering: {}",
                self.url, e
            ))
        })? {
            if audio.len() + chunk.len() > self.max_bytes {
                return Err(self.too_large());
            }
            audio.extend_from_slice(&chunk);
        }

        if !status.is_success() {
            return Err(JumabekError::InternalError(format!(
                "local speech synthesis at {} failed ({}): {}",
                self.url,
                status.as_u16(),
                error_message(&audio)
            )));
        }

        check_wav(&audio).map_err(|why| {
            JumabekError::InternalError(format!(
                "local speech synthesis at {} returned audio that cannot be played: {}",
                self.url, why
            ))
        })?;

        Ok(audio)
    }

    fn too_large(&self) -> JumabekError {
        JumabekError::InternalError(format!(
            "local speech synthesis at {} answered with more than {} bytes of audio for one \
             sentence",
            self.url, self.max_bytes
        ))
    }
}

fn error_message(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| text.chars().take(200).collect())
}

pub fn check_wav(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a WAV file".to_string());
    }

    let mut at = 12usize;
    let mut has_format = false;

    while at.saturating_add(8) <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]])
            as usize;
        let body = at + 8;

        if id == b"fmt " {
            if body + 16 > bytes.len() {
                return Err("truncated format header".to_string());
            }
            let format = u16::from_le_bytes([bytes[body], bytes[body + 1]]);
            let channels = u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]);
            let bits = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]);
            if format != 1 || channels != 1 || bits != 16 {
                return Err(format!(
                    "expected 16-bit mono PCM, got format {}, {} channel(s), {} bit",
                    format, channels, bits
                ));
            }
            has_format = true;
        } else if id == b"data" {
            if !has_format {
                return Err("audio data before the format header".to_string());
            }
            if size.min(bytes.len() - body) < 2 {
                return Err("no audio samples".to_string());
            }
            return Ok(());
        }

        at = body.saturating_add(size).saturating_add(size & 1);
    }

    Err(if has_format {
        "no audio data".to_string()
    } else {
        "no format header".to_string()
    })
}

#[async_trait::async_trait]
pub trait Player: Send + Sync {
    async fn play(&self, wav: Vec<u8>) -> JumabekResult<()>;
}

pub struct Ffplay;

#[async_trait::async_trait]
impl Player for Ffplay {
    async fn play(&self, wav: Vec<u8>) -> JumabekResult<()> {
        let mut child = Command::new(crate::voice::installed::program("ffplay"))
            .args(["-nodisp", "-autoexit", "-loglevel", "error", "-i", "pipe:0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| {
                JumabekError::InternalError(format!(
                    "cannot start ffplay to play the speech: {} — ffplay comes with ffmpeg; is it \
                     on PATH?",
                    e
                ))
            })?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| JumabekError::InternalError("ffplay gave no stdin pipe".to_string()))?;

        let feed = async move {
            let _ = stdin.write_all(&wav).await;
            let _ = stdin.shutdown().await;
        };
        let (_, output) = tokio::join!(feed, child.wait_with_output());
        let output = output
            .map_err(|e| JumabekError::InternalError(format!("ffplay did not finish: {}", e)))?;

        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            return Err(JumabekError::InternalError(format!(
                "ffplay could not play the speech ({}){}{}",
                output.status,
                if said.trim().is_empty() { "" } else { ": " },
                said.lines().next().unwrap_or("")
            )));
        }

        Ok(())
    }
}

pub async fn speak(
    synth: &Synth,
    player: &dyn Player,
    parts: Vec<(String, Lang)>,
) -> JumabekResult<()> {
    let mut parts = parts.into_iter();
    let Some((text, lang)) = parts.next() else {
        return Ok(());
    };

    let mut ready = synth.synthesise(&text, lang).await?;

    for (text, lang) in parts {
        let play = player.play(ready);
        let synthesis = synth.synthesise(&text, lang);
        tokio::pin!(play, synthesis);

        let mut played = false;
        let mut next = None;
        while !played || next.is_none() {
            tokio::select! {
                result = &mut play, if !played => {
                    result?;
                    played = true;
                }
                result = &mut synthesis, if next.is_none() => {
                    next = Some(result);
                }
            }
        }

        ready = next.unwrap_or_else(|| Err(JumabekError::InternalError(String::new())))?;
    }

    player.play(ready).await
}

#[cfg(test)]
pub(crate) mod support {
    use super::*;

    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    use crate::voice::wav::pcm_to_wav;

    pub struct Reply {
        pub delay_ms: u64,
        pub status: &'static str,
        pub headers: &'static str,
        pub body: Vec<u8>,
    }

    pub fn wav_of(samples: usize) -> Vec<u8> {
        pcm_to_wav(&vec![100i16; samples])
    }

    pub fn ok_reply(input: &str) -> Reply {
        Reply {
            delay_ms: 0,
            status: "200 OK",
            headers: "content-type: audio/wav\r\n",
            body: wav_of(input.chars().count()),
        }
    }

    pub type Seen = Arc<Mutex<Vec<String>>>;

    pub async fn stub(
        handler: impl Fn(&serde_json::Value) -> Reply + Send + Sync + 'static,
    ) -> (String, Seen) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1/audio/speech", listener.local_addr().unwrap());
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let handler = Arc::new(handler);
        let log = Arc::clone(&seen);

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let handler = Arc::clone(&handler);
                let log = Arc::clone(&log);
                tokio::spawn(async move {
                    let mut received = Vec::new();
                    let mut chunk = [0u8; 8192];
                    loop {
                        let n = socket.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        received.extend_from_slice(&chunk[..n]);
                        let text = String::from_utf8_lossy(&received).to_string();
                        if let Some(split) = text.find("\r\n\r\n") {
                            let length = text[..split]
                                .to_lowercase()
                                .lines()
                                .find_map(|l| {
                                    l.strip_prefix("content-length:").map(|v| v.trim().parse())
                                })
                                .and_then(Result::ok)
                                .unwrap_or(0usize);
                            if received.len() >= split + 4 + length {
                                break;
                            }
                        }
                    }
                    let text = String::from_utf8_lossy(&received).to_string();
                    let body: serde_json::Value = text
                        .split_once("\r\n\r\n")
                        .and_then(|(_, b)| serde_json::from_str(b).ok())
                        .unwrap_or_default();
                    log.lock().unwrap().push(text);

                    let reply = handler(&body);
                    tokio::time::sleep(Duration::from_millis(reply.delay_ms)).await;
                    let chunked = reply.headers.contains("transfer-encoding: chunked");
                    let length = if chunked {
                        String::new()
                    } else {
                        format!("content-length: {}\r\n", reply.body.len())
                    };
                    let head = format!(
                        "HTTP/1.1 {}\r\n{}{}connection: close\r\n\r\n",
                        reply.status, reply.headers, length
                    );
                    let _ = tokio::io::AsyncWriteExt::write_all(&mut socket, head.as_bytes()).await;
                    if chunked {
                        for part in reply.body.chunks(512) {
                            let frame = format!("{:x}\r\n", part.len());
                            let _ =
                                tokio::io::AsyncWriteExt::write_all(&mut socket, frame.as_bytes())
                                    .await;
                            let _ = tokio::io::AsyncWriteExt::write_all(&mut socket, part).await;
                            let _ = tokio::io::AsyncWriteExt::write_all(&mut socket, b"\r\n").await;
                        }
                        let _ =
                            tokio::io::AsyncWriteExt::write_all(&mut socket, b"0\r\n\r\n").await;
                    } else {
                        let _ = tokio::io::AsyncWriteExt::write_all(&mut socket, &reply.body).await;
                    }
                });
            }
        });

        (url, seen)
    }

    pub fn synth(url: &str) -> Synth {
        Synth::new(url.to_string(), BTreeMap::new()).unwrap()
    }

    #[derive(Default)]
    pub struct Recorder {
        pub played: Mutex<Vec<(usize, Instant)>>,
        pub cancelled: Mutex<usize>,
        pub hold_ms: u64,
    }

    struct CancelGuard<'a>(&'a Recorder, bool);

    impl Drop for CancelGuard<'_> {
        fn drop(&mut self) {
            if !self.1 {
                *self.0.cancelled.lock().unwrap() += 1;
            }
        }
    }

    #[async_trait::async_trait]
    impl Player for Recorder {
        async fn play(&self, wav: Vec<u8>) -> JumabekResult<()> {
            let samples = (wav.len() - 44) / 2;
            self.played.lock().unwrap().push((samples, Instant::now()));
            let mut guard = CancelGuard(self, false);
            tokio::time::sleep(Duration::from_millis(self.hold_ms)).await;
            guard.1 = true;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::support::*;
    use super::*;

    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use tokio::net::TcpListener;

    use crate::voice::wav::pcm_to_wav;

    fn parts(texts: &[&str]) -> Vec<(String, Lang)> {
        texts.iter().map(|t| (t.to_string(), Lang::En)).collect()
    }

    #[tokio::test]
    async fn the_request_carries_the_documented_json_and_no_credentials() {
        let (url, seen) = stub(|b| ok_reply(b["input"].as_str().unwrap())).await;
        let voices = BTreeMap::from([("ru".to_string(), "irina".to_string())]);
        let synth = Synth::new(url, voices).unwrap();

        synth.synthesise("Привет", Lang::Ru).await.unwrap();
        synth.synthesise("Hello", Lang::En).await.unwrap();

        let seen = seen.lock().unwrap().clone();
        let first = seen[0].to_lowercase();
        let (head, body) = seen[0].split_once("\r\n\r\n").unwrap();
        assert!(
            first.starts_with("post /v1/audio/speech http/1.1"),
            "{head}"
        );
        assert!(!first.contains("authorization"), "{head}");
        assert!(first.contains("content-type: application/json"), "{head}");
        let sent: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(
            sent,
            json!({"model":"local","input":"Привет","voice":"irina","language":"ru","response_format":"wav"})
        );
        let second: serde_json::Value =
            serde_json::from_str(seen[1].split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(second["voice"], "en", "no voice configured: the code");
        assert_eq!(second["language"], "en");
    }

    #[tokio::test]
    #[ignore = "run by the proxy test in a child process"]
    async fn child_request_with_a_dead_proxy_in_the_environment() {
        let (url, _seen) = stub(|b| ok_reply(b["input"].as_str().unwrap())).await;
        let audio = synth(&url).synthesise("direct", Lang::En).await.unwrap();
        assert!(!audio.is_empty());
    }

    #[test]
    fn the_request_ignores_proxy_settings_in_the_environment() {
        let exe = std::env::current_exe().unwrap();
        let output = std::process::Command::new(exe)
            .args([
                "--exact",
                "voice::local_tts::tests::child_request_with_a_dead_proxy_in_the_environment",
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
    async fn a_redirect_is_an_error_and_is_not_followed() {
        let (url, seen) = stub(|_| Reply {
            delay_ms: 0,
            status: "302 Found",
            headers: "location: http://127.0.0.1:1/elsewhere\r\n",
            body: Vec::new(),
        })
        .await;

        let err = synth(&url)
            .synthesise("Hi", Lang::En)
            .await
            .unwrap_err()
            .to_string();

        assert!(err.contains("redirect") && err.contains(&url), "{err}");
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_error_answer_shows_the_servers_own_message_and_the_address() {
        let (url, _) = stub(|_| Reply {
            delay_ms: 0,
            status: "500 Internal Server Error",
            headers: "content-type: application/json\r\n",
            body: br#"{"error":{"message":"voice kk is not loaded"}}"#.to_vec(),
        })
        .await;

        let err = synth(&url)
            .synthesise("Hi", Lang::Kk)
            .await
            .unwrap_err()
            .to_string();

        assert!(
            err.contains(&url) && err.contains("voice kk is not loaded") && err.contains("500"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn an_answer_that_is_not_audio_is_refused() {
        let (url, _) = stub(|_| Reply {
            delay_ms: 0,
            status: "200 OK",
            headers: "",
            body: b"<html>hello</html>".to_vec(),
        })
        .await;

        let err = synth(&url)
            .synthesise("Hi", Lang::En)
            .await
            .unwrap_err()
            .to_string();

        assert!(err.contains(&url) && err.contains("not a WAV"), "{err}");
    }

    #[tokio::test]
    async fn a_dead_server_is_named_and_the_system_voice_is_not_used() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1/audio/speech", listener.local_addr().unwrap());
        drop(listener);

        let err = synth(&url)
            .synthesise("Hi", Lang::En)
            .await
            .unwrap_err()
            .to_string();

        assert!(err.contains(&url), "{err}");
        assert!(err.contains("nothing was sent to any other voice"), "{err}");
    }

    #[test]
    fn only_16_bit_mono_pcm_with_samples_passes_the_wav_check() {
        assert!(check_wav(&wav_of(10)).is_ok());

        assert!(check_wav(&wav_of(0)).unwrap_err().contains("no audio"));
        assert!(check_wav(b"RIFF").unwrap_err().contains("not a WAV"));

        let mut stereo = wav_of(10);
        stereo[22] = 2;
        assert!(check_wav(&stereo).unwrap_err().contains("mono"));

        let mut eight_bit = wav_of(10);
        eight_bit[34] = 8;
        assert!(check_wav(&eight_bit).unwrap_err().contains("16-bit"));
    }

    #[test]
    fn a_streamed_wav_with_an_unknown_data_size_passes_the_wav_check() {
        let mut wav = wav_of(10);
        wav[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(check_wav(&wav).is_ok());
    }

    #[tokio::test]
    async fn sentences_are_played_in_the_order_they_were_written() {
        let (url, _) = stub(|b| ok_reply(b["input"].as_str().unwrap())).await;
        let player = Recorder::default();

        speak(&synth(&url), &player, parts(&["aa", "bbbb", "cccccc"]))
            .await
            .unwrap();

        let order: Vec<usize> = player.played.lock().unwrap().iter().map(|p| p.0).collect();
        assert_eq!(order, vec![2, 4, 6]);
    }

    #[tokio::test]
    async fn the_first_sentence_plays_before_the_second_has_been_synthesised() {
        let (url, _) = stub(|b| {
            let input = b["input"].as_str().unwrap();
            let mut reply = ok_reply(input);
            if input == "bbbb" {
                reply.delay_ms = 400;
            }
            reply
        })
        .await;
        let player = Recorder {
            hold_ms: 50,
            ..Recorder::default()
        };
        let started = Instant::now();

        speak(&synth(&url), &player, parts(&["aa", "bbbb"]))
            .await
            .unwrap();

        let played = player.played.lock().unwrap().clone();
        let first_at = played[0].1.duration_since(started);
        let second_at = played[1].1.duration_since(started);
        assert_eq!(played[0].0, 2);
        assert!(
            first_at < Duration::from_millis(300),
            "the first sentence waited for the slow second one: {first_at:?}"
        );
        assert!(
            second_at >= Duration::from_millis(400),
            "the second one cannot have been ready earlier: {second_at:?}"
        );
    }

    #[tokio::test]
    async fn only_one_request_is_in_flight_at_a_time() {
        let current = Arc::new(Mutex::new((0usize, 0usize)));
        let tracker = Arc::clone(&current);
        let (url, _) = stub(move |b| {
            let mut state = tracker.lock().unwrap();
            state.0 += 1;
            state.1 = state.1.max(state.0);
            drop(state);
            let mut reply = ok_reply(b["input"].as_str().unwrap());
            reply.delay_ms = 80;
            let after = Arc::clone(&tracker);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(70)).await;
                after.lock().unwrap().0 -= 1;
            });
            reply
        })
        .await;
        let player = Recorder {
            hold_ms: 10,
            ..Recorder::default()
        };

        speak(&synth(&url), &player, parts(&["a", "bb", "ccc", "dddd"]))
            .await
            .unwrap();

        assert_eq!(current.lock().unwrap().1, 1);
    }

    #[tokio::test]
    async fn an_answer_declared_larger_than_the_cap_is_refused() {
        let (url, _) = stub(|_| Reply {
            body: wav_of(1000),
            ..ok_reply("x")
        })
        .await;

        let err = synth(&url)
            .with_limit(1000)
            .synthesise("Hi", Lang::En)
            .await
            .unwrap_err()
            .to_string();

        assert!(
            err.contains("more than 1000 bytes") && err.contains(&url),
            "{err}"
        );
    }

    #[tokio::test]
    async fn an_answer_streamed_past_the_cap_without_a_length_is_refused() {
        let (url, _) = stub(|_| Reply {
            headers: "transfer-encoding: chunked\r\n",
            body: wav_of(1000),
            ..ok_reply("x")
        })
        .await;

        let err = synth(&url)
            .with_limit(1000)
            .synthesise("Hi", Lang::En)
            .await
            .unwrap_err()
            .to_string();

        assert!(err.contains("more than 1000 bytes"), "{err}");
    }

    #[tokio::test]
    async fn an_answer_within_the_cap_is_accepted() {
        let (url, _) = stub(|_| Reply {
            headers: "transfer-encoding: chunked\r\n",
            body: wav_of(100),
            ..ok_reply("x")
        })
        .await;

        let audio = synth(&url)
            .with_limit(1000)
            .synthesise("Hi", Lang::En)
            .await
            .unwrap();

        assert_eq!(audio.len(), 244);
    }

    struct Failing;

    #[async_trait::async_trait]
    impl Player for Failing {
        async fn play(&self, _wav: Vec<u8>) -> JumabekResult<()> {
            Err(JumabekError::InternalError("no sound device".to_string()))
        }
    }

    #[tokio::test]
    async fn a_player_failure_ends_the_reply_without_waiting_for_the_next_synthesis() {
        let (url, _) = stub(|b| {
            let input = b["input"].as_str().unwrap();
            let mut reply = ok_reply(input);
            if input != "aa" {
                reply.delay_ms = 5_000;
            }
            reply
        })
        .await;
        let started = Instant::now();

        let err = speak(&synth(&url), &Failing, parts(&["aa", "bbbb"]))
            .await
            .unwrap_err()
            .to_string();

        assert!(err.contains("no sound device"), "{err}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "waited for synthesis"
        );
    }

    #[tokio::test]
    async fn a_synthesis_failure_lets_the_current_clip_finish_first() {
        let (url, _) = stub(|b| {
            let input = b["input"].as_str().unwrap();
            if input == "aa" {
                ok_reply(input)
            } else {
                Reply {
                    status: "500 Internal Server Error",
                    body: b"boom".to_vec(),
                    ..ok_reply(input)
                }
            }
        })
        .await;
        let player = Recorder {
            hold_ms: 300,
            ..Recorder::default()
        };
        let started = Instant::now();

        let err = speak(&synth(&url), &player, parts(&["aa", "bbbb"])).await;

        assert!(err.is_err());
        assert!(
            started.elapsed() >= Duration::from_millis(300),
            "the clip was cut short"
        );
        assert_eq!(*player.cancelled.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn cancelling_stops_playback_and_asks_for_nothing_more() {
        let (url, seen) = stub(|b| {
            let input = b["input"].as_str().unwrap();
            let mut reply = ok_reply(input);
            if input != "aa" {
                reply.delay_ms = 300;
            }
            reply
        })
        .await;
        let player = Arc::new(Recorder {
            hold_ms: 5_000,
            ..Recorder::default()
        });
        let worker = Arc::clone(&player);
        let task = tokio::spawn(async move {
            speak(&synth(&url), &*worker, parts(&["aa", "bbbb", "cccccc"])).await
        });

        tokio::time::sleep(Duration::from_millis(150)).await;
        task.abort();
        let _ = task.await;
        tokio::time::sleep(Duration::from_millis(600)).await;

        assert_eq!(*player.cancelled.lock().unwrap(), 1, "playback kept going");
        assert_eq!(player.played.lock().unwrap().len(), 1);
        assert_eq!(
            seen.lock().unwrap().len(),
            2,
            "a request was made after the cancel"
        );
    }

    #[tokio::test]
    async fn a_failing_server_stops_the_reply_after_one_request_and_plays_nothing() {
        let (url, seen) = stub(|_| Reply {
            delay_ms: 0,
            status: "503 Service Unavailable",
            headers: "content-type: application/json\r\n",
            body: br#"{"error":{"message":"loading"}}"#.to_vec(),
        })
        .await;
        let player = Recorder::default();

        let err = speak(&synth(&url), &player, parts(&["aa", "bbbb", "cccccc"]))
            .await
            .unwrap_err()
            .to_string();

        assert!(err.contains(&url) && err.contains("loading"), "{err}");
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert!(player.played.lock().unwrap().is_empty());
    }

    #[tokio::test]
    #[ignore = "plays a short tone aloud through ffplay"]
    async fn live_ffplay_plays_a_short_tone() {
        let samples: Vec<i16> = (0..8000)
            .map(|i| ((i as f32 * 0.12).sin() * 6000.0) as i16)
            .collect();
        Ffplay.play(pcm_to_wav(&samples)).await.unwrap();
    }
}
