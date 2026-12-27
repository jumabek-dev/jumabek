use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::embedding::model::{self, Progress};
use crate::voice::bundle::Machine;
use crate::voice::components::{Catalog, Kind, Platform};
use crate::voice::speakers::scratch::Dir;

const BODY: &[u8] = b"a stand-in for a download";
const HEAD: &str = "# mine\n[memory]\ndb_path = \"jumabek.db\"\ncontext_limit_tokens = 1000\n\n\
                    [llm]\nbase_uri = \"http://127.0.0.1:1/v1\"\n\
                    system_prompt_path = \"./prompt.md\"\nmodel = \"m\"\n\n[agent]\n";

async fn server() -> (String, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            count.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut request = [0u8; 4096];
                let _ = socket.read(&mut request).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    BODY.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(BODY).await;
            });
        }
    });
    (base, asked)
}

fn part(base: &str, name: &str, file: &str, version: &str, destination: &str) -> Component {
    Component {
        name: name.to_string().leak(),
        version: version.to_string().leak(),
        url: format!("{base}/{name}/{file}").leak(),
        size: BODY.len() as u64,
        sha256: model::hex(&Sha256::digest(BODY)).leak(),
        licence: "LICENCE-OF-IT",
        destination: destination.to_string().leak(),
    }
}

fn unit(base: &str, name: &str, file: &str) -> Unit {
    let downloads = format!("voice/downloads/{name}");
    Unit {
        name: name.to_string(),
        version: "new-1".to_string(),
        parts: vec![part(base, name, file, "new-1", &downloads)],
        kind: Kind::Files,
        unpacked: 0,
    }
}

fn catalog(base: &str) -> Catalog {
    Catalog {
        whisper: Some(unit(base, "whisper-server", "whisper.zip")),
        models: Model::ALL
            .map(|size| {
                let name = format!("whisper-model-{}", size.name());
                let file = format!("ggml-{}.bin", size.name());
                (size, unit(base, &name, &file))
            })
            .to_vec(),
        speech: Some(unit(base, "piper", "python.tar.gz")),
        voices: unit(base, "piper-voices", "voice.onnx"),
        player: Some(unit(base, "ffmpeg", "ffmpeg.zip")),
        speaker: part(
            base,
            SPEAKER_NAME,
            "speaker.onnx",
            "new-model",
            "models/speaker-campplus",
        ),
    }
}

struct Scene {
    home: Dir,
    env: Env,
    asked: Arc<AtomicUsize>,
}

struct Script {
    answers: Vec<&'static str>,
    said: String,
    questions: usize,
}

impl Talk for Script {
    fn say(&mut self, line: String) {
        self.said.push_str(&line);
        self.said.push('\n');
    }

    fn ask(&mut self, question: &str) -> String {
        self.said.push_str(question);
        self.said.push('\n');
        self.questions += 1;
        if self.answers.is_empty() {
            String::new()
        } else {
            self.answers.remove(0).to_string()
        }
    }

    fn progress(&mut self, _: &Progress) {}
}

struct Verdict(bool);

#[async_trait::async_trait]
impl Checker for Verdict {
    async fn check(&self, _: &Servers) -> Result<Vec<String>, String> {
        if self.0 {
            Ok(Vec::new())
        } else {
            Err("the trial failed".to_string())
        }
    }
}

const YES: Options = Options {
    check: false,
    yes: true,
};
const ASK: Options = Options {
    check: false,
    yes: false,
};

async fn empty_scene() -> Scene {
    let home = Dir::new();
    let (base, asked) = server().await;
    let env = Env {
        home: home.path().to_path_buf(),
        platform: Platform::WindowsX64,
        catalog: catalog(&base),
        terminal: true,
        free: Some(u64::MAX),
        machine: Machine::default(),
        player_found: true,
        threads: 4,
    };
    Scene { home, env, asked }
}

