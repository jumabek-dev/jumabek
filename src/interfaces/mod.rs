pub mod cli;
pub mod hints;
pub mod markdown;
pub mod tui;

use crate::core::task::Choice;
use crate::error::JumabekResult;

#[async_trait::async_trait]
pub trait UserInterface: Send + Sync {
    async fn banner(&mut self) -> JumabekResult<()> {
        Ok(())
    }

    async fn read_request(&mut self) -> JumabekResult<Option<String>>;

    /// What the arguments of commands can be, for completing them while a line is
    /// typed. An interface with nothing to complete with ignores it.
    fn offer_hints(&mut self, _hints: juma_tui::commands::Hints) {}

    async fn show_response(&mut self, text: &str) -> JumabekResult<()>;

    /// An answer has started arriving. Everything between this and `stream_end`
    /// is a partial message that will be repainted as more of it lands.
    async fn stream_begin(&mut self) -> JumabekResult<()> {
        Ok(())
    }

    /// The whole message as it stands, not just what is new.
    async fn stream_update(&mut self, _whole: &str) -> JumabekResult<()> {
        Ok(())
    }

    /// `Some(text)` repaints one last time with the final wording and leaves it on
    /// screen; `None` wipes the block, for an answer that turned out not to be one.
    async fn stream_end(&mut self, _keep: Option<&str>) -> JumabekResult<()> {
        Ok(())
    }

    /// Whether a streamed answer is drawn as it arrives. When false the caller
    /// prints the finished message the usual way instead.
    fn streams(&self) -> bool {
        false
    }

    async fn show_status(&mut self, text: &str) -> JumabekResult<()>;

    async fn show_error(&mut self, text: &str) -> JumabekResult<()>;

    async fn ask_permission(
        &mut self,
        action: &str,
        description: &str,
        risk_level: &str,
    ) -> JumabekResult<bool>;

    async fn prompt_choice(&mut self, message: &str, options: &[Choice]) -> JumabekResult<String>;

    /// Asks the person for a secret in a field that does not echo what is typed.
    /// `Ok(None)`: they backed out, or this interface has no hidden field (a
    /// spoken or scripted one), and nothing is stored. The value is never shown,
    /// logged or sent anywhere but to the caller.
    async fn read_secret(&mut self, _target: &str, _why: &str) -> JumabekResult<Option<String>> {
        Ok(None)
    }
}

/// One line from the terminal without echoing it. When stdin is not a terminal
/// (a pipe, a script) the line is read as it is. Empty means nothing was given.
pub fn read_hidden_line(prompt: &str) -> std::io::Result<Option<String>> {
    use std::io::IsTerminal;

    let line = if std::io::stdin().is_terminal() {
        rpassword::prompt_password(prompt)?
    } else {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        line
    };

    let line = line.trim().to_string();
    Ok((!line.is_empty()).then_some(line))
}
