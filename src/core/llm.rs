use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};

use crate::configs::Config;
use crate::core::json_repair;
use crate::core::task::{AgentResponse, LlmMessage, agent_response_schema};
use crate::error::{JumabekError, JumabekResult};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const ANTHROPIC_VERSION: &str = "2023-06-01";
const ANTHROPIC_THINKING_BUDGET: u32 = 4096;
const AGENT_RESPONSE_TOOL: &str = "agent_response";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Protocol {
    #[default]
    OpenAi,
    Anthropic,
}

impl Protocol {
    pub fn parse(raw: &str) -> Option<Protocol> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "openai" => Some(Protocol::OpenAi),
            "anthropic" | "claude" => Some(Protocol::Anthropic),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Protocol::OpenAi => "openai",
            Protocol::Anthropic => "anthropic",
        }
    }
}

/// How the agent asks the endpoint for a structured answer.
///
/// `Auto` tries a forced tool call, then a JSON-schema response format, then
/// plain prompting, stepping down only when the endpoint refuses or keeps
/// ignoring what was asked. The other values pin the starting point (a refusal
/// still steps down, since the request would fail otherwise).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StructuredOutput {
    #[default]
    Auto,
    Tool,
    JsonSchema,
    Off,
}

impl StructuredOutput {
    pub fn parse(raw: &str) -> Option<StructuredOutput> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "auto" | "true" => Some(StructuredOutput::Auto),
            "tool" | "tools" => Some(StructuredOutput::Tool),
            "json_schema" | "json-schema" | "schema" => Some(StructuredOutput::JsonSchema),
            "off" | "none" | "false" => Some(StructuredOutput::Off),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            StructuredOutput::Auto => "auto",
            StructuredOutput::Tool => "tool",
            StructuredOutput::JsonSchema => "json_schema",
            StructuredOutput::Off => "off",
        }
    }

    fn rank(self) -> u8 {
        match self {
            StructuredOutput::Auto | StructuredOutput::Tool => 0,
            StructuredOutput::JsonSchema => 1,
            StructuredOutput::Off => 2,
        }
    }

    /// The mode actually sent: never `Auto`, and for the anthropic protocol the
    /// forced tool is the only structured path.
    fn first_step(self, protocol: Protocol) -> StructuredOutput {
        match (self, protocol) {
            (StructuredOutput::Off, _) => StructuredOutput::Off,
            (StructuredOutput::JsonSchema, Protocol::OpenAi) => StructuredOutput::JsonSchema,
            _ => StructuredOutput::Tool,
        }
    }

    fn step_down(self, protocol: Protocol) -> StructuredOutput {
        match (self, protocol) {
            (StructuredOutput::Tool | StructuredOutput::Auto, Protocol::OpenAi) => {
                StructuredOutput::JsonSchema
            }
            _ => StructuredOutput::Off,
        }
    }
}

impl serde::Serialize for StructuredOutput {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.id())
    }
}

impl<'de> serde::Deserialize<'de> for StructuredOutput {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;

        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Flag(bool),
            Text(String),
        }

        match Raw::deserialize(deserializer)? {
            Raw::Flag(true) => Ok(StructuredOutput::Auto),
            Raw::Flag(false) => Ok(StructuredOutput::Off),
            Raw::Text(text) => StructuredOutput::parse(&text).ok_or_else(|| {
                D::Error::custom(format!(
                    "structured_output must be auto, tool, json_schema or off, not '{}'",
                    text
                ))
            }),
        }
    }
}

/// After this many answers in a row that came back unreadable although the
/// endpoint accepted the structured parameters, the client stops sending them.
const IGNORED_LIMIT: u32 = 6;

#[derive(Debug, Clone, Copy, Default)]
struct Capability {
    floor: Option<StructuredOutput>,
    ignored: u32,
}

#[derive(Clone)]
pub struct LlmClient {
    http: reqwest::Client,
    max_retries: u32,
    initial_delay_ms: u64,
    cache_markers: std::sync::Arc<std::sync::atomic::AtomicBool>,
    streaming: std::sync::Arc<std::sync::atomic::AtomicBool>,
    capabilities: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Capability>>>,
}

#[derive(Debug, Clone)]
pub struct RequestTarget {
    pub protocol: Protocol,
    pub model: String,
    pub endpoint: String,
    pub api_key: String,
    pub reasoning_effort: String,
    pub structured_output: StructuredOutput,
    pub max_tokens: u32,
}

impl RequestTarget {
    pub fn global(config: &Config) -> Self {
        let protocol = Protocol::parse(&config.llm.protocol).unwrap_or_default();
        RequestTarget {
            protocol,
            model: config.llm.model.clone(),
            endpoint: chat_endpoint(&config.llm.base_uri, protocol),
            api_key: config.api_key.clone(),
            reasoning_effort: config.llm.reasoning_effort.trim().to_string(),
            structured_output: config.llm.structured_output,
            max_tokens: config.llm.max_tokens,
        }
    }

    /// Host of the endpoint, for diagnostics. Never includes credentials.
    pub fn host(&self) -> String {
        let rest = self
            .endpoint
            .split_once("://")
            .map(|(_, rest)| rest)
            .unwrap_or(&self.endpoint);
        let authority = rest.split('/').next().unwrap_or(rest);
        authority
            .rsplit('@')
            .next()
            .unwrap_or(authority)
            .to_string()
    }
}

#[derive(Debug)]
pub struct LlmReply {
    pub response: AgentResponse,
    pub raw_content: String,
    pub usage: Option<crate::core::usage::Usage>,
    pub plain_text: bool,
}

/// An answer the client could not turn into an agent response, with what is
/// needed to inspect or salvage it.
#[derive(Debug)]
pub struct Failed {
    pub error: JumabekError,
    pub raw: Option<String>,
    pub mode: &'static str,
}

impl From<JumabekError> for Failed {
    fn from(error: JumabekError) -> Self {
        Failed {
            error,
            raw: None,
            mode: "",
        }
    }
}

#[derive(Debug)]
pub struct Answer {
    pub content: String,
    pub usage: Option<crate::core::usage::Usage>,
    pub via_tool: bool,
    pub mode: StructuredOutput,
}

pub type Watcher = tokio::sync::mpsc::UnboundedSender<String>;

