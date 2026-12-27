use std::net::TcpListener;
use std::path::{Path, PathBuf};

use toml_edit::{Array, DocumentMut, Item, Table, TableLike, value};

use crate::configs::{self, Config, VoiceServer};
use crate::supervisor::Supervisor;
use crate::voice::installed;
use crate::voice::stt::shown_url;
use crate::voice::{local_tts, stt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Stt,
    Tts,
    Speaker,
}

impl Part {
    pub const ALL: [Part; 3] = [Part::Stt, Part::Tts, Part::Speaker];

    pub fn key(self) -> &'static str {
        match self {
            Part::Stt => "stt",
            Part::Tts => "tts",
            Part::Speaker => "speaker",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Part::Stt => "speech recognition",
            Part::Tts => "speech output",
            Part::Speaker => "speaker recognition",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Part::Tts => 8090,
            _ => 8080,
        }
    }

    pub fn url_of(self, server: &VoiceServer, port: u16) -> String {
        let url = self.url(port);
        match argument(server, "--request-path") {
            Some(prefix) => url.replacen("/v1/", &format!("{prefix}/v1/"), 1),
            None => url,
        }
    }

    pub fn url(self, port: u16) -> String {
        let default = match self {
            Part::Tts => local_tts::LOCAL_ENDPOINT,
            _ => stt::LOCAL_ENDPOINT,
        };
        default.replace(&format!(":{}/", self.default_port()), &format!(":{port}/"))
    }
}