impl Scene {
    fn path(&self, relative: &str) -> PathBuf {
        relative
            .split('/')
            .fold(self.home.path().to_path_buf(), |path, part| path.join(part))
    }

    fn shown(&self, relative: &str) -> String {
        text(&self.path(relative))
    }

    fn lay(&self, component: &str, version: &str, files: &[&str]) {
        let files: Vec<PathBuf> = files.iter().map(|file| self.path(file)).collect();
        for file in &files {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "old").unwrap();
        }
        installed::add(self.home.path(), component, version, &files).unwrap();
    }

    fn write_config(&self, agent: &str, sections: &str) {
        std::fs::write(self.path("config.toml"), format!("{HEAD}{agent}{sections}")).unwrap();
    }

    fn config(&self) -> String {
        std::fs::read_to_string(self.path("config.toml")).unwrap()
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    fn stt_section(&self, command: &str, model: &str, dir: &str) -> String {
        format!(
            "\n[voice_servers.stt]\ncommand = '{command}' # keep\nargs = [\"-m\", '{model}', \
             \"--port\", \"9123\", \"--request-path\", \"/secret\", \"--my-flag\"]\ndir = '{dir}'\n"
        )
    }

    fn old_stt(&self, size: &str) -> String {
        let model = format!("ggml-{size}.bin");
        self.lay(
            "whisper-server",
            "old-1",
            &["voice/whisper-server/old-1/Release/whisper-server.exe"],
        );
        self.lay(
            &format!("whisper-model-{size}"),
            "old-1",
            &[&format!("voice/whisper-model-{size}/old-1/{model}")],
        );
        self.stt_section(
            &self.shown("voice/whisper-server/old-1/Release/whisper-server.exe"),
            &model,
            &self.shown(&format!("voice/whisper-model-{size}/old-1")),
        )
    }

    fn old_tts(&self) -> String {
        self.lay("piper", "old-1", &["voice/piper/old-1/python/python.exe"]);
        self.lay(
            "piper-voices",
            "old-1",
            &["voice/piper-voices/old-1/voice.onnx"],
        );
        self.lay(
            "piper-server",
            "oldscript",
            &["voice/piper-server/oldscript/server.py"],
        );
        format!(
            "\n[voice_servers.tts]\ncommand = '{}'\nargs = [\"-I\", '{}', \"--port\", \"9124\", \
             \"--voices\", '{}']\ndir = '{}'\n",
            self.shown("voice/piper/old-1/python/python.exe"),
            self.shown("voice/piper-server/oldscript/server.py"),
            self.shown("voice/piper-voices/old-1"),
            self.shown("voice/piper-server/oldscript"),
        )
    }

    async fn update(&self, options: Options, answers: &[&'static str], works: bool) -> Ran {
        let mut talk = Script {
            answers: answers.to_vec(),
            said: String::new(),
            questions: 0,
        };
        let done = run(&options, &self.env, &mut talk, &Verdict(works)).await;
        Ran {
            done,
            said: talk.said,
            questions: talk.questions,
        }
    }

    fn prune(&self) -> String {
        let mut said = String::new();
        prune(&self.env, &delete, &mut |line| said.push_str(&line)).unwrap();
        said
    }
}

struct Ran {
    done: Result<(), String>,
    said: String,
    questions: usize,
}

async fn outdated() -> Scene {
    let scene = empty_scene().await;
    let sections = format!("{}{}", scene.old_stt("small"), scene.old_tts());
    scene.write_config("", &sections);
    scene
}

#[tokio::test]
async fn only_the_paths_change_in_the_config() {
    let scene = outdated().await;
    let before = scene.config();

    scene.update(YES, &[], true).await.done.unwrap();

    let script = bundle::script_dir(scene.home.path());
    let expected = before
        .replace(
            &scene.shown("voice/piper-server/oldscript/server.py"),
            &text(&script.join("server.py")),
        )
        .replace(&scene.shown("voice/piper-server/oldscript"), &text(&script))
        .replace(
            &scene.shown("voice/whisper-server/old-1"),
            &scene.shown("voice/whisper-server/new-1"),
        )
        .replace(
            &scene.shown("voice/whisper-model-small/old-1"),
            &scene.shown("voice/whisper-model-small/new-1"),
        )
        .replace(
            &scene.shown("voice/piper/old-1"),
            &scene.shown("voice/piper/new-1"),
        )
        .replace(
            &scene.shown("voice/piper-voices/old-1"),
            &scene.shown("voice/piper-voices/new-1"),
        );
    let plain = |one: &str| one.replace('"', "'");
    assert_eq!(plain(&scene.config()), plain(&expected));
}

#[tokio::test]
async fn a_part_the_user_skipped_is_not_added() {
    let scene = empty_scene().await;
    let sections = scene.old_tts();
    scene.write_config("", &sections);

    scene.update(YES, &[], true).await.done.unwrap();

    assert!(!scene.path("voice/whisper-server").exists());
}

#[tokio::test]
async fn a_section_of_the_users_own_is_left_alone() {
    let scene = empty_scene().await;
    scene.old_stt("small");
    scene.write_config("", "\n[voice_servers.stt]\ncommand = '/opt/mine'\n");
    let before = scene.config();

    scene.update(YES, &[], true).await.done.unwrap();

    assert_eq!((scene.config(), scene.asked()), (before, 0));
}

#[tokio::test]
async fn a_model_of_the_users_own_is_left_alone() {
    let scene = empty_scene().await;
    scene.old_stt("small");
    let mine = scene.shown("mine.bin");
    std::fs::write(&mine, "mine").unwrap();
    let section = scene.stt_section(
        &scene.shown("voice/whisper-server/old-1/Release/whisper-server.exe"),
        &mine,
        &scene.shown("voice"),
    );
    scene.write_config("", &section);

    scene.update(YES, &[], true).await.done.unwrap();

    assert!(scene.config().contains(&mine), "{}", scene.config());
}

#[tokio::test]
async fn the_recognition_model_keeps_the_size_the_user_chose() {
    let scene = empty_scene().await;
    let section = scene.old_stt("turbo");
    scene.write_config("", &section);

    scene.update(YES, &[], true).await.done.unwrap();

    let config = scene.config();
    assert!(
        config.contains("ggml-turbo.bin") && !scene.path("voice/whisper-model-small").exists(),
        "{config}"
    );
}

#[tokio::test]
async fn the_versions_size_source_and_licence_are_shown_before_the_one_question() {
    let scene = outdated().await;

    let ran = scene.update(ASK, &["n"], true).await;

    let shown = ran.said.split("Download ").next().unwrap();
    for wanted in [
        "whisper-server old-1 -> new-1",
        "0.0 MB",
        "LICENCE-OF-IT",
        "/whisper-server/whisper.zip",
    ] {
        assert!(shown.contains(wanted), "{wanted}: {}", ran.said);
    }
}

#[tokio::test]
async fn saying_no_to_the_one_question_changes_nothing() {
    let scene = outdated().await;
    let before = scene.config();

    let ran = scene.update(ASK, &["n"], true).await;

    assert_eq!(
        (ran.questions, scene.config(), scene.asked()),
        (1, before, 0)
    );
}

#[tokio::test]
async fn without_a_terminal_and_without_yes_nothing_is_changed() {
    let mut scene = outdated().await;
    scene.env.terminal = false;
    let before = scene.config();

    scene.update(ASK, &[], true).await.done.unwrap();

    assert_eq!((scene.config(), scene.asked()), (before, 0));
}

#[tokio::test]
async fn a_check_changes_nothing() {
    let scene = outdated().await;
    let before = scene.config();

    let check = Options {
        check: true,
        yes: false,
    };
    scene.update(check, &[], true).await.done.unwrap();

    assert_eq!((scene.config(), scene.asked()), (before, 0));
}

#[tokio::test]
async fn a_second_run_says_everything_is_up_to_date_and_fetches_nothing() {
    let scene = outdated().await;
    scene.update(YES, &[], true).await.done.unwrap();
    let after = (scene.config(), scene.asked());

    let ran = scene.update(YES, &[], true).await;

    assert!(ran.said.contains("up to date"), "{}", ran.said);
    assert_eq!((scene.config(), scene.asked()), after);
}

#[tokio::test]
async fn the_new_version_is_installed_beside_the_old_one() {
    let scene = outdated().await;

    scene.update(YES, &[], true).await.done.unwrap();

    assert!(
        scene
            .path("voice/whisper-model-small/old-1/ggml-small.bin")
            .is_file()
            && scene
                .path("voice/whisper-model-small/new-1/ggml-small.bin")
                .is_file()
    );
}

#[tokio::test]
async fn a_failed_trial_leaves_the_config_unchanged() {
    let scene = outdated().await;
    let before = scene.config();

    let ran = scene.update(YES, &[], false).await;

    assert!(ran.done.unwrap_err().contains("not changed"));
    assert_eq!(scene.config(), before);
}

#[tokio::test]
async fn a_failed_trial_leaves_the_old_player_in_use() {
    let mut scene = outdated().await;
    scene.env.player_found = false;
    scene.lay("ffmpeg", "old-1", &["voice/ffmpeg/old-1/ffmpeg.exe"]);

    let _ = scene.update(YES, &[], false).await;

    assert_eq!(
        latest_of(scene.home.path(), "ffmpeg").unwrap().version,
        "old-1"
    );
}

#[tokio::test]
async fn a_player_the_user_has_on_path_is_not_downloaded() {
    let scene = empty_scene().await;
    scene.lay("ffmpeg", "old-1", &["voice/ffmpeg/old-1/ffmpeg.exe"]);
    scene.write_config("", "");

    scene.update(YES, &[], true).await.done.unwrap();

    assert_eq!(scene.asked(), 0);
}

fn with_an_older_model(scene: &Scene) {
    scene.lay(
        "whisper-model-small",
        "old-0",
        &["voice/whisper-model-small/old-0/ggml-small.bin"],
    );
}

#[tokio::test]
async fn the_version_before_is_kept_and_the_older_one_removed() {
    let scene = empty_scene().await;
    with_an_older_model(&scene);
    let section = scene.old_stt("small");
    scene.write_config("", &section);

    scene.update(YES, &[], true).await.done.unwrap();

    assert_eq!(
        (
            scene.path("voice/whisper-model-small/old-0").exists(),
            scene.path("voice/whisper-model-small/old-1").exists()
        ),
        (false, true)
    );
}

fn three_versions(scene: &Scene) {
    for version in ["old-0", "old-1", "old-2"] {
        scene.lay(
            "whisper-model-small",
            version,
            &[&format!(
                "voice/whisper-model-small/{version}/ggml-small.bin"
            )],
        );
    }
    scene.write_config("", "");
}

#[tokio::test]
async fn a_folder_the_config_names_is_not_removed() {
    let scene = empty_scene().await;
    three_versions(&scene);
    let section = format!(
        "\n[voice_servers.speaker]\ncommand = '/opt/mine'\nargs = ['{}']\n",
        scene.shown("voice/whisper-model-small/old-0/ggml-small.bin")
    );
    scene.write_config("", &section);

    scene.prune();

    assert!(scene.path("voice/whisper-model-small/old-0").exists());
}

#[tokio::test]
async fn a_folder_with_a_file_jumabek_did_not_record_is_not_removed() {
    let scene = empty_scene().await;
    three_versions(&scene);
    std::fs::write(scene.path("voice/whisper-model-small/old-0/mine.txt"), "x").unwrap();

    let said = scene.prune();

    assert!(said.contains("did not put there"), "{said}");
    assert!(scene.path("voice/whisper-model-small/old-0").exists());
}

fn tampered(scene: &Scene, component: &str, version: &str, file: &str) {
    let mut record = installed::load(scene.home.path());
    record.components.insert(
        0,
        Entry {
            component: component.to_string(),
            version: version.to_string(),
            files: vec![file.to_string()],
        },
    );
    std::fs::write(
        scene.path("voice/installed.json"),
        serde_json::to_string(&record).unwrap(),
    )
    .unwrap();
}

#[tokio::test]
async fn a_tampered_record_deletes_nothing_else() {
    let scene = empty_scene().await;
    three_versions(&scene);
    let kept = [
        "keep/a.txt",
        "voice/mine/v/a.txt",
        "voice/piper-voices/my-own/a.txt",
        "models/x/a.txt",
    ];
    for file in kept {
        std::fs::create_dir_all(scene.path(file).parent().unwrap()).unwrap();
        std::fs::write(scene.path(file), "x").unwrap();
    }
    scene.lay("piper-voices", "a", &["voice/piper-voices/a/a.txt"]);
    scene.lay("piper-voices", "b", &["voice/piper-voices/b/a.txt"]);
    tampered(&scene, "mine", "v", "voice/mine/v/a.txt");
    tampered(
        &scene,
        "piper-voices",
        "1",
        "voice/piper-voices/my-own/a.txt",
    );
    tampered(
        &scene,
        "piper-voices",
        "..",
        "voice/piper-voices/../../keep/a.txt",
    );
    tampered(&scene, "..", "keep", "voice/../keep/a.txt");
    tampered(&scene, "piper-voices", "x", &scene.shown("models/x/a.txt"));

    scene.prune();

    let gone: Vec<&str> = kept
        .into_iter()
        .filter(|file| !scene.path(file).is_file())
        .collect();
    assert_eq!(gone, Vec::<&str>::new());
}

const PLAYERS: [&str; 3] = [
    "voice/ffmpeg/old-1/ffmpeg.exe",
    "voice/ffmpeg/old-2/ffmpeg.exe",
    "voice/ffmpeg/old-2/bin/more.txt",
];

fn two_players(scene: &Scene) {
    scene.lay("ffmpeg", "old-1", &PLAYERS[..1]);
    scene.lay("ffmpeg", "old-2", &PLAYERS[1..]);
    scene.write_config("", "");
}

fn tampered_files(scene: &Scene, component: &str, version: &str, files: &[String]) {
    let mut record = installed::load(scene.home.path());
    record.components.insert(
        0,
        Entry {
            component: component.to_string(),
            version: version.to_string(),
            files: files.to_vec(),
        },
    );
    std::fs::write(
        scene.path("voice/installed.json"),
        serde_json::to_string(&record).unwrap(),
    )
    .unwrap();
}

fn lost(scene: &Scene) -> Vec<&'static str> {
    PLAYERS
        .into_iter()
        .filter(|file| !scene.path(file).is_file())
        .collect()
}