impl LlmClient {
    pub fn new(config: &Config) -> JumabekResult<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(config.llm.request_timeout_sec))
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|e| JumabekError::InternalError(format!("cannot build http client: {}", e)))?;

        Ok(LlmClient {
            http,
            max_retries: config.llm.retry_max_retries.max(1),
            initial_delay_ms: config.llm.retry_initial_delay_ms,
            cache_markers: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            streaming: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            capabilities: std::sync::Arc::default(),
        })
    }

    /// The structured-output mode that will be sent next to this endpoint and
    /// model: the configured starting point, lowered by whatever the endpoint
    /// has already refused or ignored.
    pub fn mode_for(&self, target: &RequestTarget) -> StructuredOutput {
        let start = target.structured_output.first_step(target.protocol);
        let floor = self
            .capabilities
            .lock()
            .ok()
            .and_then(|seen| seen.get(&structured_key(target)).and_then(|c| c.floor));

        match floor {
            Some(floor) if floor.rank() > start.rank() => floor,
            _ => start,
        }
    }

    fn remember_mode(&self, target: &RequestTarget, mode: StructuredOutput) {
        if let Ok(mut seen) = self.capabilities.lock() {
            let entry = seen.entry(structured_key(target)).or_default();
            entry.floor = Some(mode);
            entry.ignored = 0;
        }
    }

    fn judge_structured(&self, target: &RequestTarget, answer: &Answer, readable: bool) {
        if answer.mode == StructuredOutput::Off {
            return;
        }

        let Ok(mut seen) = self.capabilities.lock() else {
            return;
        };
        let entry = seen.entry(structured_key(target)).or_default();

        if readable || answer.via_tool {
            entry.ignored = 0;
            return;
        }

        entry.ignored += 1;
        let give_up =
            target.structured_output == StructuredOutput::Auto && entry.ignored >= IGNORED_LIMIT;
        drop(seen);

        if give_up {
            self.remember_mode(target, answer.mode.step_down(target.protocol));
        }
    }

    pub async fn ask_as(
        &self,
        messages: &[LlmMessage],
        target: &RequestTarget,
    ) -> Result<LlmReply, Failed> {
        self.ask_watched(messages, target, None).await
    }

    pub async fn ask_watched(
        &self,
        messages: &[LlmMessage],
        target: &RequestTarget,
        watcher: Option<Watcher>,
    ) -> Result<LlmReply, Failed> {
        let answer = self.request(messages, target, watcher).await?;

        match parse_agent_response(&answer.content) {
            Ok(response) => {
                self.judge_structured(target, &answer, true);
                Ok(LlmReply {
                    response,
                    raw_content: json_repair::extract_json_payload(&answer.content),
                    usage: answer.usage,
                    plain_text: false,
                })
            }
            Err(error) => {
                self.judge_structured(target, &answer, false);
                Err(Failed {
                    error,
                    raw: Some(answer.content),
                    mode: answer.mode.id(),
                })
            }
        }
    }

    pub async fn complete(
        &self,
        system: &str,
        user: &str,
        target: &RequestTarget,
    ) -> JumabekResult<String> {
        let messages = vec![
            LlmMessage::new("system", system),
            LlmMessage::new("user", user),
        ];
        let mut plain = target.clone();
        plain.structured_output = StructuredOutput::Off;
        Ok(self.request(&messages, &plain, None).await?.content)
    }

    async fn request(
        &self,
        messages: &[LlmMessage],
        target: &RequestTarget,
        watcher: Option<Watcher>,
    ) -> JumabekResult<Answer> {
        let mut marking = self
            .cache_markers
            .load(std::sync::atomic::Ordering::Relaxed);
        let mut flowing = self.streaming.load(std::sync::atomic::Ordering::Relaxed);
        let mut target = target.clone();
        target.structured_output = self.mode_for(&target);
        let mut stepped = false;
        let mut body = self.body_for(messages, &target, marking, flowing);

        let mut last_error = JumabekError::LlmUnavailable("no attempt was made".to_string());
        let mut attempt = 0;

        while attempt < self.max_retries {
            let outcome = if flowing {
                self.attempt_streaming(&body, &target, watcher.as_ref())
                    .await
            } else {
                self.attempt(&body, &target).await
            };

            match outcome {
                Ok(answer) => {
                    if stepped {
                        self.remember_mode(&target, target.structured_output);
                    }
                    return Ok(answer);
                }
                Err(AttemptError::Fatal(e))
                    if marking
                        && refused_the_marker(&e)
                        && (mentions_cache_control(&e) || !refused_structured_output(&e)) =>
                {
                    self.cache_markers
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                    marking = false;
                    body = self.body_for(messages, &target, false, flowing);
                    last_error = e;
                    continue;
                }
                Err(AttemptError::Fatal(e)) if flowing && refused_the_flow(&e) => {
                    self.streaming
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                    flowing = false;
                    body = self.body_for(messages, &target, marking, false);
                    last_error = e;
                    continue;
                }
                Err(AttemptError::Fatal(e))
                    if target.structured_output != StructuredOutput::Off
                        && refused_structured_output(&e) =>
                {
                    target.structured_output = target.structured_output.step_down(target.protocol);
                    stepped = true;
                    body = self.body_for(messages, &target, marking, flowing);
                    last_error = e;
                    continue;
                }
                Err(AttemptError::Fatal(e)) => return Err(e),
                Err(AttemptError::Retryable(e)) => last_error = e,
            }

            attempt += 1;
            if attempt < self.max_retries {
                let delay = Duration::from_millis(self.initial_delay_ms * attempt as u64);
                tokio::time::sleep(delay).await;
            }
        }

        Err(last_error)
    }

    fn body_for(
        &self,
        messages: &[LlmMessage],
        target: &RequestTarget,
        mark_cache: bool,
        flowing: bool,
    ) -> serde_json::Value {
        let mut body = match target.protocol {
            Protocol::OpenAi => build_openai_body(messages, target, mark_cache),
            Protocol::Anthropic => build_anthropic_body(messages, target, mark_cache),
        };
        body["stream"] = serde_json::Value::Bool(flowing);
        body
    }

    async fn attempt_streaming(
        &self,
        body: &serde_json::Value,
        target: &RequestTarget,
        watcher: Option<&Watcher>,
    ) -> Result<Answer, AttemptError> {
        use futures::StreamExt;

        let response = self.send(body, target).await?;
        let status = response.status();

        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(classify_status(status, &text));
        }

        let mut assembler = crate::core::stream::Assembler::new(target.protocol);
        let mut chunks = response.bytes_stream();
        let mut whole_body = String::new();

        while let Some(chunk) = chunks.next().await {
            let chunk = chunk.map_err(|e| {
                AttemptError::Retryable(JumabekError::LlmUnavailable(format!(
                    "the answer stopped part way through: {}",
                    e
                )))
            })?;

            let text = String::from_utf8_lossy(&chunk).to_string();
            whole_body.push_str(&text);

            if let Some(fresh) = assembler.feed(&text)
                && let Some(watcher) = watcher
            {
                let _ = watcher.send(fresh);
            }
        }

        if !assembler.saw_any_events() {
            let (content, via_tool) =
                extract_answer(&whole_body, target.protocol).map_err(AttemptError::Retryable)?;

            if let Some(watcher) = watcher
                && let Some(message) = crate::core::stream::visible_message(&content)
            {
                let _ = watcher.send(message);
            }

            return Ok(Answer {
                content,
                usage: crate::core::usage::parse(&whole_body),
                via_tool,
                mode: target.structured_output,
            });
        }

        let finished = assembler.saw_the_end();
        let via_tool = assembler.used_tool();
        let (content, usage) = assembler.finish();

        if content.trim().is_empty() {
            return Err(AttemptError::Retryable(JumabekError::LlmInvalidResponse(
                "the model streamed nothing back".to_string(),
            )));
        }

        if !finished {
            return Err(AttemptError::Retryable(JumabekError::LlmInvalidResponse(
                format!(
                    "the answer was cut off after {} characters with no end marker",
                    content.chars().count()
                ),
            )));
        }

        Ok(Answer {
            content,
            usage,
            via_tool,
            mode: target.structured_output,
        })
    }

    async fn send(
        &self,
        body: &serde_json::Value,
        target: &RequestTarget,
    ) -> Result<reqwest::Response, AttemptError> {
        let mut request = self
            .http
            .post(&target.endpoint)
            .header(CONTENT_TYPE, "application/json");

        request = match target.protocol {
            Protocol::OpenAi => {
                if target.api_key.is_empty() {
                    request
                } else {
                    request.header(AUTHORIZATION, format!("Bearer {}", target.api_key))
                }
            }
            Protocol::Anthropic => {
                let key = if target.api_key.is_empty() {
                    "ollama"
                } else {
                    target.api_key.as_str()
                };
                request
                    .header("x-api-key", key)
                    .header("anthropic-version", ANTHROPIC_VERSION)
            }
        };

        request.json(body).send().await.map_err(|e| {
            if e.is_timeout() {
                AttemptError::Retryable(JumabekError::LlmTimeout(e.to_string()))
            } else {
                AttemptError::Retryable(JumabekError::LlmUnavailable(format!(
                    "{} — nothing is answering at {}. Check that the endpoint is running \
                     and that [llm].base_uri points at it.",
                    e, target.endpoint
                )))
            }
        })
    }

    async fn attempt(
        &self,
        body: &serde_json::Value,
        target: &RequestTarget,
    ) -> Result<Answer, AttemptError> {
        let mut request = self
            .http
            .post(&target.endpoint)
            .header(CONTENT_TYPE, "application/json");

        request = match target.protocol {
            Protocol::OpenAi => {
                if target.api_key.is_empty() {
                    request
                } else {
                    request.header(AUTHORIZATION, format!("Bearer {}", target.api_key))
                }
            }
            Protocol::Anthropic => {
                let key = if target.api_key.is_empty() {
                    "ollama"
                } else {
                    target.api_key.as_str()
                };
                request
                    .header("x-api-key", key)
                    .header("anthropic-version", ANTHROPIC_VERSION)
            }
        };

        let response = request.json(body).send().await.map_err(|e| {
            if e.is_timeout() {
                AttemptError::Retryable(JumabekError::LlmTimeout(e.to_string()))
            } else {
                AttemptError::Retryable(JumabekError::LlmUnavailable(format!(
                    "{} — nothing is answering at {}. Check that the endpoint is running \
                         and that [llm].base_uri points at it.",
                    e, target.endpoint
                )))
            }
        })?;

        let status = response.status();
        let text = response.text().await.map_err(|e| {
            AttemptError::Retryable(JumabekError::LlmUnavailable(format!(
                "cannot read response body: {}",
                e
            )))
        })?;

        if !status.is_success() {
            return Err(classify_status(status, &text));
        }

        let usage = crate::core::usage::parse(&text);
        let (content, via_tool) =
            extract_answer(&text, target.protocol).map_err(AttemptError::Fatal)?;

        Ok(Answer {
            content,
            usage,
            via_tool,
            mode: target.structured_output,
        })
    }
}

