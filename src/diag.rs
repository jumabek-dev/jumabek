//! Where the program's own side remarks go: "restarted skill x", "could not
//! write y down", and everything a skill process writes to its stderr.
//!
//! Plain interfaces print them to stderr as they always did. A full-screen one
//! that owns the terminal installs a sink instead, so nothing lands in the
//! middle of its screen. Skill stderr is also kept in a log file per skill.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use tokio::io::{AsyncBufReadExt, BufReader};

type Sink = Arc<dyn Fn(String) + Send + Sync>;

static SINK: RwLock<Option<Sink>> = RwLock::new(None);

/// A skill's log stops growing here; the old half moves to `<name>.log.1`.
const LOG_LIMIT: u64 = 256 * 1024;

pub fn install(sink: Sink) {
    if let Ok(mut slot) = SINK.write() {
        *slot = Some(sink);
    }
}

pub fn clear() {
    if let Ok(mut slot) = SINK.write() {
        *slot = None;
    }
}

/// One line for whoever is watching: the sink if there is one, else stderr.
pub fn report(line: String) {
    let sink = SINK.read().ok().and_then(|slot| slot.clone());
    match sink {
        Some(sink) => sink(line),
        None => eprintln!("{}", line),
    }
}

fn log_dir() -> Option<PathBuf> {
    crate::configs::jumabek_dir().map(|home| home.join("logs"))
}

fn clean(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "skill".to_string()
    } else {
        cleaned
    }
}

struct SkillLog {
    path: Option<PathBuf>,
    file: Option<std::fs::File>,
    written: u64,
}

impl SkillLog {
    fn open(name: &str) -> SkillLog {
        let path = log_dir().map(|dir| dir.join(format!("{}.log", clean(name))));
        let mut log = SkillLog {
            path,
            file: None,
            written: 0,
        };
        log.reopen(false);
        log
    }

    fn reopen(&mut self, rotate: bool) {
        self.file = None;
        let Some(path) = &self.path else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if rotate {
            let _ = std::fs::rename(path, path.with_extension("log.1"));
        }
        self.file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok();
        self.written = self
            .file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map_or(0, |m| m.len());
    }

    fn write(&mut self, line: &str) {
        if self.written > LOG_LIMIT {
            self.reopen(true);
        }
        if let Some(file) = self.file.as_mut()
            && writeln!(file, "{}", line).is_ok()
        {
            self.written += line.len() as u64 + 1;
        }
    }
}

/// Reads a skill process's stderr until it closes. Every line goes into the
/// skill's log file and is reported with the skill's name in front.
pub fn drain_stderr(label: &str, stderr: tokio::process::ChildStderr) {
    let name = std::path::Path::new(label)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(label)
        .to_string();

    tokio::spawn(async move {
        let mut log = SkillLog::open(&name);
        drain_lines(stderr, |line| {
            log.write(&line);
            report(format!("[{}] {}", name, line));
        })
        .await;
    });
}

/// The longest line that is kept; the rest of a longer one is thrown away.
const LINE_LIMIT: usize = 64 * 1024;

/// Reads until the writer closes, handing each line to `each`. It never stops
/// early and never drops the read end while the writer lives: the skill must be
/// able to keep writing. Bytes that are not UTF-8 are replaced, a line with no
/// end is cut at `LINE_LIMIT`, and a read error turns into plain draining.
async fn drain_lines<R>(reader: R, mut each: impl FnMut(String))
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut reader = BufReader::new(reader);
    let mut line: Vec<u8> = Vec::new();
    let mut cut = false;

    let finish = |line: &mut Vec<u8>, cut: &mut bool, each: &mut dyn FnMut(String)| {
        let mut text = String::from_utf8_lossy(line)
            .trim_end_matches('\r')
            .to_string();
        if *cut {
            text.push_str(" [line cut]");
        }
        line.clear();
        *cut = false;
        each(text);
    };

    loop {
        let chunk = match reader.fill_buf().await {
            Ok(chunk) => chunk,
            Err(_) => {
                // Not the end of the stream, but nothing more can be made of it.
                // Keep the pipe emptied so the writer is never blocked or broken.
                let _ = tokio::io::copy(&mut reader, &mut tokio::io::sink()).await;
                break;
            }
        };
        if chunk.is_empty() {
            break;
        }
        let (take, ended) = match chunk.iter().position(|b| *b == b'\n') {
            Some(at) => (at, true),
            None => (chunk.len(), false),
        };
        let room = LINE_LIMIT.saturating_sub(line.len());
        line.extend_from_slice(&chunk[..take.min(room)]);
        if take > room {
            cut = true;
        }
        let used = if ended { take + 1 } else { take };
        reader.consume(used);
        if ended {
            finish(&mut line, &mut cut, &mut each);
        }
    }
    if !line.is_empty() {
        finish(&mut line, &mut cut, &mut each);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_goes_to_the_installed_sink_and_not_to_stderr() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = Arc::clone(&seen);
        install(Arc::new(move |line| kept.lock().unwrap().push(line)));
        report("hello".to_string());
        clear();
        assert!(seen.lock().unwrap().contains(&"hello".to_string()));
    }

    async fn drained(
        feed: impl FnOnce(tokio::io::DuplexStream) -> tokio::task::JoinHandle<()>,
    ) -> Vec<String> {
        let (writer, reader) = tokio::io::duplex(256);
        let writing = feed(writer);
        let mut seen = Vec::new();
        drain_lines(reader, |l| seen.push(l)).await;
        writing
            .await
            .expect("the writer failed: the pipe was broken under it");
        seen
    }

    #[tokio::test]
    async fn a_skill_writing_non_utf8_to_stderr_keeps_running() {
        use tokio::io::AsyncWriteExt;
        let seen = drained(|mut w| {
            tokio::spawn(async move {
                // cp1251 "ошибка" is not valid UTF-8; a lone 0xFF as well.
                w.write_all(b"first\n").await.unwrap();
                w.write_all(&[0xEE, 0xF8, 0xE8, 0xE1, 0xEA, 0xE0, b'\n'])
                    .await
                    .unwrap();
                w.write_all(b"bad \xFF byte\r\n").await.unwrap();
                for n in 0..200 {
                    w.write_all(format!("later {n}\n").as_bytes())
                        .await
                        .unwrap();
                }
            })
        })
        .await;

        assert_eq!(seen.len(), 203, "lines were lost after the bad bytes");
        assert_eq!(seen[0], "first");
        assert!(seen[1].contains('\u{FFFD}'));
        assert_eq!(seen[2], "bad \u{FFFD} byte");
        assert_eq!(seen[202], "later 199");
    }

    #[tokio::test]
    async fn a_stderr_line_without_newline_is_capped() {
        use tokio::io::AsyncWriteExt;
        let seen = drained(|mut w| {
            tokio::spawn(async move {
                w.write_all(&vec![b'x'; LINE_LIMIT * 3 + 17]).await.unwrap();
            })
        })
        .await;

        assert_eq!(seen.len(), 1);
        assert!(seen[0].starts_with("xxx") && seen[0].ends_with("[line cut]"));
        assert!(
            seen[0].len() <= LINE_LIMIT + 16,
            "the line was not capped: {}",
            seen[0].len()
        );
    }

    #[test]
    fn a_skill_name_cannot_climb_out_of_the_log_folder() {
        assert_eq!(clean("../evil name"), "___evil_name");
        assert_eq!(clean(""), "skill");
    }
}