pub struct HomeConfig {
    path: PathBuf,
    text: String,
    doc: DocumentMut,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Existing {
    Nothing,
    Ours(VoiceServer),
    Theirs(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Local {
        part: Part,
        url: String,
        server: Option<VoiceServer>,
    },
    Own {
        part: Part,
        url: String,
        remove_server: bool,
    },
    BuiltInSpeaker,
    Repoint {
        part: Part,
        server: VoiceServer,
    },
}

impl HomeConfig {
    pub fn everything(&self) -> Option<toml::Value> {
        toml::from_str(&self.text).ok()
    }

    pub fn read(home: &Path) -> Result<HomeConfig, String> {
        let path = home.join("config.toml");
        let text = std::fs::read_to_string(&path).map_err(|e| {
            format!(
                "cannot read {}: {e}. Install JumaBek first (install.ps1 or install.sh); nothing \
                 was changed",
                path.display()
            )
        })?;
        toml::from_str::<Config>(&text).map_err(|e| {
            format!(
                "{} is not a valid config, so nothing was changed: {e}",
                path.display()
            )
        })?;
        let doc = text
            .parse::<DocumentMut>()
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Ok(HomeConfig { path, text, doc })
    }

    pub fn agent(&self, key: &str) -> Option<String> {
        self.doc
            .get("agent")?
            .get(key)?
            .as_str()
            .map(|found| found.trim().to_string())
            .filter(|found| !found.is_empty())
    }

    pub fn provider_change(&self, change: &Change) -> Option<String> {
        let part = match change {
            Change::Local { part, .. } | Change::Own { part, .. } => *part,
            Change::BuiltInSpeaker => Part::Speaker,
            Change::Repoint { .. } => return None,
        };
        let key = format!("{}_provider", part.key());
        let before = self.agent(&key).unwrap_or_else(|| {
            match part {
                Part::Stt => "groq",
                Part::Tts => "system",
                Part::Speaker => "off",
            }
            .to_string()
        });
        (!before.eq_ignore_ascii_case("local")).then(|| format!("{key}: {before} -> local"))
    }

    pub fn server(&self, part: Part) -> Option<VoiceServer> {
        let parsed: toml::Value = toml::from_str(&self.text).ok()?;
        parsed
            .get("voice_servers")?
            .get(part.key())?
            .clone()
            .try_into()
            .ok()
    }

    pub fn existing(&self, part: Part, home: &Path) -> Existing {
        let key = part.key();
        let url = self.agent(&format!("{key}_url"));
        let local = self
            .agent(&format!("{key}_provider"))
            .is_some_and(|provider| provider.eq_ignore_ascii_case("local"));
        if part == Part::Speaker {
            return match url {
                Some(url) => {
                    Existing::Theirs(format!("your own speaker server at {}", shown_url(&url)))
                }
                None => Existing::Nothing,
            };
        }
        match self.server(part) {
            Some(server) if written_by_setup(part, &server, home) => Existing::Ours(server),
            Some(server) => {
                Existing::Theirs(format!("[voice_servers.{key}] running {}", server.command))
            }
            None => match (url, local) {
                (Some(url), _) => {
                    Existing::Theirs(format!("your own {key}_url {}", shown_url(&url)))
                }
                (None, true) => Existing::Theirs(format!(
                    "your own server for {key}_provider = \"local\" at {}",
                    part.url(part.default_port())
                )),
                (None, false) => Existing::Nothing,
            },
        }
    }

    pub fn rewrite(&self, changes: &[Change]) -> Result<String, String> {
        let mut doc = self.doc.clone();
        for change in changes {
            apply(&mut doc, change)?;
        }
        let mut text = doc.to_string();
        if self.text.contains("\r\n") {
            text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        toml::from_str::<Config>(&text)
            .map_err(|e| format!("the change would break the config ({e}); nothing was written"))?;
        Ok(text)
    }

    pub fn save(&self, home: &Path, changes: &[Change]) -> Result<Option<String>, String> {
        self.save_as(home, changes, "before-voice-setup")
    }

    pub fn save_as(
        &self,
        home: &Path,
        changes: &[Change],
        reason: &str,
    ) -> Result<Option<String>, String> {
        let text = self.rewrite(changes)?;
        if text == self.text {
            return Ok(None);
        }
        let snapshot = Supervisor::at(home)
            .and_then(|supervisor| supervisor.snapshot_config(reason, &self.path))
            .map_err(|e| format!("could not take a snapshot first, so nothing was changed: {e}"))?;
        let staging = self.path.with_extension("toml.partial");
        std::fs::write(&staging, text)
            .and_then(|()| std::fs::rename(&staging, &self.path))
            .map_err(|e| format!("cannot write {}: {e}", self.path.display()))?;
        Ok(Some(snapshot.id))
    }
}

pub fn argument<'a>(server: &'a VoiceServer, name: &str) -> Option<&'a str> {
    let at = server.args.iter().position(|arg| arg == name)?;
    server.args.get(at + 1).map(String::as_str)
}

pub fn secret_path() -> String {
    format!(
        "/{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

pub fn written_by_setup(part: Part, server: &VoiceServer, home: &Path) -> bool {
    let command = configs::expand_tilde(&server.command);
    match part {
        Part::Stt => installed::owns(home, "whisper-server", &command),
        Part::Tts => {
            installed::owns(home, "piper", &command)
                && server
                    .args
                    .iter()
                    .any(|arg| installed::owns(home, "piper-server", Path::new(arg)))
        }
        Part::Speaker => false,
    }
}

fn table<'a>(parent: &'a mut Table, name: &str) -> Result<&'a mut Table, String> {
    parent
        .entry(name)
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(|| format!("'{name}' in the config is not a table; edit it by hand"))
}

fn repoint(doc: &mut DocumentMut, part: Part, server: &VoiceServer) -> Result<(), String> {
    let edit = || {
        format!(
            "[voice_servers.{}] cannot be edited; edit it by hand",
            part.key()
        )
    };
    let section = doc
        .get_mut("voice_servers")
        .and_then(Item::as_table_like_mut)
        .and_then(|servers| servers.get_mut(part.key()))
        .and_then(Item::as_table_like_mut)
        .ok_or_else(edit)?;
    set(section, "command", &server.command);
    if let Some(dir) = &server.dir {
        set(section, "dir", dir);
    }
    if server.args.is_empty() {
        return Ok(());
    }
    let args = section
        .get_mut("args")
        .and_then(Item::as_array_mut)
        .filter(|args| args.len() == server.args.len())
        .ok_or_else(edit)?;
    for (at, wanted) in server.args.iter().enumerate() {
        let Some(old) = args.get_mut(at) else {
            continue;
        };
        if old.as_str() != Some(wanted.as_str()) {
            let decor = old.decor().clone();
            *old = toml_edit::Value::from(wanted.as_str());
            *old.decor_mut() = decor;
        }
    }
    Ok(())
}

fn set(table: &mut dyn TableLike, key: &str, text: &str) {
    let mut fresh = value(text);
    if let (Some(old), Some(new)) = (
        table.get(key).and_then(Item::as_value),
        fresh.as_value_mut(),
    ) {
        *new.decor_mut() = old.decor().clone();
    }
    match table.get_mut(key) {
        Some(item) => *item = fresh,
        None => {
            table.insert(key, fresh);
        }
    }
}

fn section(server: &VoiceServer) -> Table {
    let mut section = Table::new();
    section.insert("command", value(server.command.as_str()));
    let args: Array = server.args.iter().map(String::as_str).collect();
    section.insert("args", value(args));
    if let Some(dir) = &server.dir {
        section.insert("dir", value(dir.as_str()));
    }
    section
}

fn apply(doc: &mut DocumentMut, change: &Change) -> Result<(), String> {
    if let Change::Repoint { part, server } = change {
        return repoint(doc, *part, server);
    }
    let agent = table(doc.as_table_mut(), "agent")?;
    match change {
        Change::BuiltInSpeaker => {
            set(agent, "speaker_provider", "local");
            agent.remove("speaker_url");
        }
        Change::Local { part, url, server } => {
            set(agent, &format!("{}_provider", part.key()), "local");
            set(agent, &format!("{}_url", part.key()), url);
            if let Some(server) = server {
                let servers = table(doc.as_table_mut(), "voice_servers")?;
                if servers.is_empty() {
                    servers.set_implicit(true);
                }
                let mut fresh = section(server);
                if let Some(old) = servers.get(part.key()).and_then(Item::as_table) {
                    *fresh.decor_mut() = old.decor().clone();
                }
                servers.insert(part.key(), Item::Table(fresh));
            }
        }
        Change::Own {
            part,
            url,
            remove_server,
        } => {
            set(agent, &format!("{}_provider", part.key()), "local");
            set(agent, &format!("{}_url", part.key()), url);
            if *remove_server
                && let Some(servers) = doc.get_mut("voice_servers")
                && let Some(servers) = servers.as_table_like_mut()
            {
                servers.remove(part.key());
            }
        }
        Change::Repoint { .. } => {}
    }
    Ok(())
}

pub fn free_port(preferred: u16, taken: &[u16]) -> u16 {
    let free = |port: u16| {
        !taken.contains(&port)
            && TcpListener::bind(("127.0.0.1", port)).is_ok()
            && std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
                std::time::Duration::from_millis(200),
            )
            .is_err()
    };
    (preferred..preferred.saturating_add(50))
        .find(|port| free(*port))
        .or_else(any_port)
        .unwrap_or(preferred)
}

pub fn any_port() -> Option<u16> {
    TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .ok()
}

pub fn threads(available: usize) -> usize {
    (available * 3 / 4).clamp(1, 20)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_that_is_taken_is_not_chosen() {
        let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let taken = held.local_addr().unwrap().port();

        assert_ne!(free_port(taken, &[]), taken);
    }
}