fn last_stable(messages: &[LlmMessage]) -> Option<usize> {
    messages.iter().rposition(|m| m.stable)
}

fn build_openai_body(
    messages: &[LlmMessage],
    target: &RequestTarget,
    mark_cache: bool,
) -> serde_json::Value {
    let breakpoint = if mark_cache {
        last_stable(messages)
    } else {
        None
    };

    let wire: Vec<serde_json::Value> = messages
        .iter()
        .enumerate()
        .map(|(at, m)| {
            if Some(at) == breakpoint {
                serde_json::json!({
                    "role": m.role,
                    "content": [{
                        "type": "text",
                        "text": m.content,
                        "cache_control": { "type": "ephemeral" }
                    }]
                })
            } else {
                serde_json::json!({ "role": m.role, "content": m.content })
            }
        })
        .collect();

    let mut body = serde_json::json!({
        "model": target.model,
        "messages": wire,
        "stream": false,
    });

    if !target.reasoning_effort.is_empty() {
        body["reasoning_effort"] = serde_json::Value::String(target.reasoning_effort.clone());
    }

    match target.structured_output {
        StructuredOutput::Auto | StructuredOutput::Tool => {
            body["tools"] = serde_json::json!([{
                "type": "function",
                "function": {
                    "name": AGENT_RESPONSE_TOOL,
                    "description": "Send your answer for this turn. Every reply goes through this function.",
                    "parameters": agent_response_schema()
                }
            }]);
            body["tool_choice"] = serde_json::json!({
                "type": "function",
                "function": { "name": AGENT_RESPONSE_TOOL }
            });
        }
        StructuredOutput::JsonSchema => {
            body["response_format"] = serde_json::json!({
                "type": "json_schema",
                "json_schema": {
                    "name": AGENT_RESPONSE_TOOL,
                    "schema": agent_response_schema(),
                    "strict": true
                }
            });
        }
        StructuredOutput::Off => {}
    }

    body
}

fn build_anthropic_body(
    messages: &[LlmMessage],
    target: &RequestTarget,
    mark_cache: bool,
) -> serde_json::Value {
    let system: Vec<&LlmMessage> = messages.iter().filter(|m| m.role == "system").collect();
    let cut = if mark_cache {
        system.iter().rposition(|m| m.stable)
    } else {
        None
    };
    let rest: Vec<serde_json::Value> = messages
        .iter()
        .filter(|m| m.role != "system")
        .map(|m| serde_json::json!({ "role": m.role, "content": m.content }))
        .collect();

    let mut body = serde_json::json!({
        "model": target.model,
        "messages": rest,
        "max_tokens": target.max_tokens,
        "stream": false,
    });

    if !system.is_empty() {
        body["system"] = serde_json::Value::Array(
            system
                .iter()
                .enumerate()
                .map(|(at, m)| {
                    let mut block = serde_json::json!({ "type": "text", "text": m.content });
                    if Some(at) == cut {
                        block["cache_control"] = serde_json::json!({ "type": "ephemeral" });
                    }
                    block
                })
                .collect(),
        );
    }

    match target.reasoning_effort.as_str() {
        "" => {}
        "none" => body["thinking"] = serde_json::json!({ "type": "disabled" }),
        _ => {
            body["thinking"] = serde_json::json!({
                "type": "enabled",
                "budget_tokens": ANTHROPIC_THINKING_BUDGET
            })
        }
    }

    if target.structured_output != StructuredOutput::Off {
        body["tools"] = serde_json::json!([{
            "name": AGENT_RESPONSE_TOOL,
            "input_schema": agent_response_schema()
        }]);
        body["tool_choice"] = serde_json::json!({ "type": "tool", "name": AGENT_RESPONSE_TOOL });
    }

    body
}

fn structured_key(target: &RequestTarget) -> String {
    format!("{}|{}", target.endpoint, target.model)
}

fn refused_structured_output(error: &JumabekError) -> bool {
    let text = error.to_string().to_lowercase();

    const TOO_LONG: [&str; 8] = [
        "context length",
        "context_length",
        "maximum context",
        "reduce the length",
        "too many tokens",
        "prompt is too long",
        "token limit",
        "context window",
    ];
    if TOO_LONG.iter().any(|phrase| text.contains(phrase)) {
        return false;
    }

    const NAMED: [&str; 7] = [
        "response_format",
        "json_schema",
        "structured output",
        "structured_output",
        "tool_choice",
        "oneof",
        "unknown name",
    ];
    if NAMED.iter().any(|word| text.contains(word)) {
        return true;
    }

    const MESSAGE_SHAPE: [&str; 3] = ["messages.", "input should be", "valid string"];
    if MESSAGE_SHAPE.iter().any(|word| text.contains(word)) {
        return false;
    }

    const COMPLAINT: [&str; 7] = [
        "not supported",
        "unsupported",
        "does not support",
        "invalid",
        "unknown",
        "not allowed",
        "unrecognized",
    ];
    ["tool", "function", "schema"]
        .iter()
        .any(|word| text.contains(word))
        && COMPLAINT.iter().any(|word| text.contains(word))
}

fn mentions_cache_control(error: &JumabekError) -> bool {
    error.to_string().to_lowercase().contains("cache_control")
}

fn refused_the_flow(error: &JumabekError) -> bool {
    error.to_string().to_lowercase().contains("stream")
}

fn refused_the_marker(error: &JumabekError) -> bool {
    let text = error.to_string().to_lowercase();
    text.contains("cache_control")
        || text.contains("content")
            && (text.contains("400") || text.contains("invalid") || text.contains("unsupported"))
}

enum AttemptError {
    Retryable(JumabekError),
    Fatal(JumabekError),
}

fn api_root(base_uri: &str) -> String {
    let mut base = base_uri.trim().trim_end_matches('/');

    for suffix in ["/chat/completions", "/messages", "/api/chat", "/chat"] {
        base = base.trim_end_matches(suffix);
    }

    format!("{}/v1", base.trim_end_matches("/v1"))
}