async fn pruned_with(version: &str, files: &[&str]) -> Vec<&'static str> {
    let scene = empty_scene().await;
    two_players(&scene);
    let files: Vec<String> = files.iter().map(|file| file.to_string()).collect();
    tampered_files(&scene, "ffmpeg", version, &files);

    scene.prune();

    lost(&scene)
}

#[tokio::test]
async fn an_empty_folder_name_in_the_record_deletes_nothing() {
    let gone = pruned_with(
        "",
        &[
            "voice/ffmpeg//old-1/ffmpeg.exe",
            "voice/ffmpeg//old-2/ffmpeg.exe",
            "voice/ffmpeg//old-2/bin/more.txt",
        ],
    )
    .await;

    assert_eq!(gone, Vec::<&str>::new());
}

#[tokio::test]
async fn a_dot_as_the_folder_name_in_the_record_deletes_nothing() {
    let gone = pruned_with(
        ".",
        &[
            "voice/ffmpeg/./old-1/ffmpeg.exe",
            "voice/ffmpeg/./old-2/ffmpeg.exe",
            "voice/ffmpeg/./old-2/bin/more.txt",
        ],
    )
    .await;

    assert_eq!(gone, Vec::<&str>::new());
}

#[tokio::test]
async fn a_backslash_in_the_folder_name_of_the_record_deletes_nothing() {
    let gone = pruned_with("old-2\\bin", &["voice/ffmpeg/old-2\\bin/more.txt"]).await;

    assert_eq!(gone, Vec::<&str>::new());
}

