use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::configs::{self, Config, VoiceServer};
use crate::core::scheduler::Notifier;
use crate::diag::ServerLog;
use crate::skill_layer::environment;
use crate::skill_layer::process_group::ProcessGroup;
use crate::voice::{local_tts, stt};

static STT_STARTING: AtomicBool = AtomicBool::new(false);

pub fn stt_starting() -> bool {
    STT_STARTING.load(Ordering::Relaxed)
}

fn mark_starting(kind: &str, starting: bool) {
    if kind == "stt" {
        STT_STARTING.store(starting, Ordering::Relaxed);
    }
}

#[cfg(unix)]
const CLAIM_GRACE: Duration = Duration::from_millis(100);
const RESTARTS: u32 = 3;
const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const PORT_RELEASE_CHECKS: u32 = 5;

#[derive(Debug, Clone, Copy)]
struct Timing {
    ready: Duration,
    poll: Duration,
    backoff: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            ready: Duration::from_secs(60),
            poll: Duration::from_millis(500),
            backoff: Duration::from_secs(1),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub kind: &'static str,
    pub url: String,
    pub server: Option<VoiceServer>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub host: String,
    pub port: u16,
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

impl Address {
    pub fn of(url: &str) -> Option<Address> {
        let parsed = reqwest::Url::parse(url).ok()?;
        let host = parsed.host_str()?;
        Some(Address {
            host: host.trim_matches(['[', ']']).to_string(),
            port: parsed.port_or_known_default()?,
        })
    }

    pub fn is_loopback(&self) -> bool {
        self.host.eq_ignore_ascii_case("localhost")
            || self
                .host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    }

