pub mod builtin;
pub mod bundle;
pub mod check;
pub mod components;
pub mod configure;
pub mod console;
pub mod enrolling;
pub mod installed;
pub mod latin;
pub mod local_tts;
pub mod manifest;
pub mod mic;
pub mod numbers;
pub mod sentences;
pub mod servers;
pub mod setup;
pub mod speaker;
pub mod speakers;
pub mod speech;
pub mod state;
pub mod stt;
pub mod tts;
pub mod unpack;
pub mod update;
pub mod vad;
pub mod wav;

use std::sync::Arc;

use tokio::sync::Mutex;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::core::task::Choice;
use crate::error::{JumabekError, JumabekResult};
use crate::interfaces::UserInterface;
use crate::voice::mic::Mic;
use crate::voice::sentences::Lang;
use crate::voice::speaker::Identifier;
use crate::voice::state::VoiceGate;
use crate::voice::stt::{Provider, Stt};
use crate::voice::tts::Tts;

#[derive(Clone)]
pub enum Echo {
    Terminal,
    Notes(Arc<dyn Fn(Note) + Send + Sync>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    Listening,
    Transcribing { seconds: f64 },
    Nothing,
    Heard(String),
    Speaking(String),
    Spoken,
    SpeechFailed(String),
    RecognitionFailed(String),
    Fingerprint(String),
}

const STILL_STARTING: &str = "speech recognition is still starting, say that again in a moment";

async fn next_phrase<T, F, P>(
    utterances: &mut UnboundedReceiver<Vec<i16>>,
    failed: &std::sync::Mutex<Option<String>>,
    starting: impl Fn() -> bool,
    mut transcribe: T,
    note: impl Fn(Note),
) -> JumabekResult<(String, P)>
where
    T: FnMut(Vec<i16>) -> F,
    F: std::future::Future<Output = JumabekResult<(String, P)>>,
{
    loop {
        let Some(samples) = next_unheld(utterances).await else {
            return Err(JumabekError::InternalError(
                "the microphone capture thread stopped".to_string(),
            ));
        };

        note(Note::Transcribing {
            seconds: samples.len() as f64 / vad::SAMPLE_RATE as f64,
        });

        match transcribe(samples).await {
            Ok((text, rest)) => {
                if let Ok(mut last) = failed.lock() {
                    *last = None;
                }
                if !text.trim().is_empty() {
                    return Ok((text, rest));
                }
                note(Note::Nothing);
            }
            Err(e) => {
                let said = if starting() {
                    STILL_STARTING.to_string()
                } else {
                    e.to_string()
                };
                let new = failed
                    .lock()
                    .is_ok_and(|mut last| last.replace(said.clone()) != Some(said.clone()));
                if new {
                    note(Note::RecognitionFailed(said));
                }
            }
        }
        note(Note::Listening);
    }
}

fn prepare(text: &str, keep_lines: bool) -> String {
    if keep_lines {
        speech::to_speakable_lines(text)
    } else {
        speech::to_speakable(text)
    }
}

async fn next_unheld(utterances: &mut UnboundedReceiver<Vec<i16>>) -> Option<Vec<i16>> {
    loop {
        let samples = utterances.recv().await?;
        if !enrolling::enrolling() {
            return Some(samples);
        }
    }
}

async fn say_until<C: std::future::Future>(
    tts: &Tts,
    text: &str,
    stated: Option<Lang>,
    cancel: C,
) -> Option<JumabekResult<Option<String>>> {
    tokio::select! {
        said = tts.speak_reporting(text, stated) => Some(said),
        _ = cancel => None,
    }
}

pub struct Voice {
    gate: VoiceGate,
    tts: Tts,
    stt: Stt,
    mic: Mic,
    utterances: Mutex<UnboundedReceiver<Vec<i16>>>,
    echo: Echo,
    speaker: Option<Arc<Identifier>>,
    failed: std::sync::Mutex<Option<String>>,
}

impl Voice {
    pub fn start(
        provider: Provider,
        speech: tts::Provider,
        language: Option<String>,
        echo: Echo,
        speaker: Option<Arc<Identifier>>,
    ) -> JumabekResult<Self> {
        let gate = VoiceGate::new();
        let tts = Tts::new(gate.clone(), speech)?;
        let (mic, utterances) = Mic::start(gate.clone())?;

        Ok(Voice {
            tts,
            stt: Stt::new(provider, language)?,
            mic,
            utterances: Mutex::new(utterances),
            gate,
            echo,
            speaker,
            failed: std::sync::Mutex::new(None),
        })
    }

