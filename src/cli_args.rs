use clap::{Parser, Subcommand, ValueEnum};

use crate::core::task::InterfaceMode;
use crate::core::work_mode::WorkMode;

fn parse_work_mode(raw: &str) -> Result<WorkMode, String> {
    WorkMode::parse(raw).ok_or_else(|| {
        format!(
            "'{}' is not a work mode; the modes are {}",
            raw,
            WorkMode::names()
        )
    })
}

#[derive(Parser, Debug)]
#[command(
    name = "jumabek",
    about = "JumaBek — your machine, spoken to",
    long_about = None,
    version
)]
pub struct Args {
    #[arg(short, long, value_delimiter = ',', value_name = "INTERFACE")]
    pub interface: Vec<Mode>,

    #[arg(long)]
    pub demo: bool,

    #[arg(
        short = 'm',
        long = "mode",
        value_name = "MODE",
        value_parser = parse_work_mode
    )]
    pub work_mode: Option<WorkMode>,

    #[arg(short = 'v', long, conflicts_with = "cli")]
    pub voice: bool,

    #[arg(long)]
    pub cli: bool,

    #[arg(short, long, value_name = "PATH")]
    pub config: Option<String>,

    #[arg(trailing_var_arg = true, value_name = "TASK")]
    pub task: Vec<String>,

    #[command(subcommand)]
    pub command: Option<Manage>,
}

#[derive(Subcommand, Debug)]
pub enum Manage {
    Skills,
    Remove {
        name: String,
    },
    Backups,
    Restore {
        id: String,
    },
    Jobs,
    JobStop {
        id: i64,
    },
    #[command(hide = true)]
    Agents,
    Rights,
    Tokens,
    Inbox {
        #[arg(value_parser = ["on", "off"])]
        switch: Option<String>,
    },
    Secret {
        #[command(subcommand)]
        action: SecretAction,
    },
    Profile,
    ForgetSubject {
        subject: String,
    },
    Mic {
        #[arg(default_value_t = juma_tui::commands::MIC_SECONDS)]
        seconds: u64,
    },
    Doctor,
    Voice {
        #[command(subcommand)]
        action: VoiceAction,
    },
    Model {
        #[command(subcommand)]
        action: Option<ModelAction>,
    },
    Where,
    Kb {
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            value_name = "ARGS"
        )]
        args: Vec<String>,
    },
    Update {
        #[arg(long, conflicts_with_all = ["yes", "rollback"])]
        check: bool,
        #[arg(short, long)]
        yes: bool,
        #[arg(long)]
        rollback: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum SecretAction {
    Set { target: String },
    List,
    Remove { target: String },
}

#[derive(Subcommand, Debug)]
pub enum VoiceAction {
    #[command(
        about = "Store the voice of a person (three phrases from the microphone, or --file WAVs)"
    )]
    Enroll {
        name: String,
        #[arg(long, num_args = 1.., value_name = "WAV")]
        file: Vec<std::path::PathBuf>,
    },
    #[command(about = "List the enrolled voices")]
    Speakers,
    #[command(about = "Delete the stored fingerprint of a person")]
    Forget { name: String },
    #[command(about = "Update the voice parts JumaBek installed to the versions it pins")]
    Update {
        #[arg(long, conflicts_with = "yes", help = "Only say what is outdated")]
        check: bool,
        #[arg(
            short,
            long,
            help = "Do not ask (a new speaker model is still never taken)"
        )]
        yes: bool,
    },
    #[command(about = "Set up local voice: recognition, speech output, speaker (asks first)")]
    Setup {
        #[arg(help = "Only this part (all three without it)")]
        part: Option<VoicePart>,
        #[arg(long, help = "Take the recommended choice and download without asking")]
        yes: bool,
        #[arg(long, value_name = "MODEL", help = "Recognition model (default small)")]
        model: Option<VoiceModel>,
    },
}

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
pub enum VoicePart {
    Stt,
    Tts,
    Speaker,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
pub enum VoiceModel {
    Small,
    Medium,
    Turbo,
}

#[derive(Subcommand, Debug)]
pub enum ModelAction {
    Status,
    Download,
    Remove,
    Offer,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum Mode {
    Cli,
    Tui,
    Voice,
}

impl Mode {
    pub fn as_interface_mode(&self) -> InterfaceMode {
        match self {
            Mode::Cli => InterfaceMode::Cli,
            Mode::Tui => InterfaceMode::Tui,
            Mode::Voice => InterfaceMode::Voice,
        }
    }

