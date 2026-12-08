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

    fn offer_hints(&mut self, _hints: juma_tui::commands::Hints) {}

    async fn show_response(&mut self, text: &str) -> JumabekResult<()>;

    async fn stream_begin(&mut self) -> JumabekResult<()> {
        Ok(())
    }

    async fn stream_update(&mut self, _whole: &str) -> JumabekResult<()> {
        Ok(())
    }

    async fn stream_end(&mut self, _keep: Option<&str>) -> JumabekResult<()> {
        Ok(())
    }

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

    async fn read_secret(&mut self, _target: &str, _why: &str) -> JumabekResult<Option<String>> {
        Ok(None)
    }
}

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