    pub fn level(&self) -> f32 {
        self.mic.level()
    }

    fn note(&self, note: Note) {
        match &self.echo {
            Echo::Notes(show) => show(note),
            Echo::Terminal => match note {
                Note::Listening => println!("  · listening"),
                Note::Transcribing { seconds } => {
                    println!("  · heard {:.1}s, transcribing", seconds)
                }
                Note::Nothing => println!("  · nothing recognisable in that, still listening"),
                Note::Heard(text) => println!("  you  {}", text),
                Note::Speaking(text) => {
                    println!("  · speaking");
                    println!("  juma  {}", text);
                }
                Note::Spoken => {}
                Note::SpeechFailed(message) => println!("  ! {}", message),
                Note::RecognitionFailed(message) => println!("  ! {}", message),
                Note::Fingerprint(message) => println!("  ! {}", message),
            },
        }
    }

    pub async fn say(&self, text: &str) -> JumabekResult<()> {
        self.say_in(text, None).await
    }

    pub async fn say_markdown(&self, markdown: &str, stated: Option<Lang>) -> JumabekResult<()> {
        let text = if self.tts.keeps_lines() {
            crate::interfaces::markdown::to_speech_local(markdown)
        } else {
            crate::interfaces::markdown::to_speech(markdown)
        };
        self.say_in(&text, stated).await
    }

    pub async fn say_in(&self, text: &str, stated: Option<Lang>) -> JumabekResult<()> {
        let spoken = prepare(text, self.tts.keeps_lines());
        if spoken.is_empty() || enrolling::enrolling() {
            return Ok(());
        }

        let _speaking = enrolling::Speaking::begin();
        self.note(Note::Speaking(spoken.replace('\n', " ")));
        let said = match self.echo {
            Echo::Terminal => {
                say_until(&self.tts, &spoken, stated, servers::claimed_ctrl_c()).await
            }
            Echo::Notes(_) => {
                say_until(&self.tts, &spoken, stated, std::future::pending::<()>()).await
            }
        };
        if let Some(Ok(Some(failure))) = &said {
            self.note(Note::SpeechFailed(failure.clone()));
        }
        self.note(Note::Spoken);
        said.unwrap_or(Ok(None)).map(|_| ())
    }

    pub async fn listen(&self) -> JumabekResult<Option<String>> {
        self.gate.begin_listening();
        self.note(Note::Listening);

        let mut utterances = self.utterances.lock().await;

        let (text, pending) = next_phrase(
            &mut utterances,
            &self.failed,
            servers::stt_starting,
            |samples| {
                let pending = self
                    .speaker
                    .as_ref()
                    .map(|identifier| identifier.start(samples.clone()));
                async move {
                    let text = self.stt.transcribe(&samples).await?;
                    Ok((text, pending))
                }
            },
            |note| self.note(note),
        )
        .await?;

        if let Some(pending) = pending {
            let outcome = pending.settle(speaker::WAIT_AFTER_TEXT).await;
            for note in outcome.notes {
                self.note(Note::Fingerprint(note));
            }
            speaker::remember(&text, outcome.speaker);
        }
        self.note(Note::Heard(text.clone()));
        Ok(Some(text))
    }

    pub fn is_exit_word(text: &str) -> bool {
        let lowered = text.to_lowercase();
        let trimmed = lowered.trim_end_matches(['.', '!', '?']).trim();
        ["выход", "выйди", "стоп", "закройся", "exit", "quit"].contains(&trimmed)
    }

    pub fn hush(&self) {
        self.gate.idle();
    }