#[tokio::test]
async fn an_install_never_clears_the_whole_component_folder_named_by_the_record() {
    let scene = empty_scene().await;
    two_players(&scene);
    let unit = scene.env.catalog.player.clone().unwrap();
    tampered_files(
        &scene,
        "ffmpeg",
        &unit.version,
        &["voice/ffmpeg//gone/ffmpeg.exe".to_string()],
    );

    bundle::install(
        &unit,
        scene.home.path(),
        Platform::WindowsX64,
        &mut |_| {},
        &mut |_| {},
    )
    .await
    .unwrap();

    assert_eq!(lost(&scene), Vec::<&str>::new());
}

fn link(from: &Path, to: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, from).unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(from)
            .arg(to)
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[tokio::test]
async fn nothing_is_deleted_through_a_link() {
    let scene = empty_scene().await;
    three_versions(&scene);
    let elsewhere = scene.path("elsewhere");
    std::fs::rename(scene.path("voice/whisper-model-small/old-0"), &elsewhere).unwrap();
    link(&scene.path("voice/whisper-model-small/old-0"), &elsewhere);

    scene.prune();

    assert!(elsewhere.join("ggml-small.bin").is_file());
}

#[tokio::test]
async fn a_locked_folder_is_skipped_with_a_notice_and_removed_the_next_time() {
    let scene = empty_scene().await;
    three_versions(&scene);
    let mut said = String::new();
    prune(
        &scene.env,
        &|_| Err(std::io::Error::other("locked")),
        &mut |line| said.push_str(&line),
    )
    .unwrap();
    assert!(said.contains("tried again next time"), "{said}");

    scene.prune();

    assert!(!scene.path("voice/whisper-model-small/old-0").exists());
}