    pub async fn answers(&self) -> bool {
        let Ok(found) = tokio::net::lookup_host((self.host.as_str(), self.port)).await else {
            return false;
        };
        for address in found {
            let attempt = tokio::net::TcpStream::connect(address);
            if let Ok(Ok(_)) = tokio::time::timeout(CONNECT_TIMEOUT, attempt).await {
                return true;
            }
        }
        false
    }
}

pub fn built_in_speaker(config: &Config) -> bool {
    let agent = &config.agent;
    agent.speaker_provider.trim().eq_ignore_ascii_case("local")
        && agent
            .speaker_url
            .as_deref()
            .is_none_or(|url| url.trim().is_empty())
}

pub fn local_endpoints(config: &Config) -> Vec<Endpoint> {
    let agent = &config.agent;
    let sections = &config.voice_servers;
    [
        (
            "stt",
            &agent.stt_provider,
            &agent.stt_url,
            stt::LOCAL_ENDPOINT,
            &sections.stt,
        ),
        (
            "tts",
            &agent.tts_provider,
            &agent.tts_url,
            local_tts::LOCAL_ENDPOINT,
            &sections.tts,
        ),
        (
            "speaker",
            &agent.speaker_provider,
            &agent.speaker_url,
            "",
            &sections.speaker,
        ),
    ]
    .into_iter()
    .filter(|(_, provider, ..)| provider.trim().eq_ignore_ascii_case("local"))
    .filter(|(kind, ..)| *kind != "speaker" || !built_in_speaker(config))
    .map(|(kind, _, url, fallback, server)| Endpoint {
        kind,
        url: url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
            .unwrap_or(fallback)
            .to_string(),
        server: server.clone(),
    })
    .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runnable {
    program: PathBuf,
    dir: PathBuf,
}

fn is_bare_name(command: &str) -> bool {
    let separators: &[char] = if cfg!(windows) {
        &['/', '\\', ':']
    } else {
        &['/']
    };
    !matches!(command, "" | "." | "..") && !command.contains(separators)
}

fn can_run(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
    }

    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn on_path(name: &str, search: &OsStr) -> Option<PathBuf> {
    let mut names = Vec::new();
    if !cfg!(windows) || name.contains('.') {
        names.push(name.to_string());
    }
    if cfg!(windows) {
        names.push(format!("{}.exe", name));
    }
    std::env::split_paths(search)
        .filter(|folder| folder.is_absolute())
        .flat_map(|folder| names.iter().map(move |name| folder.join(name)))
        .find(|candidate| can_run(candidate))
}

pub fn runnable(
    server: &VoiceServer,
    home: Option<&Path>,
    search: Option<&OsStr>,
) -> Result<Runnable, String> {
    let dir = server.dir.as_deref().map(configs::expand_tilde);
    if let Some(dir) = dir.as_ref().filter(|dir| !dir.is_absolute()) {
        return Err(format!("dir '{}' is not an absolute path", dir.display()));
    }

    let command = configs::expand_tilde(&server.command);
    let (program, beside) = if command.is_absolute() {
        let beside = command.parent().map(Path::to_path_buf);
        (command, beside)
    } else if is_bare_name(&server.command) {
        let found = search
            .and_then(|search| on_path(&server.command, search))
            .ok_or_else(|| format!("'{}' was not found on PATH", server.command))?;
        (found, None)
    } else {
        return Err(format!(
            "command '{}' is neither an absolute path nor a bare program name",
            server.command
        ));
    };

    let dir = dir
        .or(beside)
        .or_else(|| {
            home.filter(|home| home.is_absolute())
                .map(Path::to_path_buf)
        })
        .ok_or_else(|| "there is no JumaBek home to run it in".to_string())?;

    Ok(Runnable { program, dir })
}

pub fn runnable_here(server: &VoiceServer) -> Result<Runnable, String> {
    runnable(
        server,
        configs::jumabek_dir().as_deref(),
        std::env::var_os("PATH").as_deref(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Planned {
    kind: &'static str,
    address: Address,
    server: VoiceServer,
    run: Runnable,
}

fn plan(config: &Config) -> (Vec<Planned>, Vec<String>) {
    let mut planned = Vec::new();
    let mut notices = Vec::new();

    if built_in_speaker(config) && config.voice_servers.speaker.is_some() {
        notices.push(
            "speaker server not started: it is not needed, the built-in engine is used while \
             [agent] speaker_url is not set"
                .to_string(),
        );
    }

    for endpoint in local_endpoints(config) {
        let Some(server) = endpoint.server else {
            continue;
        };
        match Address::of(&endpoint.url) {
            Some(address) if address.is_loopback() => match runnable_here(&server) {
                Ok(run) => planned.push(Planned {
                    kind: endpoint.kind,
                    address,
                    server,
                    run,
                }),
                Err(why) => notices.push(format!("{} server not started: {}", endpoint.kind, why)),
            },
            _ => notices.push(format!(
                "{} server not started: '{}' is not an address on this machine",
                endpoint.kind,
                stt::shown_url(&endpoint.url)
            )),
        }
    }

    (planned, notices)
}

#[derive(Default)]
struct State {
    stopping: bool,
    groups: BTreeMap<&'static str, ProcessGroup>,
}

fn locked(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn halt(state: &Mutex<State>) {
    let mut state = locked(state);
    state.stopping = true;
    for group in state.groups.values_mut() {
        group.kill_all();
    }
    state.groups.clear();
}

#[derive(Default)]
pub struct Servers {
    state: Arc<Mutex<State>>,
    tasks: Vec<JoinHandle<()>>,
}

impl Servers {
    pub fn supervising(&self) -> bool {
        !self.tasks.is_empty()
    }

    pub fn stop(&mut self) {
        halt(&self.state);
        for task in self.tasks.drain(..) {
            task.abort();
        }
    }
}

impl Drop for Servers {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn for_session(config: &Config, one_shot: bool, notifier: Arc<dyn Notifier>) -> Servers {
    if one_shot {
        return Servers::default();
    }
    let (planned, notices) = plan(config);
    for notice in config.voice_servers_notice.iter().cloned().chain(notices) {
        say(notifier.as_ref(), &notice);
    }
    let logs = configs::jumabek_dir().map(|home| home.join("logs"));
    start(planned, logs, Timing::default(), notifier)
}

fn start(
    planned: Vec<Planned>,
    logs: Option<PathBuf>,
    timing: Timing,
    notifier: Arc<dyn Notifier>,
) -> Servers {
    let mut servers = Servers::default();

    #[cfg(unix)]
    if !planned.is_empty() {
        stop_on_signals(&servers.state);
    }

    for one in planned {
        let log = ServerLog::open_in(logs.clone(), &format!("voice_server_{}", one.kind));
        servers.tasks.push(tokio::spawn(supervise(
            one,
            Arc::clone(&servers.state),
            log,
            timing,
            Arc::clone(&notifier),
        )));
    }

    servers
}

#[cfg(unix)]
fn stop_on_signals(state: &Arc<Mutex<State>>) {
    use tokio::signal::unix::{SignalKind, signal};

    for (kind, number) in [
        (SignalKind::terminate(), libc::SIGTERM),
        (SignalKind::hangup(), libc::SIGHUP),
    ] {
        let Ok(mut arriving) = signal(kind) else {
            continue;
        };
        let state = Arc::clone(state);
        tokio::spawn(async move {
            if arriving.recv().await.is_some() {
                stop_and_raise(&state, number);
            }
        });
    }

    let Ok(mut interrupts) = signal(SignalKind::interrupt()) else {
        return;
    };
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let mut seen = 0;
        while interrupts.recv().await.is_some() {
            tokio::time::sleep(CLAIM_GRACE).await;
            if CTRL_C.unclaimed(&mut seen) {
                stop_and_raise(&state, libc::SIGINT);
            }
        }
    });
}

#[cfg(unix)]
fn stop_and_raise(state: &Mutex<State>, number: i32) {
    halt(state);
    unsafe {
        libc::signal(number, libc::SIG_DFL);
        libc::raise(number);
    }
}

#[derive(Default)]
struct Claims {
    open: AtomicUsize,
    taken: AtomicU64,
}

struct Claim<'a>(&'a Claims);

impl Claims {
    const fn new() -> Self {
        Claims {
            open: AtomicUsize::new(0),
            taken: AtomicU64::new(0),
        }
    }

    fn claim(&self) -> Claim<'_> {
        self.open.fetch_add(1, Ordering::SeqCst);
        Claim(self)
    }

    #[cfg(any(unix, test))]
    fn unclaimed(&self, seen: &mut u64) -> bool {
        let taken = self.taken.load(Ordering::SeqCst);
        let by_someone_gone = taken > std::mem::replace(seen, taken);
        !by_someone_gone && self.open.load(Ordering::SeqCst) == 0
    }
}

impl Claim<'_> {
    fn take(&self) {
        self.0.taken.fetch_add(1, Ordering::SeqCst);
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::SeqCst);
    }
}

static CTRL_C: Claims = Claims::new();

pub fn claimed_ctrl_c() -> impl std::future::Future<Output = std::io::Result<()>> {
    let claim = CTRL_C.claim();
    async move {
        tokio::signal::ctrl_c().await?;
        claim.take();
        Ok(())
    }
}

fn say(notifier: &dyn Notifier, text: &str) {
    notifier.notify(format!("  · {}", text));
}

pub fn launch_once(
    server: &VoiceServer,
    log: &ServerLog,
) -> std::io::Result<(Child, ProcessGroup)> {
    let run = runnable_here(server).map_err(std::io::Error::other)?;
    launch(&run, &server.args, log)
}

fn launch(
    run: &Runnable,
    args: &[String],
    log: &ServerLog,
) -> std::io::Result<(Child, ProcessGroup)> {
    let mut command = Command::new(&run.program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    environment::apply(&mut command, &BTreeMap::new());
    command.current_dir(&run.dir);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);

    let mut group = ProcessGroup::new();
    group.prepare(&mut command);
    let mut child = command.spawn()?;
    if let Some(pid) = child.id() {
        group.adopt(pid);
    }
    if !group.holds() {
        child.start_kill()?;
        return Err(std::io::Error::other(
            "its process tree could not be contained",
        ));
    }

    if let Some(stdout) = child.stdout.take() {
        log.drain(stdout);
    }
    if let Some(stderr) = child.stderr.take() {
        log.drain(stderr);
    }

    Ok((child, group))
}

async fn still_answers(address: &Address, poll: Duration) -> bool {
    for _ in 0..PORT_RELEASE_CHECKS {
        if !address.answers().await {
            return false;
        }
        tokio::time::sleep(poll).await;
    }
    true
}

async fn supervise(
    one: Planned,
    state: Arc<Mutex<State>>,
    log: ServerLog,
    timing: Timing,
    notifier: Arc<dyn Notifier>,
) {
    let taken = format!(
        "{} server already running on {} · used as is, JumaBek will not stop it",
        one.kind, one.address
    );
    if one.address.answers().await {
        say(notifier.as_ref(), &taken);
        return;
    }

    let mut restarts = 0;
    let mut told_slow = false;

    loop {
        let launched = {
            let mut state = locked(&state);
            if state.stopping {
                return;
            }
            launch(&one.run, &one.server.args, &log).map(|(child, group)| {
                state.groups.insert(one.kind, group);
                child
            })
        };
        let mut child = match launched {
            Ok(child) => child,
            Err(e) => {
                say(
                    notifier.as_ref(),
                    &format!(
                        "{} server could not be started ({}): {}",
                        one.kind, one.server.command, e
                    ),
                );
                return;
            }
        };

        let deadline = Instant::now() + timing.ready;
        let mut ready = false;
        mark_starting(one.kind, true);
        let ended = loop {
            tokio::select! {
                ended = child.wait() => break ended,
                _ = tokio::time::sleep(timing.poll), if !ready => {
                    ready = one.address.answers().await;
                    mark_starting(one.kind, !ready);
                    if !ready && !told_slow && Instant::now() >= deadline {
                        told_slow = true;
                        say(
                            notifier.as_ref(),
                            &format!(
                                "{} server is not answering on {} after {} s · log {}",
                                one.kind,
                                one.address,
                                timing.ready.as_secs(),
                                log.shown()
                            ),
                        );
                    }
                }
            }
        };
        mark_starting(one.kind, false);

        if let Some(mut group) = locked(&state).groups.remove(one.kind) {
            group.kill_all();
        }
        match ended {
            Ok(status) => log.note(&format!("[jumabek] the server ended: {}", status)),
            Err(e) => log.note(&format!("[jumabek] the server was lost: {}", e)),
        }

        if still_answers(&one.address, timing.poll).await {
            say(notifier.as_ref(), &taken);
            return;
        }
        if restarts == RESTARTS {
            say(
                notifier.as_ref(),
                &format!(
                    "{} server keeps stopping · gave up after {} restarts · log {}",
                    one.kind,
                    RESTARTS,
                    log.shown()
                ),
            );
            return;
        }
        tokio::time::sleep(timing.backoff * 2u32.pow(restarts)).await;
        restarts += 1;
        if one.address.answers().await {
            say(notifier.as_ref(), &taken);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const STAND_IN: &str = "voice::servers::tests::a_stand_in_server_does_what_its_folder_says";
    const ORDERS: &str = "stand-in.txt";

    #[derive(Default)]
    struct Heard(Mutex<Vec<String>>);

    impl Notifier for Heard {
        fn notify(&self, line: String) {
            self.0.lock().unwrap().push(line);
        }
    }

    impl Heard {
        fn lines(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    fn quick() -> Timing {
        Timing {
            ready: Duration::from_secs(30),
            poll: Duration::from_millis(50),
            backoff: Duration::from_millis(20),
        }
    }

    fn folder(orders: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jb_server_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(ORDERS), orders).unwrap();
        dir
    }

    fn stand_in_args() -> Vec<String> {
        [STAND_IN, "--exact", "--ignored", "--nocapture"]
            .map(String::from)
            .to_vec()
    }

    fn stand_in(dir: &Path) -> std::process::Command {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(stand_in_args())
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    fn planned(dir: &Path, port: u16) -> Planned {
        Planned {
            kind: "tts",
            address: Address {
                host: "127.0.0.1".to_string(),
                port,
            },
            server: VoiceServer {
                command: std::env::current_exe().unwrap().display().to_string(),
                args: stand_in_args(),
                dir: Some(dir.display().to_string()),
            },
            run: Runnable {
                program: std::env::current_exe().unwrap(),
                dir: dir.to_path_buf(),
            },
        }
    }

    fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    fn starts(dir: &Path) -> usize {
        std::fs::read_to_string(dir.join("starts.txt")).map_or(0, |text| text.lines().count())
    }

    async fn until(port: u16, answering: bool) -> bool {
        let address = Address {
            host: "127.0.0.1".to_string(),
            port,
        };
        for _ in 0..300 {
            if address.answers().await == answering {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    #[test]
    #[ignore = "a child process of the other tests in this module"]
    fn a_stand_in_server_does_what_its_folder_says() {
        let Ok(orders) = std::fs::read_to_string(ORDERS) else {
            return;
        };
        let (order, port) = orders.split_once(' ').unwrap_or((orders.as_str(), "0"));
        let port: u16 = port.trim().parse().unwrap();

        use std::io::Write;
        let mut record = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("starts.txt")
            .unwrap();
        writeln!(record, "started").unwrap();

        let mut listener = None;
        let mut grandchild = None;
        match order {
            "listen" => listener = Some(TcpListener::bind(("127.0.0.1", port)).unwrap()),
            "late" => {
                std::thread::sleep(Duration::from_secs(2));
                listener = Some(TcpListener::bind(("127.0.0.1", port)).unwrap());
            }
            "parent" => {
                let dir = folder(&format!("listen {}", port));
                grandchild = Some(stand_in(&dir).spawn().unwrap());
            }
            "host" => {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let dir = folder(&format!("listen {}", port));
                runtime.block_on(async {
                    let _servers = start(
                        vec![planned(&dir, port)],
                        Some(dir.clone()),
                        quick(),
                        Arc::new(Heard::default()),
                    );
                    tokio::time::sleep(Duration::from_secs(60)).await;
                });
                return;
            }
            _ => std::process::exit(1),
        }

        std::thread::sleep(Duration::from_secs(60));
        drop(listener);
        if let Some(mut child) = grandchild {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    #[tokio::test]
    async fn an_owned_server_and_its_grandchild_are_gone_after_shutdown() {
        let port = free_port();
        let dir = folder(&format!("parent {}", port));
        let mut servers = start(
            vec![planned(&dir, port)],
            Some(dir.clone()),
            quick(),
            Arc::new(Heard::default()),
        );
        assert!(until(port, true).await, "the grandchild never listened");

        servers.stop();

        assert!(until(port, false).await, "the grandchild outlived shutdown");
    }

    #[tokio::test]
    async fn a_server_that_was_already_running_is_neither_started_nor_stopped() {
        let port = free_port();
        let theirs = folder(&format!("listen {}", port));
        let mut external = stand_in(&theirs).spawn().unwrap();
        let up = until(port, true).await;

        let ours = folder(&format!("listen {}", port));
        let heard = Arc::new(Heard::default());
        let mut servers = start(
            vec![planned(&ours, port)],
            Some(ours.clone()),
            quick(),
            heard.clone(),
        );
        for _ in 0..100 {
            if !heard.lines().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        servers.stop();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let survived = external.try_wait().unwrap().is_none();
        external.kill().unwrap();
        external.wait().unwrap();

        assert!(up && survived && starts(&ours) == 0, "{:?}", heard.lines());
    }

    #[tokio::test]
    async fn a_crashing_server_is_restarted_three_times_and_reported_once() {
        let dir = folder("crash 0");
        let heard = Arc::new(Heard::default());
        let _servers = start(
            vec![planned(&dir, free_port())],
            Some(dir.clone()),
            quick(),
            heard.clone(),
        );
        for _ in 0..600 {
            if !heard.lines().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;

        let lines = heard.lines();
        assert!(
            starts(&dir) == 4 && lines.len() == 1 && lines[0].contains("voice_server_tts.log"),
            "{} starts, {:?}",
            starts(&dir),
            lines
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn killing_jumabek_abruptly_leaves_no_owned_server() {
        let port = free_port();
        let dir = folder(&format!("host {}", port));
        let mut host = stand_in(&dir).spawn().unwrap();
        let up = until(port, true).await;

        host.kill().unwrap();
        host.wait().unwrap();

        assert!(up && until(port, false).await, "the server survived");
    }

    fn config(agent: &str, rest: &str) -> Config {
        toml::from_str(&format!(
            "[memory]\n[llm]\nmodel = 'm'\nbase_uri = 'http://127.0.0.1:1'\n[agent]\n{agent}\n{rest}"
        ))
        .unwrap()
    }

    const SECTION: &str = "[voice_servers.stt]\ncommand = 'whisper-server'";

    async fn first_notice(heard: &Heard) {
        for _ in 0..600 {
            if !heard.lines().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    #[tokio::test]
    async fn a_server_that_loses_the_race_for_its_port_is_not_restarted() {
        let port = free_port();
        let dir = folder(&format!("late {}", port));
        let heard = Arc::new(Heard::default());
        let _servers = start(
            vec![planned(&dir, port)],
            Some(dir.clone()),
            quick(),
            heard.clone(),
        );
        for _ in 0..600 {
            if starts(&dir) > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let _winner = TcpListener::bind(("127.0.0.1", port)).unwrap();
        first_notice(&heard).await;

        let lines = heard.lines();
        assert!(
            starts(&dir) == 1 && lines.len() == 1 && lines[0].contains("already running"),
            "{} starts, {:?}",
            starts(&dir),
            lines
        );
    }

    #[tokio::test]
    async fn an_external_server_that_stops_later_is_not_taken_over() {
        let external = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = external.local_addr().unwrap().port();
        let dir = folder(&format!("listen {}", port));
        let heard = Arc::new(Heard::default());
        let _servers = start(
            vec![planned(&dir, port)],
            Some(dir.clone()),
            quick(),
            heard.clone(),
        );
        first_notice(&heard).await;

        drop(external);
        tokio::time::sleep(Duration::from_secs(1)).await;

        assert_eq!((starts(&dir), heard.lines().len()), (0, 1));
    }

    fn server(command: &str, dir: Option<&str>) -> VoiceServer {
        VoiceServer {
            command: command.to_string(),
            args: Vec::new(),
            dir: dir.map(String::from),
        }
    }

    fn program_in(folder: &Path) -> PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        let file = folder.join(if cfg!(windows) { "who.exe" } else { "who" });
        std::fs::write(&file, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        file
    }

    #[test]
    fn a_command_that_depends_on_the_current_folder_is_refused() {
        let home = std::env::temp_dir();
        let mut commands = vec!["bin/who", "./who", "..", ""];
        if cfg!(windows) {
            commands.extend(["bin\\who.exe", "C:who.exe", "\\who.exe"]);
        }
        for command in commands {
            let found = runnable(&server(command, None), Some(&home), None);
            assert!(
                found.as_ref().is_err_and(|why| why.contains("neither")),
                "{command}: {found:?}"
            );
        }
    }

    #[test]
    fn a_relative_dir_is_refused() {
        let command = std::env::current_exe().unwrap().display().to_string();
        let found = runnable(&server(&command, Some("models")), None, None);
        assert!(
            found
                .as_ref()
                .is_err_and(|why| why.contains("dir 'models'")),
            "{found:?}"
        );
    }

    #[test]
    fn without_a_dir_an_absolute_command_runs_in_its_own_folder() {
        let command = std::env::current_exe().unwrap();
        let run = runnable(&server(&command.display().to_string(), None), None, None).unwrap();
        assert_eq!(run.dir, command.parent().unwrap());
    }

    #[test]
    fn without_a_dir_a_program_from_path_runs_in_the_jumabek_home() {
        let tools = folder("");
        let program = program_in(&tools);
        let home = folder("");

        let run = runnable(&server("who", None), Some(&home), Some(tools.as_os_str())).unwrap();

        assert_eq!(run, Runnable { program, dir: home });
    }

    #[test]
    fn a_program_name_is_not_resolved_from_a_relative_path_entry() {
        let relative = PathBuf::from(format!("target/jb_path_{}", uuid::Uuid::new_v4()));
        program_in(&relative);
        let home = std::env::temp_dir();

        let found = runnable(
            &server("who", None),
            Some(&home),
            Some(relative.as_os_str()),
        );
        std::fs::remove_dir_all(&relative).unwrap();

        assert!(found.is_err(), "{found:?}");
    }

    #[test]
    fn a_blank_url_means_the_default_and_spaces_around_one_are_ignored() {
        let config = config(
            "stt_provider = 'local'\nstt_url = '   '\ntts_provider = 'local'\n\
             tts_url = ' http://127.0.0.1:9/x '",
            "",
        );
        let urls: Vec<String> = local_endpoints(&config)
            .into_iter()
            .map(|endpoint| endpoint.url)
            .collect();
        assert_eq!(urls, [stt::LOCAL_ENDPOINT, "http://127.0.0.1:9/x"]);
    }

    #[test]
    fn an_address_that_only_looks_like_loopback_is_not_one() {
        for url in [
            "http://127.0.0.1.evil.com:8080/",
            "http://127.0.0.1@evil.com/",
        ] {
            let address = Address::of(url).unwrap();
            assert!(!address.is_loopback(), "{url} passed as {address}");
        }
    }

    #[test]
    fn the_ipv6_loopback_address_is_loopback() {
        assert!(Address::of("http://[::1]:8080/").unwrap().is_loopback());
    }

    #[test]
    fn a_ctrl_c_that_nobody_claims_is_left_to_stop_jumabek() {
        let claims = Claims::new();
        assert!(claims.unclaimed(&mut 0));
    }

    #[test]
    fn a_ctrl_c_taken_by_a_task_is_claimed_even_after_the_task_let_go() {
        let claims = Claims::new();
        let claim = claims.claim();
        claim.take();
        drop(claim);
        assert!(!claims.unclaimed(&mut 0));
    }

    #[test]
    fn a_ctrl_c_after_a_task_has_ended_is_unclaimed_again() {
        let claims = Claims::new();
        let claim = claims.claim();
        claim.take();
        drop(claim);
        let mut seen = 0;
        claims.unclaimed(&mut seen);
        assert!(claims.unclaimed(&mut seen));
    }

    #[test]
    fn without_a_section_nothing_is_planned() {
        let config = config("stt_provider = 'local'", "");
        assert_eq!(plan(&config), (Vec::new(), Vec::new()));
    }

    #[test]
    fn a_provider_that_is_not_local_starts_nothing() {
        let config = config("stt_provider = 'groq'", SECTION);
        assert_eq!(plan(&config), (Vec::new(), Vec::new()));
    }

    fn speaker_config(url: &str) -> Config {
        let command = std::env::current_exe().unwrap().display().to_string();
        config(
            &format!("speaker_provider = 'local'\n{url}"),
            &format!("[voice_servers.speaker]\ncommand = '{command}'"),
        )
    }

    #[test]
    fn without_a_speaker_url_no_speaker_server_is_planned_and_one_notice_says_why() {
        let (planned, notices) = plan(&speaker_config(""));
        assert!(
            planned.is_empty() && notices.len() == 1 && notices[0].contains("not needed"),
            "{notices:?}"
        );
    }

    #[test]
    fn with_a_speaker_url_the_speaker_server_is_planned() {
        let (planned, notices) = plan(&speaker_config("speaker_url = 'http://127.0.0.1:8091/e'"));
        assert!(
            planned.len() == 1 && planned[0].kind == "speaker" && notices.is_empty(),
            "{notices:?}"
        );
    }

    #[test]
    fn an_address_on_another_machine_gets_a_notice_and_no_start() {
        let config = config(
            "stt_provider = 'local'\nstt_url = 'http://10.0.0.5:8080/v1'",
            SECTION,
        );
        let (planned, notices) = plan(&config);
        assert!(planned.is_empty() && notices.len() == 1, "{notices:?}");
    }

    fn folders_config(folder_section: &str, home_section: &str) -> (Config, PathBuf, PathBuf) {
        let active = folder("");
        let home = folder("");
        let body = "[memory]\n[llm]\nmodel = 'm'\nbase_uri = 'http://127.0.0.1:1'\n\
                    [agent]\nstt_provider = 'local'\n";
        std::fs::write(active.join("prompt.md"), "p").unwrap();
        std::fs::write(
            active.join("config.toml"),
            format!("{body}{folder_section}"),
        )
        .unwrap();
        std::fs::write(home.join("config.toml"), format!("{body}{home_section}")).unwrap();
        let files = configs::ConfigFiles {
            config: active.join("config.toml"),
            secrets: active.join("secrets.toml"),
        };
        let (config, _) = Config::load_with_home(&files, Some(&home.join("config.toml"))).unwrap();
        (config, files.config, home.join("config.toml"))
    }

    #[tokio::test]
    async fn a_section_in_a_folder_config_starts_nothing_and_says_where_it_belongs() {
        let (config, folder_file, home_file) = folders_config(SECTION, "");
        let heard = Arc::new(Heard::default());

        let servers = for_session(&config, false, heard.clone());

        let lines = heard.lines();
        assert!(
            !servers.supervising()
                && lines.len() == 1
                && lines[0].contains(&folder_file.display().to_string())
                && lines[0].contains(&home_file.display().to_string()),
            "{lines:?}"
        );
    }

    #[test]
    fn the_home_section_is_used_when_a_folder_config_is_active() {
        let (config, ..) = folders_config(
            "[voice_servers.stt]\ncommand = 'from-the-folder'",
            "[voice_servers.stt]\ncommand = 'from-home'",
        );
        let endpoints = local_endpoints(&config);
        assert_eq!(endpoints[0].server, Some(server("from-home", None)));
    }

    #[tokio::test]
    async fn a_one_shot_run_starts_no_server() {
        let config = config("stt_provider = 'local'", SECTION);
        let servers = for_session(&config, true, Arc::new(Heard::default()));
        assert!(!servers.supervising());
    }
}