    fn first_word(answer: &str) -> Option<String> {
        let cleaned: String = answer
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric() || c.is_whitespace())
            .collect();

        cleaned
            .split_whitespace()
            .next()
            .map(|word| word.to_string())
    }

    const SPOKEN_ACTION_LIMIT: usize = 100;

    fn needs_the_keyboard(risk_level: &str) -> bool {
        !matches!(risk_level.trim().to_lowercase().as_str(), "low")
    }

    fn speakable_action(action: &str, description: &str) -> String {
        let action = action.trim();
        if action.chars().count() >= 12 {
            return action.to_string();
        }

        let first = description.lines().next().unwrap_or("").trim();
        if first.is_empty() {
            return action.to_string();
        }

        let mut cut: String = first.chars().take(Self::SPOKEN_ACTION_LIMIT).collect();
        if first.chars().count() > Self::SPOKEN_ACTION_LIMIT || description.lines().count() > 1 {
            cut.push_str(", остальное на экране");
        }

        if action.is_empty() {
            cut
        } else {
            format!("{}. {}", action, cut)
        }
    }

    async fn confirm_on_screen(&mut self) -> JumabekResult<bool> {
        loop {
            print!("  allow? [y/N] ");
            use std::io::Write;
            let _ = std::io::stdout().flush();

            let line = tokio::task::spawn_blocking(|| {
                let mut buffer = String::new();
                match std::io::stdin().read_line(&mut buffer) {
                    Ok(0) => None,
                    Ok(_) => Some(buffer.trim().to_lowercase()),
                    Err(_) => None,
                }
            })
            .await
            .map_err(|e| JumabekError::InternalError(e.to_string()))?;

            let Some(answer) = line else {
                println!("  denied");
                return Ok(false);
            };

            match answer.as_str() {
                "y" | "yes" | "д" | "да" => {
                    println!("  allowed");
                    return Ok(true);
                }
                "" | "n" | "no" | "н" | "нет" => {
                    println!("  denied");
                    return Ok(false);
                }
                _ => println!("  answer y or n"),
            }
        }
    }

    fn is_affirmative(answer: &str) -> bool {
        Self::first_word(answer).is_some_and(|word| {
            matches!(
                word.as_str(),
                "да" | "ага"
                    | "давай"
                    | "разрешаю"
                    | "конечно"
                    | "yes"
                    | "yeah"
                    | "ok"
                    | "okay"
            )
        })
    }

    fn is_negative(answer: &str) -> bool {
        Self::first_word(answer).is_some_and(|word| {
            matches!(
                word.as_str(),
                "нет" | "не" | "отмена" | "отклоняю" | "стоп" | "no" | "nope" | "cancel"
            )
        })
    }

    fn match_choice(answer: &str, options: &[Choice]) -> Option<String> {
        let cleaned = answer.to_lowercase();

        for (index, option) in options.iter().enumerate() {
            let ordinal = index + 1;
            if cleaned.contains(&ordinal.to_string()) || cleaned.contains(spoken_ordinal(ordinal)) {
                return Some(option.value.clone());
            }
        }

        options
            .iter()
            .find(|option| cleaned.contains(&option.label.to_lowercase()))
            .map(|option| option.value.clone())
    }
}

fn spoken_ordinal(index: usize) -> &'static str {
    match index {
        1 => "перв",
        2 => "втор",
        3 => "трет",
        4 => "четверт",
        5 => "пят",
        _ => "\u{0}",
    }
}

#[async_trait::async_trait]
impl UserInterface for Voice {
    async fn banner(&mut self) -> JumabekResult<()> {
        if matches!(self.echo, Echo::Terminal) {
            println!();
            println!("  voice mode — speak, or say выход to leave");
            println!("  if it never hears you, run: jumabek mic");
            println!();
        }
        Ok(())
    }

    async fn read_request(&mut self) -> JumabekResult<Option<String>> {
        let text = self.listen().await?;

        if let Some(text) = &text
            && Self::is_exit_word(text)
        {
            self.hush();
            return Ok(None);
        }

        Ok(text)
    }