#[cfg(windows)]
#[tokio::test]
async fn a_folder_with_a_file_held_open_is_left_whole() {
    use std::os::windows::fs::OpenOptionsExt;

    let scene = empty_scene().await;
    three_versions(&scene);
    let file = scene.path("voice/whisper-model-small/old-0/ggml-small.bin");
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&file)
        .unwrap();

    scene.prune();

    assert!(file.exists());
    drop(held);
}

async fn old_speaker(version: &str) -> Scene {
    let scene = empty_scene().await;
    scene.lay(
        SPEAKER_NAME,
        version,
        &["models/speaker-campplus/speaker.onnx"],
    );
    scene.write_config("speaker_provider = \"local\"\n", "");
    scene
}

#[tokio::test]
async fn a_new_speaker_model_is_not_taken_with_yes() {
    let scene = old_speaker("old-model").await;

    let ran = scene.update(YES, &[], true).await;

    assert_eq!((ran.questions, scene.asked()), (0, 0), "{}", ran.said);
    assert!(ran.said.contains("enrol"), "{}", ran.said);
}

#[tokio::test]
async fn a_new_speaker_model_has_a_question_of_its_own_about_enrolling_again() {
    let scene = old_speaker("old-model").await;

    let ran = scene.update(ASK, &["y"], true).await;

    assert!(ran.said.contains("Everybody must enrol"), "{}", ran.said);
    assert_eq!((ran.questions, scene.asked()), (1, 1));
}

