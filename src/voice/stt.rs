use std::time::Duration;

use reqwest::multipart::{Form, Part};

use crate::error::{JumabekError, JumabekResult};
use crate::voice::wav;

pub const GROQ_ENDPOINT: &str = "https://api.groq.com/openai/v1/audio/transcriptions";
pub const LOCAL_ENDPOINT: &str = "http://127.0.0.1:8080/v1/audio/transcriptions";
const MODEL: &str = "whisper-large-v3";
const GROQ_TIMEOUT: Duration = Duration::from_secs(60);
const LOCAL_TIMEOUT: Duration = Duration::from_secs(300);
const LOCAL_LAUNCH: &str = "whisper-server -m ggml-large-v3-turbo-q5_0.bin -l auto --host \
                            127.0.0.1 --port 8080 --inference-path /v1/audio/transcriptions";

#[derive(Debug, Clone, PartialEq)]
pub enum Provider {
    Groq { api_key: String },
    Local { url: String },
}

impl Provider {
    pub fn from_config(
        name: &str,
        url: Option<&str>,
        groq_key: impl FnOnce() -> JumabekResult<Option<String>>,
    ) -> JumabekResult<Self> {
        match name.trim().to_lowercase().as_str() {
            "groq" => {
                let api_key = groq_key()?.ok_or_else(|| {
                    JumabekError::ConfigError(
                        "voice mode needs a Groq key: run /secret set voice (or: jumabek secret \
                         set voice), or set JUMABEK_GROQ_API_KEY. To keep audio on this machine \
                         use [agent] stt_provider = \"local\" instead"
                            .to_string(),
                    )
                })?;
                Ok(Provider::Groq { api_key })
            }
            "local" => {
                let url = url.map(str::trim).filter(|u| !u.is_empty());
                let url = url.unwrap_or(LOCAL_ENDPOINT);
                let parsed = reqwest::Url::parse(url).map_err(|e| {
                    JumabekError::ConfigError(format!(
                        "[agent] stt_url '{}' is not a valid address: {}",
                        url, e
                    ))
                })?;
                if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
                    return Err(JumabekError::ConfigError(format!(
                        "[agent] stt_url '{}' must be an http:// or https:// address",
                        url
                    )));
                }
                Ok(Provider::Local {
                    url: url.to_string(),
                })
            }
            other => Err(JumabekError::ConfigError(format!(
                "[agent] stt_provider '{}' is not known; use \"groq\" or \"local\"",
                other
            ))),
        }
    }

    fn endpoint(&self) -> &str {
        match self {
            Provider::Groq { .. } => GROQ_ENDPOINT,
            Provider::Local { url } => url,
        }
    }

    fn timeout(&self) -> Duration {
        match self {
            Provider::Groq { .. } => GROQ_TIMEOUT,
            Provider::Local { .. } => LOCAL_TIMEOUT,
        }
    }

    fn unreachable(&self, cause: reqwest::Error) -> JumabekError {
        let cause = cause.without_url();
        match self {
            Provider::Groq { .. } => {
                JumabekError::InternalError(format!("speech recognition request failed: {}", cause))
            }
            Provider::Local { url } => JumabekError::InternalError(format!(
                "local speech recognition at {} did not answer ({}). Start whisper-server: {} \
                 — or change [agent] stt_url, or set stt_provider = \"groq\". Nothing was sent \
                 to any other provider",
                shown_url(url),
                cause,
                LOCAL_LAUNCH
            )),
        }
    }

    fn rejected(&self) -> JumabekError {
        match self {
            Provider::Groq { .. } => JumabekError::ConfigError(
                "speech recognition rejected the Groq key (groq_api_key) — enter a new one with \
                 /secret set voice"
                    .to_string(),
            ),
            Provider::Local { url } => JumabekError::ConfigError(format!(
                "local speech recognition at {} refused the request",
                shown_url(url)
            )),
        }
    }
}