    async fn show_response(&mut self, text: &str) -> JumabekResult<()> {
        self.show_reply(text, None).await
    }

    async fn show_reply(&mut self, text: &str, stated: Option<Lang>) -> JumabekResult<()> {
        self.say_markdown(text, stated).await
    }

    async fn show_status(&mut self, text: &str) -> JumabekResult<()> {
        if matches!(self.echo, Echo::Terminal) {
            println!("  · {}", text);
        }
        Ok(())
    }

    async fn show_error(&mut self, text: &str) -> JumabekResult<()> {
        self.say(text).await
    }

    async fn read_secret(&mut self, target: &str, _why: &str) -> JumabekResult<Option<String>> {
        self.say("Введи ключ на клавиатуре, он не будет показан.")
            .await?;
        println!();
        println!("  secret  {}  (typed hidden)", target);
        let typed = tokio::task::spawn_blocking(|| crate::interfaces::read_hidden_line("  › "))
            .await
            .map_err(|e| crate::error::JumabekError::InternalError(e.to_string()))??;
        Ok(typed)
    }

    async fn ask_permission(
        &mut self,
        action: &str,
        description: &str,
        risk_level: &str,
    ) -> JumabekResult<bool> {
        println!();
        println!("  permission  {}  {}", risk_level.to_uppercase(), action);
        for line in description.lines() {
            println!("  {}", line);
        }
        println!();

        let spoken_action = Self::speakable_action(action, description);

        if Self::needs_the_keyboard(risk_level) {
            self.say(&format!(
                "Нужно разрешение, уровень риска {}. {}. Подтверди на экране.",
                risk_level, spoken_action
            ))
            .await?;

            return self.confirm_on_screen().await;
        }

        self.say(&format!(
            "Нужно разрешение, уровень риска {}. {}. Разрешить?",
            risk_level, spoken_action
        ))
        .await?;

        for _ in 0..3 {
            let Some(answer) = self.listen().await? else {
                return Ok(false);
            };
            speaker::discard(&answer);

            if Self::is_affirmative(&answer) {
                return Ok(true);
            }
            if Self::is_negative(&answer) {
                return Ok(false);
            }

            self.say("Не понял. Скажи да или нет.").await?;
        }

        self.say("Не расслышал ответа, считаю это отказом.").await?;
        Ok(false)
    }