    pub fn from_interface_mode(mode: InterfaceMode) -> Mode {
        match mode {
            InterfaceMode::Cli => Mode::Cli,
            InterfaceMode::Tui => Mode::Tui,
            InterfaceMode::Voice => Mode::Voice,
        }
    }

    pub fn parse(name: &str) -> Option<Mode> {
        match name.trim().to_lowercase().as_str() {
            "cli" | "text" | "текст" => Some(Mode::Cli),
            "tui" | "cockpit" => Some(Mode::Tui),
            "voice" | "голос" => Some(Mode::Voice),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::Cli => "cli",
            Mode::Tui => "tui",
            Mode::Voice => "voice",
        }
    }
}

pub fn choose_interface(
    requested: Option<Mode>,
    configured: InterfaceMode,
    one_shot: bool,
    is_terminal: bool,
) -> Mode {
    let wanted = requested.unwrap_or(Mode::from_interface_mode(configured));
    if wanted == Mode::Tui && (one_shot || !is_terminal) {
        Mode::Cli
    } else {
        wanted
    }
}

impl Args {
    pub fn one_shot_task(&self) -> Option<String> {
        if self.task.is_empty() {
            return None;
        }

        let joined = self.task.join(" ").trim().to_string();
        if joined.is_empty() {
            None
        } else {
            Some(joined)
        }
    }

    pub fn requested_mode(&self) -> Option<Mode> {
        if let Some(mode) = self.interface.first().copied() {
            return Some(mode);
        }
        if self.voice {
            return Some(Mode::Voice);
        }
        if self.cli {
            return Some(Mode::Cli);
        }
        None
    }

    pub fn voice_in_the_cockpit(&self) -> bool {
        self.voice && self.interface.first() == Some(&Mode::Tui)
    }