pub fn shown_url(url: &str) -> String {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return "an unreadable address".to_string();
    };
    let port = parsed
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    format!(
        "{}://{}{port}/…",
        parsed.scheme(),
        parsed.host_str().unwrap_or_default()
    )
}

pub struct Stt {
    http: reqwest::Client,
    provider: Provider,
    language: Option<String>,
}

impl Stt {
    pub fn new(provider: Provider, language: Option<String>) -> JumabekResult<Self> {
        let builder = reqwest::Client::builder().timeout(provider.timeout());
        let builder = match provider {
            Provider::Groq { .. } => builder,
            Provider::Local { .. } => builder
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none()),
        };
        let http = builder
            .build()
            .map_err(|e| JumabekError::InternalError(format!("cannot build http client: {}", e)))?;

        Ok(Stt {
            http,
            provider,
            language,
        })
    }

    pub async fn transcribe(&self, samples: &[i16]) -> JumabekResult<String> {
        let audio = wav::pcm_to_wav(samples);

        let part = Part::bytes(audio)
            .file_name("speech.wav")
            .mime_str("audio/wav")
            .map_err(|e| JumabekError::InternalError(format!("bad audio part: {}", e)))?;

        let format = match self.provider {
            Provider::Groq { .. } => "json",
            Provider::Local { .. } => "verbose_json",
        };
        let mut form = Form::new()
            .part("file", part)
            .text("response_format", format);

        if matches!(self.provider, Provider::Groq { .. }) {
            form = form.text("model", MODEL);
        }

        if let Some(language) = &self.language {
            form = form.text("language", language.clone());
        }

        let mut request = self.http.post(self.provider.endpoint());
        if let Provider::Groq { api_key } = &self.provider {
            request = request.bearer_auth(api_key);
        }

        let response = request
            .multipart(form)
            .send()
            .await
            .map_err(|e| self.provider.unreachable(e))?;

        let status = response.status();
        if let Provider::Local { url } = &self.provider
            && status.is_redirection()
        {
            return Err(JumabekError::ConfigError(format!(
                "local speech recognition at {} answered with a redirect ({}); redirects are \
                 not followed so audio cannot be sent elsewhere. Set [agent] stt_url to the \
                 final address",
                shown_url(url),
                status
            )));
        }
        let body = response.text().await.map_err(|e| {
            JumabekError::InternalError(format!(
                "cannot read recognition response: {}",
                e.without_url()
            ))
        })?;

        parse_transcription(&self.provider, status.as_u16(), &body)
    }
}

fn parse_transcription(provider: &Provider, status: u16, body: &str) -> JumabekResult<String> {
    let value: serde_json::Value = serde_json::from_str(body).map_err(|e| {
        JumabekError::InternalError(format!(
            "speech recognition returned non-JSON ({}): {} — {}",
            status,
            e,
            body.chars().take(200).collect::<String>()
        ))
    })?;

    if let Some(message) = value
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
    {
        return Err(JumabekError::InternalError(format!(
            "speech recognition failed ({}): {}",
            status, message
        )));
    }

    if status == 401 || status == 403 {
        return Err(provider.rejected());
    }

    match value.get("text").and_then(|t| t.as_str()) {
        Some(text) => {
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let silent = matches!(provider, Provider::Local { .. }) && mostly_no_speech(&value);
            if silent || is_hallucination(&text) {
                return Ok(String::new());
            }
            Ok(text)
        }
        None => Err(JumabekError::InternalError(format!(
            "speech recognition response has no 'text' field: {}",
            body.chars().take(200).collect::<String>()
        ))),
    }
}

const HALLUCINATIONS_EXACT: &[&str] = &[
    "bye",
    "bye bye",
    "you",
    "thank you",
    "thanks",
    "thanks for watching",
    "thank you for watching",
    "please subscribe",
    "like and subscribe",
    "subscribe",
    "спасибо",
    "спасибо за просмотр",
    "спасибо за внимание",
    "продолжение следует",
    "до новых встреч",
    "субтитры",
    "рахмет",
    "көргеніңізге рахмет",
    "назарларыңызға рақмет",
    "көріп отырғаныңыз үшін рахмет",
];