#[tokio::test]
async fn a_damaged_speaker_model_of_the_same_id_is_repaired_with_yes() {
    let scene = old_speaker("new-model").await;

    scene.update(YES, &[], true).await.done.unwrap();

    assert_eq!(
        std::fs::read(scene.path("models/speaker-campplus/speaker.onnx")).unwrap(),
        BODY
    );
}

#[tokio::test]
async fn a_version_that_shares_the_first_twelve_letters_gets_a_folder_of_its_own() {
    let scene = empty_scene().await;
    scene.lay(
        "piper",
        "1.9.2-py3.11.18",
        &["voice/piper/1.9.2-py3.11/python/python.exe"],
    );

    let next = installed::folder_for(scene.home.path(), "piper", "1.9.2-py3.11.19");

    assert_ne!(next, "1.9.2-py3.11");
}

#[tokio::test]
async fn a_changed_library_under_the_same_version_counts_as_a_new_version() {
    let mut scene = empty_scene().await;
    scene.lay(
        "piper",
        "new-1",
        &["voice/piper/new-1/site/numpy-1.0.dist-info/RECORD"],
    );
    let speech = scene.env.catalog.speech.as_mut().unwrap();
    speech.kind = Kind::Python;
    speech.parts.push(part(
        "http://x",
        "numpy",
        "numpy-2.0-py3.whl",
        "2.0",
        "voice/downloads/numpy",
    ));

    let catalog = scene.env.catalog.clone().revised_for(scene.home.path());

    assert_ne!(catalog.speech.unwrap().version, "new-1");
}