    pub fn flag_like_task(&self) -> Option<&str> {
        self.task
            .iter()
            .find(|word| word.starts_with('-') && word.len() > 1)
            .map(|word| word.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn parse(args: &[&str]) -> Args {
        Args::parse_from(std::iter::once("jumabek").chain(args.iter().copied()))
    }

    #[test]
    fn defaults_to_no_override() {
        let args = parse(&[]);
        assert!(args.requested_mode().is_none());
        assert!(args.one_shot_task().is_none());
    }

    #[test]
    fn reads_the_interface_flag() {
        assert_eq!(
            parse(&["--interface", "voice"]).requested_mode(),
            Some(Mode::Voice)
        );
        assert_eq!(parse(&["-i", "cli"]).requested_mode(), Some(Mode::Cli));
    }

    #[test]
    fn the_mode_flag_picks_a_work_mode_and_not_an_interface() {
        let args = parse(&["--mode", "plan"]);
        assert_eq!(args.work_mode, Some(WorkMode::Plan));
        assert!(args.requested_mode().is_none());
        assert_eq!(parse(&["-m", "watch"]).work_mode, Some(WorkMode::Watch));
    }

    #[test]
    fn no_mode_flag_leaves_the_work_mode_to_the_config() {
        assert!(parse(&[]).work_mode.is_none());
    }

    #[test]
    fn a_work_mode_nobody_knows_is_refused() {
        assert!(Args::try_parse_from(["jumabek", "--mode", "voice"]).is_err());
    }

    #[test]
    fn accepts_several_interfaces_and_takes_the_first() {
        let args = parse(&["--interface", "voice,cli"]);
        assert_eq!(args.interface, vec![Mode::Voice, Mode::Cli]);
        assert_eq!(args.requested_mode(), Some(Mode::Voice));
    }

    #[test]
    fn collects_a_one_shot_task() {
        let args = parse(&["сколько", "файлов", "в", "папке"]);
        assert_eq!(args.one_shot_task().unwrap(), "сколько файлов в папке");
    }

    #[test]
    fn combines_mode_and_task() {
        let args = parse(&["--interface", "voice", "открой", "файл"]);
        assert_eq!(args.requested_mode(), Some(Mode::Voice));
        assert_eq!(args.one_shot_task().unwrap(), "открой файл");
    }

    #[test]
    fn voice_and_cli_are_flags_of_their_own() {
        assert_eq!(parse(&["--voice"]).requested_mode(), Some(Mode::Voice));
        assert_eq!(parse(&["-v"]).requested_mode(), Some(Mode::Voice));
        assert_eq!(parse(&["--cli"]).requested_mode(), Some(Mode::Cli));
    }

    #[test]
    fn an_explicit_mode_beats_the_shorthand() {
        let args = parse(&["--interface", "cli", "--voice"]);
        assert_eq!(args.requested_mode(), Some(Mode::Cli));
    }

    #[test]
    fn voice_and_cli_together_are_refused() {
        let parsed = Args::try_parse_from(["jumabek", "--voice", "--cli"]);
        assert!(
            parsed.is_err(),
            "asking for both modes at once was accepted"
        );
    }

    #[test]
    fn a_flag_that_landed_in_the_task_is_spotted() {
        let args = parse(&["--", "--voice"]);
        assert_eq!(args.flag_like_task(), Some("--voice"));
        assert_eq!(args.one_shot_task().unwrap(), "--voice");
    }

    #[test]
    fn an_ordinary_task_is_not_mistaken_for_a_flag() {
        assert!(parse(&["посчитай", "5-3"]).flag_like_task().is_none());
        assert!(
            parse(&["what", "is", "-", "for?"])
                .flag_like_task()
                .is_none()
        );
    }

    fn started_with(args: &[&str], configured: InterfaceMode, is_terminal: bool) -> Mode {
        let args = parse(args);
        choose_interface(
            args.requested_mode(),
            configured,
            args.one_shot_task().is_some(),
            is_terminal,
        )
    }

    #[test]
    fn no_arguments_start_the_cockpit() {
        assert_eq!(started_with(&[], InterfaceMode::Tui, true), Mode::Tui);
    }

    #[test]
    fn the_interface_flag_picks_the_old_cli_or_the_voice_loop() {
        assert_eq!(
            started_with(&["--interface", "cli"], InterfaceMode::Tui, true),
            Mode::Cli
        );
        assert_eq!(
            started_with(&["--cli"], InterfaceMode::Tui, true),
            Mode::Cli
        );
        assert_eq!(
            started_with(&["--interface", "voice"], InterfaceMode::Tui, true),
            Mode::Voice
        );
        assert_eq!(
            started_with(&["--voice"], InterfaceMode::Tui, true),
            Mode::Voice
        );
        assert_eq!(
            started_with(&["--interface", "tui"], InterfaceMode::Cli, true),
            Mode::Tui
        );
    }

    #[test]
    fn the_config_decides_when_no_flag_does() {
        assert_eq!(started_with(&[], InterfaceMode::Cli, true), Mode::Cli);
        assert_eq!(started_with(&[], InterfaceMode::Voice, true), Mode::Voice);
    }

    #[test]
    fn a_one_shot_task_or_a_pipe_never_opens_the_full_screen_cockpit() {
        assert_eq!(
            started_with(&["list", "files"], InterfaceMode::Tui, true),
            Mode::Cli
        );
        assert_eq!(started_with(&[], InterfaceMode::Tui, false), Mode::Cli);
        assert_eq!(
            started_with(&["--interface", "tui"], InterfaceMode::Tui, false),
            Mode::Cli
        );
    }

    #[test]
    fn the_microphone_starts_on_in_the_cockpit_only_when_both_are_asked_for() {
        assert!(parse(&["--interface", "tui", "--voice"]).voice_in_the_cockpit());
        assert!(!parse(&["--voice"]).voice_in_the_cockpit());
        assert!(!parse(&["--interface", "tui"]).voice_in_the_cockpit());
    }

    #[test]
    fn the_demo_is_a_flag_of_its_own() {
        assert!(parse(&["--demo"]).demo);
        assert!(!parse(&[]).demo);
    }

    #[test]
    fn parses_mode_names_typed_at_runtime() {
        assert_eq!(Mode::parse("voice"), Some(Mode::Voice));
        assert_eq!(Mode::parse(" ГОЛОС "), Some(Mode::Voice));
        assert_eq!(Mode::parse("text"), Some(Mode::Cli));
        assert_eq!(Mode::parse("телепатия"), None);
    }
}