const HALLUCINATIONS_PREFIX: &[&str] = &[
    "субтитры сделал",
    "субтитры делал",
    "субтитры создавал",
    "субтитры подготовил",
    "субтитры подогнал",
    "субтитры добавил",
    "субтитры предоставил",
    "субтитры сделаны",
    "субтитры созданы",
    "субтитры подготовлены",
    "субтитры от ",
    "субтитры:",
    "редактор субтитров",
    "подписывайтесь на канал",
    "субтитрлер",
    "subtitles by",
    "subtitles made by",
    "subtitled by",
    "captions by",
    "transcribed by",
    "translated by",
];

const HALLUCINATIONS_WORD: &[&str] = &["dimatorzok", "amara.org"];

const TAG_PAIRS: &[(char, char)] = &[
    ('[', ']'),
    ('(', ')'),
    ('{', '}'),
    ('*', '*'),
    ('♪', '♪'),
    ('♫', '♫'),
];

const NO_SPEECH_ABOVE: f64 = 0.6;
const UNSURE_BELOW: f64 = -1.0;

fn without_tags(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut at = 0;
    while at < chars.len() {
        let closing = TAG_PAIRS
            .iter()
            .find(|(open, _)| *open == chars[at])
            .and_then(|(_, close)| {
                chars[at + 1..]
                    .iter()
                    .position(|c| c == close)
                    .map(|n| at + 1 + n)
            });
        match closing {
            Some(end) => {
                out.push(' ');
                at = end + 1;
            }
            None => {
                out.push(chars[at]);
                at += 1;
            }
        }
    }
    out
}

fn is_hallucination(text: &str) -> bool {
    let untagged = without_tags(text);
    let cleaned: String = untagged
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() || matches!(c, ':' | '.') {
                c
            } else {
                ' '
            }
        })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = cleaned.trim_matches(['.', ':', ' ']).to_string();
    let words: String = cleaned.replace('.', " ");
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");

    if !words.chars().any(|c| c.is_alphanumeric()) {
        return true;
    }

    is_corrector_credit(&cleaned)
        || HALLUCINATIONS_EXACT.iter().any(|p| words == *p)
        || HALLUCINATIONS_PREFIX
            .iter()
            .any(|p| words.starts_with(p) || cleaned.starts_with(p))
        || HALLUCINATIONS_WORD.iter().any(|p| {
            cleaned
                .split_whitespace()
                .any(|w| w.trim_end_matches('.') == *p)
        })
}

fn mostly_no_speech(value: &serde_json::Value) -> bool {
    let Some(segments) = value.get("segments").and_then(|s| s.as_array()) else {
        return false;
    };
    !segments.is_empty() && segments.iter().all(|s| {
        let chance = s.get("no_speech_prob").and_then(|p| p.as_f64());
        let logprob = s.get("avg_logprob").and_then(|p| p.as_f64());
        matches!((chance, logprob), (Some(c), Some(l)) if c > NO_SPEECH_ABOVE && l < UNSURE_BELOW)
    })
}