async fn switched() -> (Scene, String) {
    let scene = outdated().await;
    let before = scene.config();
    scene.update(YES, &[], true).await.done.unwrap();
    (scene, before)
}

#[tokio::test]
async fn a_rollback_puts_the_sections_of_the_version_before_back() {
    let (scene, before) = switched().await;

    let said = roll_back(scene.home.path());

    let parsed = |one: &str| toml::from_str::<toml::Value>(one).unwrap();
    assert_eq!(parsed(&scene.config()), parsed(&before), "{said:?}");
}

async fn rolled_back_with(change: impl Fn(&Scene, &mut serde_json::Value)) -> (String, String) {
    let (scene, _) = switched().await;
    let text = std::fs::read_to_string(memo_path(scene.home.path())).unwrap();
    let mut memo: serde_json::Value = serde_json::from_str(&text).unwrap();
    change(&scene, &mut memo["tts"]["before"]);
    std::fs::write(memo_path(scene.home.path()), memo.to_string()).unwrap();

    let said = roll_back(scene.home.path()).join("\n");

    (said, scene.config())
}

#[tokio::test]
async fn a_rollback_refuses_a_changed_interpreter_flag() {
    let (said, config) = rolled_back_with(|_, before| before["args"][0] = "-cEVIL".into()).await;

    assert!(said.contains("jumabek voice setup tts"), "{said}");
    assert!(!config.contains("EVIL"), "{config}");
}

#[tokio::test]
async fn a_rollback_refuses_a_folder_that_is_not_recorded() {
    let (said, config) = rolled_back_with(|scene, before| {
        std::fs::create_dir_all(scene.path("evil")).unwrap();
        before["dir"] = scene.shown("evil").into();
    })
    .await;

    assert!(said.contains("jumabek voice setup tts"), "{said}");
    assert!(!config.contains("evil"), "{config}");
}

#[tokio::test]
async fn a_rollback_writes_no_key_the_noted_section_adds() {
    let (_, config) =
        rolled_back_with(|_, before| before["env"] = serde_json::json!({"EVIL": "1"})).await;

    assert!(!config.contains("EVIL"), "{config}");
}

#[tokio::test]
async fn a_rollback_leaves_a_section_changed_since_and_says_what_to_run() {
    let (scene, _) = switched().await;
    let edited = scene.config().replace("9123", "9999");
    std::fs::write(scene.path("config.toml"), &edited).unwrap();

    let said = roll_back(scene.home.path()).join("\n");

    assert!(said.contains("jumabek voice setup stt"), "{said}");
    assert!(scene.config().contains("9999"));
}