pub fn chat_endpoint(base_uri: &str, protocol: Protocol) -> String {
    let root = api_root(base_uri);
    match protocol {
        Protocol::OpenAi => format!("{}/chat/completions", root),
        Protocol::Anthropic => format!("{}/messages", root),
    }
}

pub fn models_endpoint(base_uri: &str) -> String {
    format!("{}/models", api_root(base_uri))
}

fn classify_status(status: StatusCode, body: &str) -> AttemptError {
    let detail = summarise_error_body(body);

    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            AttemptError::Fatal(JumabekError::LlmUnavailable(format!(
                "{} — check the API key; enter a new one with /secret set llm \
                 (or: jumabek secret set llm): {}",
                status, detail
            )))
        }
        StatusCode::NOT_FOUND => AttemptError::Fatal(JumabekError::LlmUnavailable(format!(
            "{} — wrong base_uri or model: {}",
            status, detail
        ))),
        StatusCode::TOO_MANY_REQUESTS => AttemptError::Retryable(JumabekError::LlmUnavailable(
            format!("{} — rate limited: {}", status, detail),
        )),
        s if s.is_server_error() => AttemptError::Retryable(JumabekError::LlmUnavailable(format!(
            "{} — provider error: {}",
            status, detail
        ))),
        _ => AttemptError::Fatal(JumabekError::LlmUnavailable(format!(
            "{}: {}",
            status, detail
        ))),
    }
}

fn summarise_error_body(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return "<empty body>".to_string();
    }

    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        for path in [["error", "message"], ["message", ""], ["detail", ""]] {
            let found = if path[1].is_empty() {
                value.get(path[0]).and_then(|v| v.as_str())
            } else {
                value
                    .get(path[0])
                    .and_then(|v| v.get(path[1]))
                    .and_then(|v| v.as_str())
            };
            if let Some(text) = found {
                return text.to_string();
            }
        }
    }

    trimmed.chars().take(300).collect()
}

fn extract_answer(body: &str, protocol: Protocol) -> JumabekResult<(String, bool)> {
    let raw: serde_json::Value = serde_json::from_str(body).map_err(|e| {
        JumabekError::LlmInvalidResponse(format!(
            "provider returned non-JSON: {} — body starts with: {}",
            e,
            body.chars().take(200).collect::<String>()
        ))
    })?;

    match protocol {
        Protocol::OpenAi => extract_openai_content(&raw, body),
        Protocol::Anthropic => extract_anthropic_content(&raw, body),
    }
}

fn extract_openai_content(raw: &serde_json::Value, body: &str) -> JumabekResult<(String, bool)> {
    let choices = raw.get("choices").and_then(|c| c.as_array());
    let Some(choices) = choices else {
        return Err(JumabekError::LlmInvalidResponse(format!(
            "response has no 'choices' array: {}",
            body.chars().take(300).collect::<String>()
        )));
    };

    let Some(first) = choices.first() else {
        return Err(JumabekError::LlmInvalidResponse(
            "response contains an empty 'choices' array".to_string(),
        ));
    };

    let tool_arguments = first
        .get("message")
        .and_then(|m| m.get("tool_calls"))
        .and_then(|calls| calls.as_array())
        .and_then(|calls| calls.first())
        .and_then(|call| call.get("function"))
        .and_then(|f| f.get("arguments"))
        .and_then(|a| match a {
            serde_json::Value::String(text) => Some(text.clone()),
            serde_json::Value::Object(_) => Some(a.to_string()),
            _ => None,
        });

    if let Some(arguments) = tool_arguments
        && !arguments.trim().is_empty()
    {
        return Ok((arguments, true));
    }

    let content = first
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .unwrap_or("");

    if !content.trim().is_empty() {
        return Ok((content.to_string(), false));
    }

    let finish_reason = first
        .get("finish_reason")
        .and_then(|f| f.as_str())
        .unwrap_or("unknown");
    Err(JumabekError::LlmInvalidResponse(format!(
        "model returned empty content (finish_reason: {})",
        finish_reason
    )))
}