fn is_corrector_credit(cleaned: &str) -> bool {
    let Some(rest) = cleaned.strip_prefix("корректор") else {
        return false;
    };
    if rest.starts_with(':') {
        return true;
    }
    let mut chars = rest.strip_prefix(' ').unwrap_or("").chars();
    matches!((chars.next(), chars.next()), (Some(c), Some('.')) if c.is_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn groq() -> Provider {
        Provider::Groq {
            api_key: "k".to_string(),
        }
    }

    fn local(url: &str) -> Provider {
        Provider::Local {
            url: url.to_string(),
        }
    }

    fn parse_transcription(status: u16, body: &str) -> JumabekResult<String> {
        super::parse_transcription(&groq(), status, body)
    }

    fn no_key() -> JumabekResult<Option<String>> {
        Ok(None)
    }

    fn a_key() -> JumabekResult<Option<String>> {
        Ok(Some("gsk_test".to_string()))
    }

    async fn stub_server(reply: &'static str) -> (String, tokio::task::JoinHandle<String>) {
        stub_reply("200 OK", "", reply).await
    }

    async fn stub_reply(
        status: &'static str,
        extra_header: &'static str,
        reply: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/v1/audio/transcriptions",
            listener.local_addr().unwrap()
        );
        let seen = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut received = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                let n = socket.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break;
                }
                received.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&received).to_string();
                if let Some(split) = text.find("\r\n\r\n") {
                    let length = text[..split]
                        .to_lowercase()
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse()))
                        .and_then(Result::ok)
                        .unwrap_or(0usize);
                    if received.len() >= split + 4 + length {
                        break;
                    }
                }
            }
            let response = format!(
                "HTTP/1.1 {}\r\ncontent-type: application/json\r\n{}content-length: {}\r\n\
                 connection: close\r\n\r\n{}",
                status,
                extra_header,
                reply.len(),
                reply
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&received).to_string()
        });
        (url, seen)
    }

    #[test]
    fn a_config_without_the_new_keys_selects_groq_and_still_needs_its_key() {
        let provider = Provider::from_config("groq", None, a_key).unwrap();
        assert_eq!(
            provider,
            Provider::Groq {
                api_key: "gsk_test".to_string()
            }
        );
        assert_eq!(provider.endpoint(), GROQ_ENDPOINT);
        assert_eq!(MODEL, "whisper-large-v3");

        let err = Provider::from_config("groq", None, no_key)
            .unwrap_err()
            .to_string();
        assert!(err.contains("Groq key"), "got: {err}");
    }

    #[test]
    fn the_default_provider_in_the_config_is_groq() {
        let agent: crate::configs::AgentSection = toml::from_str("mode = \"auto\"\n").unwrap();
        assert_eq!(agent.stt_provider, "groq");
        assert_eq!(agent.stt_url, None);
    }

    #[test]
    fn the_local_provider_needs_no_groq_key() {
        let provider =
            Provider::from_config("local", None, || panic!("asked for the Groq key")).unwrap();
        assert_eq!(provider, local(LOCAL_ENDPOINT));
    }

    #[test]
    fn the_local_provider_uses_the_configured_address() {
        let provider =
            Provider::from_config("Local", Some(" http://10.0.0.5:9000/x "), no_key).unwrap();
        assert_eq!(provider, local("http://10.0.0.5:9000/x"));
    }

    #[test]
    fn an_unknown_provider_is_refused_by_name() {
        let err = Provider::from_config("openai", None, a_key)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("openai") && err.contains("stt_provider"),
            "{err}"
        );
    }

    #[test]
    fn an_address_that_is_not_a_url_is_refused() {
        let err = Provider::from_config("local", Some("not a url"), no_key)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("stt_url") && err.contains("not a url"),
            "{err}"
        );
    }

    #[test]
    fn an_address_that_is_not_http_is_refused() {
        let err = Provider::from_config("local", Some("ftp://host/x"), no_key)
            .unwrap_err()
            .to_string();
        assert!(err.contains("http://"), "{err}");
    }

    #[tokio::test]
    async fn the_local_provider_posts_to_its_address_without_credentials() {
        let (url, seen) = stub_server(r#"{"text":"привет"}"#).await;
        let stt = Stt::new(local(&url), Some("ru".to_string())).unwrap();

        let text = stt.transcribe(&[0i16; 1600]).await.unwrap();
        let request = seen.await.unwrap();
        let headers = request.split("\r\n\r\n").next().unwrap().to_lowercase();

        assert_eq!(text, "привет");
        assert!(
            headers.starts_with("post /v1/audio/transcriptions"),
            "{headers}"
        );
        assert!(!headers.contains("authorization"), "{headers}");
        assert!(!request.contains("whisper-large-v3"), "model sent to local");
        assert!(request.contains("response_format"), "no response_format");
    }

    #[tokio::test]
    async fn an_unreachable_local_server_names_its_address_and_does_not_fall_back() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let url = format!("http://{address}/v1/audio/transcriptions");
        drop(listener);
        let stt = Stt::new(local(&url), None).unwrap();

        let err = stt.transcribe(&[0i16; 1600]).await.unwrap_err().to_string();

        assert!(err.contains(&format!("http://{address}/…")), "{err}");
        assert!(err.contains("whisper-server"), "{err}");
        assert!(!err.contains("api.groq.com"), "{err}");
    }

    #[tokio::test]
    async fn an_unreachable_local_server_is_named_without_its_secret_path() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/s3cr3t/v1/audio/transcriptions",
            listener.local_addr().unwrap()
        );
        drop(listener);
        let stt = Stt::new(local(&url), None).unwrap();

        let err = stt.transcribe(&[0i16; 1600]).await.unwrap_err().to_string();

        assert!(!err.contains("s3cr3t"), "{err}");
    }

    #[tokio::test]
    async fn a_local_server_that_redirects_is_an_error_and_is_not_followed() {
        let (url, seen) = stub_reply(
            "302 Found",
            "location: http://127.0.0.1:1/elsewhere\r\n",
            r#"{"text":"from elsewhere"}"#,
        )
        .await;
        let stt = Stt::new(local(&url), None).unwrap();

        let err = stt.transcribe(&[0i16; 1600]).await.unwrap_err().to_string();
        seen.await.unwrap();

        assert!(
            err.contains("redirect") && err.contains(&super::shown_url(&url)),
            "{err}"
        );
    }

    #[tokio::test]
    #[ignore = "run by the proxy test in a child process"]
    async fn child_local_request_with_a_dead_proxy_in_the_environment() {
        let (url, _seen) = stub_server(r#"{"text":"direct"}"#).await;
        let stt = Stt::new(local(&url), None).unwrap();
        assert_eq!(stt.transcribe(&[0i16; 1600]).await.unwrap(), "direct");
    }

    #[test]
    fn the_local_provider_ignores_proxy_settings_in_the_environment() {
        let exe = std::env::current_exe().unwrap();
        let output = std::process::Command::new(exe)
            .args([
                "--exact",
                "voice::stt::tests::child_local_request_with_a_dead_proxy_in_the_environment",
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

    #[test]
    fn the_local_provider_allows_a_longer_timeout_than_groq() {
        assert!(local(LOCAL_ENDPOINT).timeout() > groq().timeout());
    }

    #[test]
    fn a_transcript_loses_line_breaks_and_doubled_spaces() {
        let body = r#"{"text":" открой\n файл   сейчас\n"}"#;
        assert_eq!(
            parse_transcription(200, body).unwrap(),
            "открой файл сейчас"
        );
    }

    #[test]
    fn a_local_refusal_does_not_blame_the_groq_key() {
        let err = super::parse_transcription(&local(LOCAL_ENDPOINT), 401, "{}")
            .unwrap_err()
            .to_string();
        assert!(!err.contains("groq_api_key"), "{err}");
        assert!(err.contains("http://127.0.0.1:8080/…"), "{err}");
    }

    #[test]
    fn the_local_provider_filters_hallucinations_too() {
        let out =
            super::parse_transcription(&local(LOCAL_ENDPOINT), 200, r#"{"text":" Thank you. "}"#)
                .unwrap();
        assert_eq!(out, "");
    }

    fn wav_samples(bytes: &[u8]) -> Vec<i16> {
        let mut at = 12;
        while at + 8 <= bytes.len() {
            let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
            if &bytes[at..at + 4] == b"data" {
                let end = (at + 8 + size).min(bytes.len());
                return bytes[at + 8..end]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i16::from_le_bytes(*b))
                    .collect();
            }
            at += 8 + size;
        }
        Vec::new()
    }

    #[tokio::test]
    #[ignore = "needs a running whisper-server and JUMABEK_LIVE_WAV_DIR with 16 kHz mono .wav files"]
    async fn live_local_server_transcribes_the_given_wavs() {
        let dir = std::env::var("JUMABEK_LIVE_WAV_DIR").expect("JUMABEK_LIVE_WAV_DIR");
        let url = std::env::var("JUMABEK_LIVE_STT_URL").unwrap_or(LOCAL_ENDPOINT.to_string());
        let language = std::env::var("JUMABEK_LIVE_LANGUAGE").ok();
        let stt = Stt::new(local(&url), language).unwrap();

        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "wav"))
            .collect();
        files.sort();
        assert!(!files.is_empty(), "no wav files in {dir}");

        for file in files {
            let samples = wav_samples(&std::fs::read(&file).unwrap());
            let started = std::time::Instant::now();
            let text = stt.transcribe(&samples).await.unwrap();
            println!(
                "LIVE {} -> {:?} in {:.2}s",
                file.file_name().unwrap().to_string_lossy(),
                text,
                started.elapsed().as_secs_f64()
            );
        }
    }

    #[test]
    fn reads_the_transcript() {
        let body = r#"{"text":"  открой файл  "}"#;
        assert_eq!(parse_transcription(200, body).unwrap(), "открой файл");
    }

    #[test]
    fn surfaces_the_provider_error() {
        let body = r#"{"error":{"message":"Invalid API Key","type":"invalid_request_error"}}"#;
        let err = parse_transcription(401, body).unwrap_err().to_string();
        assert!(err.contains("Invalid API Key"), "got: {err}");
    }

    #[test]
    fn names_the_config_key_on_bare_auth_failure() {
        let err = parse_transcription(401, "{}").unwrap_err().to_string();
        assert!(err.contains("groq_api_key"), "got: {err}");
    }

    #[test]
    fn rejects_html_error_pages() {
        let err = parse_transcription(502, "<html>bad gateway</html>")
            .unwrap_err()
            .to_string();
        assert!(err.contains("non-JSON"), "got: {err}");
    }

    #[test]
    fn drops_whisper_hallucinations_from_silence() {
        for text in [
            "Bye",
            "bye.",
            "Thank you.",
            "you",
            "Спасибо за просмотр!",
            "Продолжение следует...",
            "Субтитры сделал DimaTorzok",
            "   ",
            ".",
        ] {
            let body = serde_json::json!({ "text": text }).to_string();
            assert_eq!(
                parse_transcription(200, &body).unwrap(),
                "",
                "did not filter: {text}"
            );
        }
    }

    fn dropped(text: &str) -> bool {
        let body = serde_json::json!({ "text": text }).to_string();
        parse_transcription(200, &body).unwrap().is_empty()
    }

    #[test]
    fn a_transcript_of_only_a_bracketed_tag_is_dropped() {
        for text in [
            "[Скоро]",
            "[Слышен звук от микрофона]",
            "[BLANK_AUDIO]",
            "(стук)",
            "[музыка] (смех)",
            "{noise}",
            "♪ ♪",
        ] {
            assert!(dropped(text), "kept: {text}");
        }
    }

    #[test]
    fn a_transcript_of_only_an_asterisk_tag_is_dropped() {
        for text in ["*смех*", "*звук отверстия*", "*шип*", "*взрыв*", "*кашель*"]
        {
            assert!(dropped(text), "kept: {text}");
        }
    }

    #[test]
    fn a_transcript_without_letters_is_dropped() {
        for text in ["...", "?!", "- -", "♪", "—"] {
            assert!(dropped(text), "kept: {text}");
        }
    }

    #[test]
    fn a_known_hallucination_on_silence_is_dropped() {
        for text in [
            "Thank you for watching!",
            "Спасибо за просмотр.",
            "you",
            "Рахмет",
        ] {
            assert!(dropped(text), "kept: {text}");
        }
    }

    #[test]
    fn a_subtitle_credit_from_whisper_is_dropped() {
        for text in [
            "[Субтитры делал Семен Горбатов]",
            "Субтитры делал Семен Горбатов",
            "Субтитры сделал DimaTorzok",
            "Субтитры создавал Иван Петров",
            "Субтитры подготовил Иван",
            "Субтитры сделаны сообществом Amara.org",
            "Субтитры: Иван Петров",
            "Редактор субтитров А.Семкин Корректор А.Егорова",
            "Корректор А.Кулакова",
            "Продолжение следует...",
            "Спасибо за внимание!",
            "Subtitles by the Amara.org community",
            "Thanks for watching",
            "Иван DimaTorzok",
        ] {
            assert!(dropped(text), "kept: {text}");
        }
    }

    #[test]
    fn a_real_request_containing_a_hallucination_phrase_is_kept() {
        for text in [
            "включи субтитры в видео",
            "спасибо, теперь открой хром",
            "thank you, now open the browser",
            "открой *файл* и закрой",
            "продолжение следует после рекламы, открой сайт",
            "напомни сказать рахмет маме",
        ] {
            assert!(!dropped(text), "dropped: {text}");
        }
    }

    #[test]
    fn a_local_answer_that_is_all_no_speech_and_unsure_is_dropped() {
        let body = r#"{"text":" Привет!","segments":[{"no_speech_prob":0.93,"avg_logprob":-1.5}]}"#;
        let out = super::parse_transcription(&local(LOCAL_ENDPOINT), 200, body).unwrap();
        assert_eq!(out, "");
    }

    #[test]
    fn a_confident_local_answer_is_kept_even_with_a_high_no_speech_figure() {
        let body = r#"{"text":" Привет!","segments":[{"no_speech_prob":0.93,"avg_logprob":-0.2}]}"#;
        let out = super::parse_transcription(&local(LOCAL_ENDPOINT), 200, body).unwrap();
        assert_eq!(out, "Привет!");
    }

    #[test]
    fn a_local_segment_without_a_logprob_is_kept() {
        let body = r#"{"text":" Привет!","segments":[{"no_speech_prob":0.93}]}"#;
        let out = super::parse_transcription(&local(LOCAL_ENDPOINT), 200, body).unwrap();
        assert_eq!(out, "Привет!");
    }

    #[test]
    fn a_proofreader_request_is_not_a_subtitle_credit() {
        assert!(!dropped("корректор, проверь текст"));
        assert!(!dropped("корректор проверь текст"));
        assert!(dropped("Корректор: Иван Петров"));
    }

    #[test]
    fn a_local_answer_with_speech_in_it_is_kept() {
        let body = r#"{"text":" Привет!","segments":[{"text":"Привет!","no_speech_prob":0.07}]}"#;
        let out = super::parse_transcription(&local(LOCAL_ENDPOINT), 200, body).unwrap();
        assert_eq!(out, "Привет!");
    }

    #[test]
    fn the_groq_answer_ignores_no_speech_figures() {
        let body = r#"{"text":"Привет!","segments":[{"no_speech_prob":0.93}]}"#;
        assert_eq!(parse_transcription(200, body).unwrap(), "Привет!");
    }

    #[tokio::test]
    async fn the_local_provider_asks_for_the_verbose_answer() {
        let (url, seen) = stub_server(r#"{"text":"да"}"#).await;
        let stt = Stt::new(local(&url), None).unwrap();
        stt.transcribe(&[0i16; 1600]).await.unwrap();
        assert!(seen.await.unwrap().contains("verbose_json"));
    }

    #[test]
    fn keeps_real_speech_that_merely_looks_short() {
        for text in [
            "да",
            "открой файл",
            "bye bye baby, найди песню",
            "спасибо, теперь удали его",
        ] {
            let body = serde_json::json!({ "text": text }).to_string();
            assert_eq!(
                parse_transcription(200, &body).unwrap(),
                text,
                "wrongly filtered: {text}"
            );
        }
    }

    #[test]
    fn rejects_a_response_without_text() {
        let err = parse_transcription(200, r#"{"duration":1.5}"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("no 'text' field"), "got: {err}");
    }
}