    async fn prompt_choice(&mut self, message: &str, options: &[Choice]) -> JumabekResult<String> {
        if options.is_empty() {
            return Err(JumabekError::InternalError(
                "prompt_choice called with no options".to_string(),
            ));
        }

        let listed = options
            .iter()
            .enumerate()
            .map(|(i, o)| format!("{}. {}", i + 1, o.label))
            .collect::<Vec<_>>()
            .join(". ");

        self.say(&format!("{}. Варианты: {}", message, listed))
            .await?;

        for _ in 0..3 {
            let Some(answer) = self.listen().await? else {
                return Ok(options[0].value.clone());
            };
            speaker::discard(&answer);

            if let Some(value) = Self::match_choice(&answer, options) {
                return Ok(value);
            }

            self.say("Не понял. Назови номер варианта.").await?;
        }

        Ok(options[0].value.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Vec<Choice> {
        vec![
            Choice::new("в Документах", "C:/Users/sosa/Documents/doc.txt"),
            Choice::new("в Загрузках", "C:/Users/sosa/Downloads/doc.txt"),
        ]
    }

    const REPLY: &str =
        "## Итоги\n- файл готов\n- папка пуста\n\nВарианты: 1. в Документах. 2. в Загрузках";

    #[test]
    fn the_system_voice_gets_the_reply_exactly_as_before() {
        let spoken = prepare(&crate::interfaces::markdown::to_speech(REPLY), false);
        assert_eq!(
            spoken,
            speech::to_speakable(&crate::interfaces::markdown::to_speech(REPLY))
        );
        assert!(!spoken.contains('\n'), "{spoken}");
    }

    #[test]
    fn the_local_voice_keeps_headings_and_bullets_as_separate_sentences() {
        let spoken = local_of(REPLY);
        assert_eq!(
            sentences::split(&spoken),
            vec![
                "Итоги",
                "файл готов",
                "папка пуста",
                "Варианты: 1. в Документах.",
                "2. в Загрузках"
            ]
        );
    }

    const LOCATIONS: &str = r"Файл лежит в C:\Users\docs\report.txt, ссылка https://example.com/a.";

    fn local_of(markdown: &str) -> String {
        prepare(
            &crate::interfaces::markdown::to_speech_local(markdown),
            true,
        )
    }

    fn system_of(markdown: &str) -> String {
        prepare(&crate::interfaces::markdown::to_speech(markdown), false)
    }

    fn planned(text: &str, stated: Option<Lang>) -> Vec<(String, Lang)> {
        sentences::plan(text, Lang::Ru, stated)
            .into_iter()
            .map(|(sentence, lang)| (numbers::spoken(&sentence, lang), lang))
            .collect()
    }

    #[test]
    fn the_local_voice_speaks_only_the_file_name_and_the_host() {
        assert_eq!(
            local_of(LOCATIONS),
            "Файл лежит в report.txt, ссылка example.com."
        );
    }

    #[test]
    fn the_system_voice_still_gets_the_location_text_it_always_got() {
        assert_eq!(
            system_of(LOCATIONS),
            "Файл лежит в C:Usersdocsreport.txt, ссылка https://example.com/a."
        );
    }

    #[test]
    fn the_system_voice_text_of_links_and_escapes_is_exactly_what_it_was_before() {
        for (markdown, before) in [
            (
                r"Файл [C:\Users\docs\report.txt](https://ex.com/a) готов",
                "Файл report.txt готов",
            ),
            (
                r"Файл [report.txt](C:\Users\docs\report.txt) готов",
                "Файл report.txt report.txt) готов",
            ),
            (r"Файл [C:\docs\a.txt](C:\docs\a.txt)", "Файл a.txt a.txt)"),
            (r"[`C:\docs\a.txt`](x)", "a.txt (x)"),
            (r"_a `C:\docs\a.txt` b_", "a a.txt b"),
            (r"цена \*5\* и C:\a\b.txt", "цена 5 и C:ab.txt"),
            ("a\u{E000}b `a\u{E000}b`", "a\u{E000}b a\u{E000}b"),
        ] {
            assert_eq!(system_of(markdown), before, "{markdown}");
        }
    }

    #[test]
    fn the_local_voice_drops_a_link_target_and_keeps_the_label_as_a_file_name() {
        assert_eq!(
            local_of(r"Файл [report.txt](C:\Users\docs\report.txt) готов"),
            "Файл report.txt готов"
        );
        assert_eq!(
            local_of(r"Файл [C:\Users\docs\report.txt](https://ex.com/a) готов"),
            "Файл report.txt готов"
        );
    }

    #[test]
    fn a_code_span_keeps_the_underscores_of_a_file_name_and_a_command_is_not_shortened_as_one_path()
    {
        assert_eq!(
            local_of("Файл `my_file_name.txt` готов"),
            "Файл my_file_name.txt готов"
        );
        assert_eq!(
            local_of(r"Файл `C:\Users\Иван Петров\Мои документы\отчёт за май.txt` готов"),
            "Файл отчёт за май.txt готов"
        );
        assert_eq!(
            local_of("Запусти `cd C:\\a\\b && dir`"),
            "Запусти cd b && dir"
        );
    }

    #[test]
    fn a_path_in_a_code_span_or_in_quotes_reaches_the_local_voice_as_a_file_name() {
        for markdown in [
            r"Файл лежит в `C:\Users\docs\report.txt`.",
            r#"Файл лежит в "C:\Users\docs\report.txt"."#,
            r"Файл лежит в \\server\docs\report.txt.",
            "Файл лежит в /home/sosa/docs/report.txt.",
            "Файл лежит в ~/docs/report.txt.",
            r"Файл лежит в `C:\Program Files\docs\report.txt`.",
            "Файл лежит в `/home/my docs/report.txt`.",
        ] {
            assert_eq!(local_of(markdown), "Файл лежит в report.txt.", "{markdown}");
        }
    }

    #[test]
    fn a_file_name_and_a_host_stay_in_one_sentence_one_language_and_unrewritten() {
        let spoken = local_of(LOCATIONS);
        assert_eq!(
            planned(&spoken, None),
            vec![(
                "Файл лежит в report.txt, ссылка example.com.".to_string(),
                Lang::Ru
            )]
        );

        let numbered =
            local_of(r#"Открой "C:\Users\2024\v1.2.3\отчёт 2024.txt" и https://v2.example.com/5."#);
        assert_eq!(numbered, "Открой отчёт 2024.txt и v2.example.com.");
        assert_eq!(planned(&numbered, None).len(), 1);
        assert_eq!(planned(&numbered, None)[0].0, numbered);
    }

    #[test]
    fn a_kazakh_reply_with_a_path_keeps_the_path_in_the_kazakh_sentence() {
        let spoken = local_of(r"Қайырлы кеш! Файл C:\Users\docs\report.txt қалтасында тұр.");
        let parts = planned(&spoken, None);
        assert_eq!(parts.len(), 2);
        assert!(parts[1].0.contains("report.txt"), "{parts:?}");
        assert!(parts.iter().all(|(_, lang)| *lang == Lang::Kk), "{parts:?}");
    }

    #[test]
    fn the_russian_question_after_a_kazakh_greeting_reaches_the_russian_voice() {
        let spoken = local_of("Қайырлы кеш, Айбар! Приглушить свет, как обычно вечером?");
        let langs: Vec<Lang> = planned(&spoken, None).into_iter().map(|p| p.1).collect();
        assert_eq!(langs, vec![Lang::Kk, Lang::Ru]);
        let langs: Vec<Lang> = planned(&spoken, Some(Lang::Kk))
            .into_iter()
            .map(|p| p.1)
            .collect();
        assert_eq!(langs, vec![Lang::Kk, Lang::Ru]);
    }

    #[tokio::test]
    async fn a_hung_speech_server_is_cut_short_by_the_interrupt() {
        use crate::voice::local_tts::support::*;

        let (url, _) = stub(|_| Reply {
            delay_ms: 30_000,
            ..ok_reply("x")
        })
        .await;
        let provider = tts::Provider::from_config(
            "local",
            Some(&url),
            &std::collections::BTreeMap::new(),
            None,
            "ru",
        )
        .unwrap();
        let gate = VoiceGate::new();
        let tts = Tts::with_player(
            gate.clone(),
            provider,
            std::sync::Arc::new(Recorder::default()),
        )
        .unwrap();
        let started = std::time::Instant::now();

        let said = say_until(
            &tts,
            "Привет.",
            None,
            tokio::time::sleep(std::time::Duration::from_millis(150)),
        )
        .await;

        assert!(said.is_none(), "the speech was not interrupted");
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        assert_eq!(gate.state(), state::VoiceState::Listening);
    }

    #[tokio::test]
    async fn the_language_a_reply_states_reaches_the_speech_request_through_the_voice_path() {
        use crate::voice::local_tts::support::*;

        let (url, seen) = stub(|b| ok_reply(b["input"].as_str().unwrap())).await;
        let provider = tts::Provider::from_config(
            "local",
            Some(&url),
            &std::collections::BTreeMap::new(),
            None,
            "ru",
        )
        .unwrap();
        let tts = Tts::with_player(
            VoiceGate::new(),
            provider,
            std::sync::Arc::new(Recorder::default()),
        )
        .unwrap();
        let spoken = prepare(
            &crate::interfaces::markdown::to_speech("Терезені жаптым."),
            true,
        );

        let said = say_until(&tts, &spoken, Some(Lang::Kk), std::future::pending::<()>()).await;

        assert!(matches!(said, Some(Ok(None))));
        let seen = seen.lock().unwrap().clone();
        let body: serde_json::Value =
            serde_json::from_str(seen[0].split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body["language"], "kk");
        assert_eq!(body["input"], "Терезені жаптым.");
    }

    #[tokio::test]
    async fn the_requests_of_a_russian_and_a_kazakh_sentence_carry_no_latin_letters() {
        use crate::voice::local_tts::support::*;

        let (url, seen) = stub(|b| ok_reply(b["input"].as_str().unwrap())).await;
        let provider = tts::Provider::from_config(
            "local",
            Some(&url),
            &std::collections::BTreeMap::new(),
            None,
            "ru",
        )
        .unwrap();
        let tts = Tts::with_player(
            VoiceGate::new(),
            provider,
            std::sync::Arc::new(Recorder::default()),
        )
        .unwrap();
        let spoken = local_of(
            "Wi-Fi қосылды. WhatsApp-қа хабарлама жібердім, файл аты `C:\\docs\\report.pdf`. \
             Подключил колонку к Wi-Fi и открыл YouTube. Open the file.",
        );

        let said = say_until(&tts, &spoken, None, std::future::pending::<()>()).await;

        assert!(matches!(said, Some(Ok(None))));
        let seen = seen.lock().unwrap().clone();
        let bodies: Vec<serde_json::Value> = seen
            .iter()
            .map(|s| serde_json::from_str(s.split_once("\r\n\r\n").unwrap().1).unwrap())
            .collect();
        assert_eq!(bodies.len(), 4);
        for body in &bodies {
            let input = body["input"].as_str().unwrap();
            let latin = input.chars().any(latin::is_latin);
            assert_eq!(latin, body["language"] == "en", "{input}");
        }
        assert_eq!(bodies[0]["input"], "вай-фай қосылды.");
        assert_eq!(
            bodies[1]["input"],
            "уатсапқа хабарлама жібердім, файл аты репорт нүкте пэ-дэ-эф."
        );
    }

    #[tokio::test]
    async fn a_phrase_recorded_for_enrolment_never_becomes_a_request() {
        let _serial = enrolling::TEST_LOCK.lock().await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<i16>>();
        let hold = enrolling::Enrolment::begin();
        tx.send(vec![1; 10]).unwrap();
        tx.send(vec![2; 10]).unwrap();
        let waiting = tokio::spawn(async move {
            let got = next_unheld(&mut rx).await;
            (got, rx)
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        drop(hold);
        tx.send(vec![3; 10]).unwrap();

        let (got, _) = waiting.await.unwrap();

        assert_eq!(got, Some(vec![3; 10]));
    }

    async fn heard_after(
        results: Vec<Result<&str, &str>>,
        starting: bool,
    ) -> (String, Vec<String>) {
        let _serial = enrolling::TEST_LOCK.lock().await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<i16>>();
        for _ in &results {
            tx.send(vec![1; 10]).unwrap();
        }
        drop(tx);
        let failed = std::sync::Mutex::new(None);
        let notices = std::sync::Mutex::new(Vec::new());
        let mut results = results.into_iter();

        let (text, ()) = next_phrase(
            &mut rx,
            &failed,
            || starting,
            |_| {
                let next = results.next().unwrap();
                async move {
                    next.map(|text| (text.to_string(), ()))
                        .map_err(|why| JumabekError::InternalError(why.to_string()))
                }
            },
            |note| {
                if let Note::RecognitionFailed(message) = note {
                    notices.lock().unwrap().push(message);
                }
            },
        )
        .await
        .unwrap();

        (text, notices.into_inner().unwrap())
    }

    #[tokio::test]
    async fn a_recognition_error_keeps_voice_on_in_the_cockpit_and_in_plain_voice_mode() {
        let (text, _) = heard_after(vec![Err("refused"), Ok("привет")], false).await;
        assert_eq!(text, "привет");
    }

    #[tokio::test]
    async fn the_still_starting_text_is_chosen_while_the_stt_server_is_loading() {
        let (_, notices) = heard_after(vec![Err("refused"), Ok("да")], true).await;
        assert_eq!(notices, vec![STILL_STARTING.to_string()]);
    }

    #[tokio::test]
    async fn a_repeated_recognition_error_gives_one_notice() {
        let refused = Err("refused");
        let (_, notices) = heard_after(vec![refused, refused, refused, Ok("да")], false).await;
        assert_eq!(notices.len(), 1, "{notices:?}");
    }

    #[tokio::test]
    async fn listening_resumes_after_an_enrolment_that_failed() {
        let _serial = enrolling::TEST_LOCK.lock().await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<i16>>();
        let failed: Result<(), ()> = {
            let _hold = enrolling::Enrolment::begin();
            Err(())
        };
        tx.send(vec![7; 10]).unwrap();

        let got = next_unheld(&mut rx).await;

        assert!(failed.is_err());
        assert_eq!(got, Some(vec![7; 10]));
    }

    #[test]
    fn hears_yes_and_no() {
        for yes in ["да", "Да.", "ага", "давай", "разрешаю", "yes", "ok"] {
            assert!(Voice::is_affirmative(yes), "missed yes: {yes}");
            assert!(!Voice::is_negative(yes), "yes read as no: {yes}");
        }

        for no in ["нет", "Нет!", "отмена", "стоп", "no", "cancel"] {
            assert!(Voice::is_negative(no), "missed no: {no}");
            assert!(!Voice::is_affirmative(no), "no read as yes: {no}");
        }
    }

    #[test]
    fn unclear_answers_are_neither() {
        for unclear in ["может быть", "погоди", "что", ""] {
            assert!(!Voice::is_affirmative(unclear), "{unclear}");
            assert!(!Voice::is_negative(unclear), "{unclear}");
        }
    }

    #[test]
    fn only_low_risk_may_be_approved_by_voice() {
        assert!(!Voice::needs_the_keyboard("low"));
        for risky in ["medium", "high", "MEDIUM", " High ", "unknown"] {
            assert!(
                Voice::needs_the_keyboard(risky),
                "{risky} could be approved by a stray sentence the mic picked up"
            );
        }
    }

    #[test]
    fn the_command_itself_is_never_spoken() {
        let command =
            "cat > /tmp/x.cs <<'EOF'\n".to_string() + &"public class A { }\n".repeat(200) + "EOF";
        let spoken = Voice::speakable_action("run a shell command", &command);

        assert!(
            spoken.chars().count() < 200,
            "the whole heredoc was queued for the speaker: {} chars",
            spoken.chars().count()
        );
        assert!(!spoken.contains("public class"), "{spoken}");
    }

    #[test]
    fn a_terse_action_borrows_the_first_line_and_says_where_the_rest_is() {
        let spoken = Voice::speakable_action("run", "npm run build\nnpm test");

        assert!(spoken.contains("npm run build"), "{spoken}");
        assert!(
            spoken.contains("на экране"),
            "no pointer to the screen: {spoken}"
        );
        assert!(
            !spoken.contains("npm test"),
            "spoke past the first line: {spoken}"
        );
    }

    #[test]
    fn a_self_explaining_action_is_spoken_alone() {
        let spoken = Voice::speakable_action("delete 340 old log files", "rm -rf /var/log/old/*");
        assert_eq!(spoken, "delete 340 old log files");
    }

    #[test]
    fn a_yes_later_in_the_sentence_is_not_consent() {
        assert!(!Voice::is_affirmative("нет, не надо, да ну его"));
        assert!(Voice::is_negative("нет, не надо, да ну его"));
    }

    #[test]
    fn picks_a_choice_by_ordinal() {
        assert_eq!(
            Voice::match_choice("второй", &options()).unwrap(),
            "C:/Users/sosa/Downloads/doc.txt"
        );
        assert_eq!(
            Voice::match_choice("давай 1", &options()).unwrap(),
            "C:/Users/sosa/Documents/doc.txt"
        );
    }

    #[test]
    fn picks_a_choice_by_label() {
        assert_eq!(
            Voice::match_choice("тот что в загрузках", &options()).unwrap(),
            "C:/Users/sosa/Downloads/doc.txt"
        );
    }

    #[test]
    fn returns_nothing_when_the_answer_matches_no_option() {
        assert!(Voice::match_choice("не знаю", &options()).is_none());
    }
}