fn extract_anthropic_content(raw: &serde_json::Value, body: &str) -> JumabekResult<(String, bool)> {
    let blocks = raw.get("content").and_then(|c| c.as_array());
    let Some(blocks) = blocks else {
        return Err(JumabekError::LlmInvalidResponse(format!(
            "response has no 'content' array: {}",
            body.chars().take(300).collect::<String>()
        )));
    };

    let tool_use = blocks
        .iter()
        .find(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_use"));

    if let Some(block) = tool_use {
        let input = block
            .get("input")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        return serde_json::to_string(&input)
            .map(|text| (text, true))
            .map_err(|e| {
                JumabekError::LlmInvalidResponse(format!("cannot encode tool_use input: {}", e))
            });
    }

    let text = blocks
        .iter()
        .find(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
        .and_then(|b| b.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("");

    if text.trim().is_empty() {
        let stop_reason = raw
            .get("stop_reason")
            .and_then(|s| s.as_str())
            .unwrap_or("unknown");
        return Err(JumabekError::LlmInvalidResponse(format!(
            "model returned empty content (stop_reason: {})",
            stop_reason
        )));
    }

    Ok((text.to_string(), false))
}

/// A model that ignored the structured format and just answered in prose:
/// the text becomes the final reply, so the user still gets it.
pub fn plain_text_answer(content: &str) -> Option<AgentResponse> {
    let message = json_repair::plain_prose(content)?;
    Some(AgentResponse {
        message,
        is_done: true,
        actions: Vec::new(),
        topic_changed: None,
        lang: None,
    })
}

pub fn parse_agent_response(content: &str) -> JumabekResult<AgentResponse> {
    let payload = json_repair::extract_json_payload(content);

    if let Ok(response) = serde_json::from_str::<AgentResponse>(&payload) {
        return Ok(response);
    }

    let mended = json_repair::repair_escapes(&payload);
    if mended != payload
        && let Ok(response) = serde_json::from_str::<AgentResponse>(&mended)
    {
        return Ok(response);
    }

    serde_json::from_str::<AgentResponse>(&payload).map_err(|e| {
        if json_repair::looks_truncated(content) {
            return JumabekError::ParseError(format!(
                "response looks truncated (unclosed JSON), the model probably hit its output limit: {}",
                e
            ));
        }

        JumabekError::ParseError(format!(
            "cannot read the answer as an agent response: {} — got: {}",
            e,
            payload.chars().take(400).collect::<String>()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::task::ActionType;

    #[test]
    fn every_way_a_server_documents_its_address_lands_on_one_openai_endpoint() {
        assert_eq!(
            chat_endpoint("http://localhost:20128/api", Protocol::OpenAi),
            "http://localhost:20128/api/v1/chat/completions"
        );
        assert_eq!(
            chat_endpoint("http://localhost:11434/v1", Protocol::OpenAi),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            chat_endpoint("http://localhost:1234/v1/", Protocol::OpenAi),
            "http://localhost:1234/v1/chat/completions"
        );
        assert_eq!(
            chat_endpoint("http://localhost:11434", Protocol::OpenAi),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            chat_endpoint(
                "https://api.example.com/v1/chat/completions",
                Protocol::OpenAi
            ),
            "https://api.example.com/v1/chat/completions"
        );
    }

    #[test]
    fn anthropic_protocol_lands_on_the_messages_endpoint() {
        assert_eq!(
            chat_endpoint("http://localhost:11434", Protocol::Anthropic),
            "http://localhost:11434/v1/messages"
        );
        assert_eq!(
            chat_endpoint("http://localhost:11434/v1/messages", Protocol::Anthropic),
            "http://localhost:11434/v1/messages"
        );
    }

    #[test]
    fn protocol_parses_the_names_a_config_might_use() {
        assert_eq!(Protocol::parse(""), Some(Protocol::OpenAi));
        assert_eq!(Protocol::parse("openai"), Some(Protocol::OpenAi));
        assert_eq!(Protocol::parse("Anthropic"), Some(Protocol::Anthropic));
        assert_eq!(Protocol::parse("claude"), Some(Protocol::Anthropic));
        assert_eq!(Protocol::parse("ollama-native"), None);
    }

    #[test]
    fn doctor_probes_the_same_place_the_agent_posts_to() {
        for base in [
            "http://localhost:20128/api",
            "http://localhost:11434/v1",
            "http://localhost:11434",
            "https://api.example.com/v1/chat/completions",
        ] {
            let chat = chat_endpoint(base, Protocol::OpenAi);
            let models = models_endpoint(base);

            assert_eq!(
                chat.trim_end_matches("/chat/completions"),
                models.trim_end_matches("/models"),
                "doctor would report an endpoint the agent never talks to, for {base}"
            );
        }
    }

    fn body_with(content: &str) -> String {
        serde_json::json!({
            "choices": [{ "message": { "role": "assistant", "content": content } }]
        })
        .to_string()
    }

    #[test]
    fn reads_content_out_of_envelope() {
        let body = body_with(r#"{"message":"ok","is_done":true,"actions":[]}"#);
        assert!(
            extract_content(&body, Protocol::OpenAi)
                .unwrap()
                .contains("\"ok\"")
        );
    }

    #[test]
    fn rejects_error_envelope_instead_of_returning_empty() {
        let body = r#"{"error":{"message":"invalid api key","type":"auth_error"}}"#;
        let err = extract_content(body, Protocol::OpenAi).unwrap_err();
        assert!(matches!(err, JumabekError::LlmInvalidResponse(_)));
    }

    #[test]
    fn reports_empty_content_with_finish_reason() {
        let body = serde_json::json!({
            "choices": [{ "message": { "content": "" }, "finish_reason": "length" }]
        })
        .to_string();
        let err = extract_content(&body, Protocol::OpenAi)
            .unwrap_err()
            .to_string();
        assert!(err.contains("length"), "got: {err}");
    }

    #[test]
    fn falls_back_to_tool_calls_when_content_is_empty() {
        let body = serde_json::json!({
            "choices": [{
                "message": {
                    "content": "",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {
                            "name": "container.exec",
                            "arguments": "{\"message\":\"hi\",\"is_done\":true,\"actions\":[]}"
                        }
                    }]
                },
                "finish_reason": "tool_calls"
            }]
        })
        .to_string();

        let content = extract_content(&body, Protocol::OpenAi).unwrap();
        assert_eq!(content, r#"{"message":"hi","is_done":true,"actions":[]}"#);
    }

    #[test]
    fn empty_tool_calls_still_reports_finish_reason() {
        let body = serde_json::json!({
            "choices": [{ "message": { "content": "", "tool_calls": [] }, "finish_reason": "tool_calls" }]
        })
        .to_string();

        let err = extract_content(&body, Protocol::OpenAi)
            .unwrap_err()
            .to_string();
        assert!(err.contains("tool_calls"), "got: {err}");
    }

    #[test]
    fn anthropic_content_prefers_a_tool_use_block() {
        let body = serde_json::json!({
            "content": [
                { "type": "text", "text": "ignored" },
                { "type": "tool_use", "name": "agent_response", "input": {"message": "hi", "is_done": true, "actions": []} }
            ]
        })
        .to_string();
        let content = extract_content(&body, Protocol::Anthropic).unwrap();
        assert!(content.contains("\"is_done\":true"));
    }

    #[test]
    fn anthropic_content_falls_back_to_a_text_block() {
        let body = serde_json::json!({
            "content": [{ "type": "text", "text": "{\"message\":\"hi\"}" }]
        })
        .to_string();
        assert_eq!(
            extract_content(&body, Protocol::Anthropic).unwrap(),
            r#"{"message":"hi"}"#
        );
    }

    #[test]
    fn anthropic_reports_empty_content_with_stop_reason() {
        let body = serde_json::json!({
            "content": [{ "type": "text", "text": "" }],
            "stop_reason": "max_tokens"
        })
        .to_string();
        let err = extract_content(&body, Protocol::Anthropic)
            .unwrap_err()
            .to_string();
        assert!(err.contains("max_tokens"), "got: {err}");
    }

    fn extract_content(body: &str, protocol: Protocol) -> JumabekResult<String> {
        super::extract_answer(body, protocol).map(|(content, _)| content)
    }

    fn target(protocol: Protocol) -> RequestTarget {
        RequestTarget {
            protocol,
            model: "test-model".to_string(),
            endpoint: "http://localhost/x".to_string(),
            api_key: String::new(),
            reasoning_effort: String::new(),
            structured_output: StructuredOutput::Off,
            max_tokens: 8192,
        }
    }

    #[test]
    fn anthropic_body_moves_system_out_of_messages_and_always_sets_max_tokens() {
        let messages = vec![
            LlmMessage::new("system", "you are jumabek"),
            LlmMessage::new("user", "hi"),
        ];

        let body = build_anthropic_body(&messages, &target(Protocol::Anthropic), false);

        assert_eq!(body["system"][0]["text"], "you are jumabek");
        assert_eq!(body["max_tokens"], 8192);
        assert_eq!(body["messages"].as_array().unwrap().len(), 1);
        assert_eq!(body["messages"][0]["role"], "user");
    }

    fn turn(volatile: &str) -> Vec<LlmMessage> {
        vec![
            LlmMessage::new("system", "the standing instructions").unchanging(),
            LlmMessage::new("system", "pinned: the user is called Aibar").unchanging(),
            LlmMessage::new("system", format!("fetched for this turn: {}", volatile)),
            LlmMessage::new("user", format!("please do {}", volatile)),
        ]
    }

    #[test]
    fn the_cache_is_cut_after_the_last_stable_block_on_the_anthropic_path() {
        let body = build_anthropic_body(&turn("a"), &target(Protocol::Anthropic), true);
        let system = body["system"].as_array().expect("system should be blocks");

        assert_eq!(system.len(), 3);
        assert!(system[0].get("cache_control").is_none());
        assert_eq!(system[1]["cache_control"]["type"], "ephemeral");
        assert!(
            system[2].get("cache_control").is_none(),
            "the marker sat after the part that changes every turn, so it can never hit"
        );
    }

    #[test]
    fn the_cache_is_cut_after_the_last_stable_message_on_the_openai_path() {
        let body = build_openai_body(&turn("a"), &target(Protocol::OpenAi), true);
        let sent = body["messages"].as_array().unwrap();

        assert!(sent[0]["content"].is_string());
        assert_eq!(sent[1]["content"][0]["cache_control"]["type"], "ephemeral");
        assert!(
            sent[2]["content"].is_string(),
            "a message that changes every turn was wrapped as if it were cacheable"
        );
    }

    #[test]
    fn the_cached_prefix_is_byte_identical_between_turns_that_share_it() {
        let first = build_anthropic_body(&turn("one thing"), &target(Protocol::Anthropic), true);
        let second = build_anthropic_body(&turn("another"), &target(Protocol::Anthropic), true);

        let prefix = |body: &serde_json::Value| {
            let blocks = body["system"].as_array().unwrap();
            let cut = blocks
                .iter()
                .position(|b| b.get("cache_control").is_some())
                .expect("nothing was marked");
            serde_json::to_string(&blocks[..=cut]).unwrap()
        };

        assert_eq!(
            prefix(&first),
            prefix(&second),
            "the cached prefix changed between turns, so every turn is a cache miss"
        );
        assert_ne!(first["system"], second["system"], "the test proved nothing");
    }

    #[test]
    fn the_openai_cached_prefix_is_byte_identical_between_turns_too() {
        let prefix = |volatile: &str| {
            let body = build_openai_body(&turn(volatile), &target(Protocol::OpenAi), true);
            let sent = body["messages"].as_array().unwrap().clone();
            let cut = sent
                .iter()
                .position(|m| {
                    m["content"]
                        .get(0)
                        .and_then(|c| c.get("cache_control"))
                        .is_some()
                })
                .expect("nothing was marked");
            serde_json::to_string(&sent[..=cut]).unwrap()
        };

        assert_eq!(prefix("one thing"), prefix("another"));
    }

    #[test]
    fn nothing_is_marked_when_the_endpoint_has_already_refused_the_marker() {
        let body = build_anthropic_body(&turn("a"), &target(Protocol::Anthropic), false);
        assert!(
            body["system"]
                .as_array()
                .unwrap()
                .iter()
                .all(|b| b.get("cache_control").is_none())
        );

        let plain = build_openai_body(&turn("a"), &target(Protocol::OpenAi), false);
        assert!(
            plain["messages"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["content"].is_string())
        );
    }

    #[test]
    fn a_turn_with_nothing_stable_in_it_is_sent_unmarked() {
        let messages = vec![LlmMessage::new("user", "hi")];
        let body = build_openai_body(&messages, &target(Protocol::OpenAi), true);

        assert!(body["messages"][0]["content"].is_string());
    }

    #[test]
    fn an_endpoint_complaining_about_cache_control_makes_us_stop_sending_it() {
        assert!(refused_the_marker(&JumabekError::LlmUnavailable(
            "400 — unknown field cache_control".to_string()
        )));
        assert!(!refused_the_marker(&JumabekError::LlmUnavailable(
            "401 — bad api key".to_string()
        )));
        assert!(!refused_the_marker(&JumabekError::LlmTimeout(
            "took too long".to_string()
        )));
    }

    #[test]
    fn anthropic_structured_output_forces_the_agent_response_tool() {
        let mut t = target(Protocol::Anthropic);
        t.structured_output = StructuredOutput::Auto;
        let body = build_anthropic_body(&[], &t, false);

        assert_eq!(body["tool_choice"]["name"], "agent_response");
        assert_eq!(body["tools"][0]["name"], "agent_response");
    }

    #[test]
    fn an_error_naming_the_response_format_is_a_structured_output_refusal() {
        assert!(refused_structured_output(&JumabekError::LlmUnavailable(
            "400 Bad Request: response_format is not supported".to_string()
        )));
        assert!(refused_structured_output(&JumabekError::LlmUnavailable(
            "422: Structured Output is unavailable for this model".to_string()
        )));
        assert!(!refused_structured_output(&JumabekError::LlmUnavailable(
            "401 — bad api key".to_string()
        )));
    }

    type Seen = std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>;

    async fn serving(
        handle: impl Fn(&serde_json::Value) -> (u16, serde_json::Value) + Send + Sync + 'static,
    ) -> (String, Seen) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen: Seen = Default::default();
        let noted = std::sync::Arc::clone(&seen);
        let handle = std::sync::Arc::new(handle);

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let noted = std::sync::Arc::clone(&noted);
                let handle = std::sync::Arc::clone(&handle);

                tokio::spawn(async move {
                    let mut received = Vec::new();
                    let mut chunk = [0u8; 4096];

                    loop {
                        let read = socket.read(&mut chunk).await.unwrap_or(0);
                        if read == 0 {
                            break;
                        }
                        received.extend_from_slice(&chunk[..read]);

                        let text = String::from_utf8_lossy(&received).to_string();
                        if let Some((head, body)) = text.split_once("\r\n\r\n") {
                            let length = head
                                .to_lowercase()
                                .lines()
                                .find_map(|line| line.strip_prefix("content-length:"))
                                .and_then(|value| value.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            if body.len() >= length {
                                break;
                            }
                        }
                    }

                    let text = String::from_utf8_lossy(&received).to_string();
                    let request: serde_json::Value = text
                        .split_once("\r\n\r\n")
                        .and_then(|(_, body)| serde_json::from_str(body).ok())
                        .unwrap_or_default();
                    noted.lock().unwrap().push(request.clone());

                    let (status, body) = handle(&request);
                    let body = body.to_string();
                    let reply = format!(
                        "HTTP/1.1 {status} Whatever\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                });
            }
        });

        (format!("http://127.0.0.1:{port}/v1/chat/completions"), seen)
    }

    const ANSWER: &str = "{\"message\":\"hi\",\"is_done\":true,\"actions\":[]}";

    fn says(content: &str) -> (u16, serde_json::Value) {
        (
            200,
            serde_json::json!({"choices": [{"message": {"role": "assistant", "content": content}}]}),
        )
    }

    fn calls_the_tool(arguments: &str) -> (u16, serde_json::Value) {
        (
            200,
            serde_json::json!({"choices": [{"message": {"role": "assistant", "content": null,
                "tool_calls": [{"id": "c1", "type": "function",
                    "function": {"name": "agent_response", "arguments": arguments}}]}}]}),
        )
    }

    fn refuses(message: &str) -> (u16, serde_json::Value) {
        (400, serde_json::json!({"error": {"message": message}}))
    }

    fn modes(seen: &Seen) -> Vec<&'static str> {
        seen.lock()
            .unwrap()
            .iter()
            .map(|r| {
                if r.get("tools").is_some() {
                    "tool"
                } else if r.get("response_format").is_some() {
                    "json_schema"
                } else {
                    "off"
                }
            })
            .collect()
    }

    fn client() -> LlmClient {
        let config: Config = toml::from_str(
            "[memory]\n[llm]\nmodel = 'm'\nbase_uri = 'http://x'\nretry_max_retries = 1\n[agent]\n",
        )
        .expect("the test config did not parse");
        LlmClient::new(&config).unwrap()
    }

    fn asking(endpoint: String, mode: StructuredOutput) -> RequestTarget {
        let mut asking = target(Protocol::OpenAi);
        asking.endpoint = endpoint;
        asking.structured_output = mode;
        asking
    }

    fn hello() -> Vec<LlmMessage> {
        vec![LlmMessage::new("user", "hi")]
    }

    #[test]
    fn structured_output_reads_its_four_values_and_the_old_flag() {
        let read = |text: &str| {
            toml::from_str::<std::collections::HashMap<String, StructuredOutput>>(text)
        };

        for (word, expected) in [
            ("auto", StructuredOutput::Auto),
            ("tool", StructuredOutput::Tool),
            ("json_schema", StructuredOutput::JsonSchema),
            ("off", StructuredOutput::Off),
        ] {
            let parsed = read(&format!("m = '{word}'")).unwrap();
            assert_eq!(parsed["m"], expected);
        }
        assert_eq!(read("m = false").unwrap()["m"], StructuredOutput::Off);
        assert_eq!(read("m = true").unwrap()["m"], StructuredOutput::Auto);
        assert!(read("m = 'sometimes'").is_err());
    }

    #[test]
    fn the_openai_tool_mode_sends_the_schema_as_a_forced_function() {
        let mut t = target(Protocol::OpenAi);
        t.structured_output = StructuredOutput::Tool;
        let body = build_openai_body(&hello(), &t, false);

        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["name"], "agent_response");
        assert_eq!(
            body["tools"][0]["function"]["parameters"],
            agent_response_schema()
        );
        assert_eq!(body["tool_choice"]["function"]["name"], "agent_response");
        assert!(body.get("response_format").is_none());
    }

    #[test]
    fn json_schema_and_off_modes_send_what_they_name() {
        let mut t = target(Protocol::OpenAi);
        t.structured_output = StructuredOutput::JsonSchema;
        let body = build_openai_body(&hello(), &t, false);
        assert_eq!(body["response_format"]["type"], "json_schema");
        assert!(body.get("tools").is_none());

        t.structured_output = StructuredOutput::Off;
        let body = build_openai_body(&hello(), &t, false);
        assert!(body.get("tools").is_none() && body.get("response_format").is_none());
    }

    #[test]
    fn a_tool_call_is_read_in_preference_to_stray_content() {
        let body = calls_the_tool(ANSWER).1.to_string();
        let (content, via_tool) = extract_answer(&body, Protocol::OpenAi).unwrap();
        assert!(via_tool);
        assert_eq!(content, ANSWER);

        let body = says("just words").1.to_string();
        let (content, via_tool) = extract_answer(&body, Protocol::OpenAi).unwrap();
        assert!(!via_tool);
        assert_eq!(content, "just words");
    }

    #[tokio::test]
    async fn a_tool_call_answer_over_http_becomes_an_agent_response() {
        let (endpoint, seen) = serving(|_| calls_the_tool(ANSWER)).await;
        let client = client();

        let reply = client
            .ask_as(&hello(), &asking(endpoint, StructuredOutput::Auto))
            .await
            .expect("the tool call was not read");

        assert_eq!(reply.response.message, "hi");
        assert_eq!(modes(&seen), vec!["tool"]);
    }

    #[tokio::test]
    async fn content_in_place_of_a_tool_call_is_still_parsed() {
        let (endpoint, _) = serving(|_| says(ANSWER)).await;
        let reply = client()
            .ask_as(&hello(), &asking(endpoint, StructuredOutput::Tool))
            .await
            .expect("the content was not read");
        assert_eq!(reply.response.message, "hi");
    }

    #[tokio::test]
    async fn auto_falls_back_from_tools_to_json_schema_and_remembers() {
        let (endpoint, seen) = serving(|request| {
            if request.get("tools").is_some() {
                refuses("tools are not supported by this model")
            } else {
                says(ANSWER)
            }
        })
        .await;
        let client = client();
        let target = asking(endpoint, StructuredOutput::Auto);

        client.request(&hello(), &target, None).await.unwrap();
        client.request(&hello(), &target, None).await.unwrap();

        assert_eq!(modes(&seen), vec!["tool", "json_schema", "json_schema"]);
        assert_eq!(client.mode_for(&target), StructuredOutput::JsonSchema);
    }

    #[tokio::test]
    async fn auto_falls_back_to_off_when_both_are_refused_and_remembers() {
        let (endpoint, seen) = serving(|request| {
            if request.get("tools").is_some() {
                refuses("tool_choice is not supported")
            } else if request.get("response_format").is_some() {
                refuses("response_format json_schema is not supported")
            } else {
                says(ANSWER)
            }
        })
        .await;
        let client = client();
        let target = asking(endpoint, StructuredOutput::Auto);

        client.request(&hello(), &target, None).await.unwrap();
        client.request(&hello(), &target, None).await.unwrap();

        assert_eq!(modes(&seen), vec!["tool", "json_schema", "off", "off"]);
        assert_eq!(client.mode_for(&target), StructuredOutput::Off);
    }

    #[tokio::test]
    async fn a_schema_the_endpoint_rejects_walks_the_same_chain() {
        let (endpoint, seen) = serving(|request| {
            if request.get("tools").is_some() {
                refuses("Invalid JSON payload received. Unknown name \"const\" at 'tools'")
            } else {
                says(ANSWER)
            }
        })
        .await;
        client()
            .request(&hello(), &asking(endpoint, StructuredOutput::Auto), None)
            .await
            .unwrap();
        assert_eq!(modes(&seen), vec!["tool", "json_schema"]);
    }

    #[tokio::test]
    async fn a_context_overflow_does_not_cost_the_endpoint_its_tool_mode() {
        let (endpoint, _) = serving(|_| {
            refuses(
                "This model's maximum context length is 8192 tokens. However, your messages \
                 resulted in 9000 tokens (8000 in the messages, 1000 in the functions). \
                 Please reduce the length of the messages or functions.",
            )
        })
        .await;
        let client = client();
        let target = asking(endpoint, StructuredOutput::Auto);

        client.request(&hello(), &target, None).await.unwrap_err();
        assert_eq!(client.mode_for(&target), StructuredOutput::Tool);
    }

    #[tokio::test]
    async fn a_lower_mode_that_also_fails_records_nothing() {
        let (endpoint, seen) = serving(|request| {
            if request.get("tools").is_some() {
                refuses("tools are not supported")
            } else {
                (500, serde_json::json!({"error": {"message": "boom"}}))
            }
        })
        .await;
        let client = client();
        let target = asking(endpoint, StructuredOutput::Auto);

        client.request(&hello(), &target, None).await.unwrap_err();
        assert_eq!(modes(&seen), vec!["tool", "json_schema"]);
        assert_eq!(client.mode_for(&target), StructuredOutput::Tool);
    }

    #[test]
    fn a_marker_rejection_naming_a_tool_variant_is_not_a_structured_output_refusal() {
        let pydantic = JumabekError::LlmUnavailable(
            "400: messages.1.content: Input should be a valid string or a list; tool_use invalid"
                .to_string(),
        );
        assert!(!refused_structured_output(&pydantic));
        assert!(refused_the_marker(&pydantic));

        let named = JumabekError::LlmUnavailable(
            "400: messages.0.content.0.tool_use: cache_control is invalid".to_string(),
        );
        assert!(refused_the_marker(&named) && mentions_cache_control(&named));
    }

    #[tokio::test]
    async fn memory_is_kept_per_endpoint_and_model() {
        let (endpoint, _) = serving(|request| {
            if request.get("tools").is_some() {
                refuses("tools are not supported")
            } else {
                says(ANSWER)
            }
        })
        .await;
        let client = client();
        let target = asking(endpoint, StructuredOutput::Auto);
        client.request(&hello(), &target, None).await.unwrap();

        let mut other = target.clone();
        other.model = "another".to_string();
        assert_eq!(client.mode_for(&other), StructuredOutput::Tool);
        assert_eq!(client.mode_for(&target), StructuredOutput::JsonSchema);
    }

    #[tokio::test]
    async fn an_endpoint_that_keeps_ignoring_the_parameters_is_stepped_down() {
        let (endpoint, seen) = serving(|_| says("Плату вижу, но картинки пока нет.")).await;
        let client = client();
        let target = asking(endpoint, StructuredOutput::Auto);

        for _ in 0..IGNORED_LIMIT {
            let failed = client.ask_as(&hello(), &target).await.unwrap_err();
            assert!(matches!(failed.error, JumabekError::ParseError(_)));
            assert_eq!(failed.mode, "tool");
        }
        assert_eq!(client.mode_for(&target), StructuredOutput::JsonSchema);

        client.ask_as(&hello(), &target).await.unwrap_err();
        assert_eq!(modes(&seen).last(), Some(&"json_schema"));
    }

    #[tokio::test]
    async fn a_pinned_mode_is_not_stepped_down_for_being_ignored() {
        let (endpoint, _) = serving(|_| says("words only")).await;
        let client = client();
        let target = asking(endpoint, StructuredOutput::Tool);

        for _ in 0..IGNORED_LIMIT + 2 {
            client.ask_as(&hello(), &target).await.unwrap_err();
        }
        assert_eq!(client.mode_for(&target), StructuredOutput::Tool);
    }

    #[test]
    fn prose_becomes_a_final_answer_but_json_never_does() {
        let reply = plain_text_answer("Плату вижу, но картинки пока нет.").unwrap();
        assert_eq!(reply.message, "Плату вижу, но картинки пока нет.");
        assert!(reply.is_done && reply.actions.is_empty());

        assert!(plain_text_answer("").is_none());
        assert!(plain_text_answer("<think>hm</think>").is_none());
        assert!(plain_text_answer(r#"{"message":"half a sen"#).is_none());
        assert!(plain_text_answer("```json\n{\"message\":\"half").is_none());
        assert!(plain_text_answer(r#"Here you go: {"message":"x","oops":"#).is_none());
        assert!(plain_text_answer(r#"{"message":"fine"}"#).is_none());
    }

    #[test]
    fn the_host_in_a_diagnostic_never_carries_credentials() {
        let mut t = target(Protocol::OpenAi);
        t.endpoint = "https://user:secret@router.example:8443/v1/chat/completions".to_string();
        assert_eq!(t.host(), "router.example:8443");
    }

    #[test]
    fn summarises_provider_error_message() {
        assert_eq!(
            summarise_error_body(r#"{"error":{"message":"model not found"}}"#),
            "model not found"
        );
        assert_eq!(summarise_error_body("   "), "<empty body>");
    }

    #[test]
    fn auth_failure_is_fatal_but_rate_limit_retries() {
        assert!(matches!(
            classify_status(StatusCode::UNAUTHORIZED, "{}"),
            AttemptError::Fatal(_)
        ));
        assert!(matches!(
            classify_status(StatusCode::TOO_MANY_REQUESTS, "{}"),
            AttemptError::Retryable(_)
        ));
        assert!(matches!(
            classify_status(StatusCode::INTERNAL_SERVER_ERROR, "{}"),
            AttemptError::Retryable(_)
        ));
    }

    #[test]
    fn parses_response_wrapped_in_markdown() {
        let content = "```json\n{\"message\":\"готово\",\"is_done\":true,\"actions\":[]}\n```";
        let parsed = parse_agent_response(content).unwrap();
        assert_eq!(parsed.message, "готово");
        assert!(parsed.is_done);
    }

    #[test]
    fn fills_missing_fields_with_defaults() {
        let parsed = parse_agent_response(r#"{"message":"hi"}"#).unwrap();
        assert!(!parsed.is_done);
        assert!(parsed.actions.is_empty());
    }

    #[test]
    fn accepts_action_aliases() {
        let content = r#"{"message":"","actions":[
            {"type":"PromptUser","message":"which one?","options":[]},
            {"type":"Respond"}
        ]}"#;
        let parsed = parse_agent_response(content).unwrap();
        assert!(matches!(parsed.actions[0], ActionType::PromptToUser { .. }));
        assert!(matches!(parsed.actions[1], ActionType::RespondToUser));
    }

    #[test]
    fn spawn_agent_is_recognised_under_its_aliases() {
        for name in ["SpawnAgent", "Spawn", "SubAgent", "SpawnSubAgent"] {
            let content = format!(
                r#"{{"actions":[{{"type":"{}","task":"read the logs","reason":"long"}}]}}"#,
                name
            );
            let parsed = parse_agent_response(&content).unwrap();
            match &parsed.actions[0] {
                ActionType::SpawnAgent { task, reason, .. } => {
                    assert_eq!(task, "read the logs");
                    assert_eq!(reason, "long");
                }
                other => panic!("{} did not parse as a spawn: {:?}", name, other),
            }
        }
    }

    #[test]
    fn request_data_limit_defaults() {
        let content = r#"{"actions":[{"type":"RequestData","source":"memory","query":"doc"}]}"#;
        let parsed = parse_agent_response(content).unwrap();
        match &parsed.actions[0] {
            ActionType::RequestData { limit, .. } => assert_eq!(*limit, 5),
            other => panic!("unexpected action: {:?}", other),
        }
    }

    #[test]
    fn coerces_non_string_fields_the_model_gets_wrong() {
        let content = r#"{"message":"ok","actions":[
            {"type":"ExecuteModule","module":"slowpoke","method":"sleep","args":1},
            {"type":"ExecuteModule","module":"shell","method":"run","args":true},
            {"type":"ExecuteModule","module":"shell","method":"run","args":{"path":"/tmp"}}
        ]}"#;
        let parsed = parse_agent_response(content).unwrap();

        let args: Vec<&str> = parsed
            .actions
            .iter()
            .map(|a| match a {
                ActionType::ExecuteModule { args, .. } => args.as_str(),
                _ => panic!("unexpected action"),
            })
            .collect();

        assert_eq!(args, vec!["1", "true", r#"{"path":"/tmp"}"#]);
    }

    #[test]
    fn odd_shapes_in_lists_do_not_kill_the_turn() {
        let content = r#"{"actions":[
            {"type":"PermissionRequest","action":"x","description":"y","risk_level":"low",
             "options":[{"label":"Allow","value":"allow"}]},
            {"type":"GenerateChunk","module_name":"m","chunk_index":1,"total_chunks":1,
             "code_chunk":"fn main(){}","dependencies":[{"name":"regex","version":"1"}]}
        ]}"#;
        let parsed = parse_agent_response(content).unwrap();
        assert_eq!(parsed.actions.len(), 2);
    }

    #[test]
    fn a_numeric_message_does_not_kill_the_turn() {
        let parsed = parse_agent_response(r#"{"message":42,"is_done":true}"#).unwrap();
        assert_eq!(parsed.message, "42");
    }

    #[test]
    fn a_response_without_a_message_still_parses_with_its_actions() {
        let parsed = parse_agent_response(
            r#"{"is_done":false,"actions":[{"type":"ExecuteModule","module":"m","method":"x","args":""}]}"#,
        )
        .unwrap();
        assert!(parsed.message.is_empty());
        assert_eq!(parsed.actions.len(), 1);
    }

    fn stated_language(raw: &str) -> Option<crate::voice::sentences::Lang> {
        parse_agent_response(raw).expect("must parse").lang
    }

    #[test]
    fn a_stated_language_is_read_from_the_answer() {
        use crate::voice::sentences::Lang;
        assert_eq!(
            stated_language(r#"{"message":"ok","lang":"kk","is_done":true}"#),
            Some(Lang::Kk)
        );
        assert_eq!(
            stated_language(r#"{"message":"ok","lang":" RU-ru ","is_done":true}"#),
            Some(Lang::Ru)
        );
    }

    #[test]
    fn an_answer_without_a_language_parses_with_none() {
        assert_eq!(stated_language(r#"{"message":"ok","is_done":true}"#), None);
    }

    #[test]
    fn an_unknown_language_code_is_ignored_without_failing_the_answer() {
        for code in ["de", "", "klingon", "kk kk"] {
            let raw = format!(r#"{{"message":"ok","lang":"{code}","is_done":true}}"#);
            assert_eq!(stated_language(&raw), None, "{code}");
        }
    }

    #[test]
    fn a_language_of_the_wrong_type_is_ignored_without_failing_the_answer() {
        for value in ["5", "true", "null", "[\"kk\"]", "{\"code\":\"kk\"}"] {
            let raw = format!(r#"{{"message":"ok","lang":{value},"is_done":true}}"#);
            assert_eq!(stated_language(&raw), None, "{value}");
        }
    }

    #[test]
    fn a_stated_language_does_not_change_the_rest_of_the_answer() {
        let parsed =
            parse_agent_response(r#"{"message":"привет","lang":"ru","is_done":true,"actions":[]}"#)
                .unwrap();
        assert_eq!(parsed.message, "привет");
        assert!(parsed.is_done && parsed.actions.is_empty());
    }

    #[test]
    fn truncated_response_says_so() {
        let err = parse_agent_response(r#"{"message":"half a sen"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("truncated"), "got: {err}");
    }

    #[test]
    fn unknown_action_type_names_the_variants() {
        let err = parse_agent_response(r#"{"actions":[{"type":"Teleport"}]}"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("ExecuteModule"), "got: {err}");
    }
}
