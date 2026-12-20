use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use jumabek_sdk::{MethodInfo, ModuleMetadata, SkillError, SkillModule, SkillOutput};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_OUTPUT_CHARS: usize = 200_000;
#[cfg(target_os = "windows")]
const PS_OUTPUT_WIDTH: u32 = 4096;

const NO_CALLER: &str = "__default__";

fn caller_key() -> String {
    jumabek_sdk::caller().unwrap_or_else(|| NO_CALLER.to_string())
}

fn process_default_cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

#[derive(Debug)]
pub struct ShellExecutor {
    pub metadata: ModuleMetadata,
    virtual_cwd: Mutex<HashMap<String, PathBuf>>,
}

impl Default for ShellExecutor {
    fn default() -> Self {
        Self::new()
    }
}

impl ShellExecutor {
    pub fn new() -> Self {
        ShellExecutor {
            metadata: ModuleMetadata {
                name: "shell_executor".to_string(),
                version: "1.0.0".to_string(),
                description: "Execute any shell command or program (cross-platform: \
                    bash/sh on Unix, PowerShell on Windows; UTF-8 safe, timeout + \
                    process-tree kill, virtual cwd)"
                    .to_string(),
                settings: Vec::new(),
            },
            virtual_cwd: Mutex::new(HashMap::new()),
        }
    }

    fn cwd_of(&self, caller: &str) -> PathBuf {
        self.virtual_cwd
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(caller)
            .cloned()
            .unwrap_or_else(process_default_cwd)
    }

    fn try_intercept_cd(&self, cmd: &str) -> Option<Result<String, String>> {
        let trimmed = cmd.trim();

        if trimmed.contains([';', '|', '&', '>', '<', '`', '\n', '\r']) {
            return None;
        }

        let lower = trimmed.to_lowercase();
        let raw_arg: &str =
            if lower == "cd" || lower == "chdir" || lower == "set-location" || lower == "sl" {
                ""
            } else if lower.starts_with("cd ") {
                trimmed[3..].trim()
            } else if lower.starts_with("chdir ") {
                trimmed["chdir ".len()..].trim()
            } else if lower.starts_with("set-location ") {
                trimmed["set-location ".len()..].trim()
            } else if lower.starts_with("sl ") {
                trimmed[3..].trim()
            } else {
                return None;
            };

        let unquoted = strip_quotes(raw_arg);
        let expanded = native_separators(&expand_vars(unquoted));

        let caller = caller_key();
        let here = self.cwd_of(&caller);

        let target: PathBuf = if expanded.is_empty() {
            match home_dir() {
                Some(h) => h,
                None => here.clone(),
            }
        } else {
            let p = Path::new(&expanded);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                here.join(p)
            }
        };

        match target.canonicalize() {
            Ok(resolved) if resolved.is_dir() => {
                let display = strip_unc(&resolved);
                self.virtual_cwd
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(caller, resolved);
                Some(Ok(format!("Changed directory to: {}", display)))
            }
            Ok(resolved) => Some(Err(format!("Not a directory: {}", resolved.display()))),
            Err(e) => Some(Err(format!("cd: cannot access '{}': {}", expanded, e))),
        }
    }
}

const GREP_MAX_MATCHES: usize = 200;
const GREP_MAX_FILES: usize = 20_000;
const GREP_MAX_DEPTH: usize = 12;
const GREP_MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const GREP_SKIP_DIRS: [&str; 3] = [".git", "target", "node_modules"];
const LIST_MAX_ENTRIES: usize = 2_000;

fn invalid(msg: &str) -> SkillError {
    SkillError::InvalidArgs(msg.to_string())
}

/// The read-only methods. They are plain `std::fs` reads: no process is
/// spawned, no shell sees the argument, and nothing here opens a file for
/// writing, so a hostile argument can at worst name a file that does not exist.
impl ShellExecutor {
    fn resolve(&self, arg: &str) -> Result<PathBuf, SkillError> {
        if arg.contains('\0') {
            return Err(invalid("path contains a NUL byte"));
        }
        let expanded = expand_vars(strip_quotes(arg.trim()));
        let here = self.cwd_of(&caller_key());
        let expanded = native_separators(&expanded);
        let p = Path::new(&expanded);
        Ok(if expanded.is_empty() {
            here
        } else if p.is_absolute() {
            p.to_path_buf()
        } else {
            here.join(p)
        })
    }

    fn look(&self, method: &str, args: &str) -> Result<SkillOutput, SkillError> {
        let text = match method {
            "pwd" => strip_unc(&self.cwd_of(&caller_key())),
            "read_file" => {
                if args.trim().is_empty() {
                    return Err(invalid("read_file needs a path"));
                }
                read_file_text(&self.resolve(args)?)?
            }
            "list_dir" => list_dir_text(&self.resolve(args)?)?,
            "stat" => {
                if args.trim().is_empty() {
                    return Err(invalid("stat needs a path"));
                }
                stat_text(&self.resolve(args)?)?
            }
            "grep" => {
                let (pattern, path) = match args.split_once(" | ") {
                    Some((p, rest)) => (p, rest),
                    None => (args, ""),
                };
                if pattern.is_empty() {
                    return Err(invalid("grep needs a pattern: pattern | path"));
                }
                grep_text(pattern, &self.resolve(path)?)?
            }
            other => return Err(SkillError::NotFound(format!("unknown method '{}'", other))),
        };
        Ok(SkillOutput::Text(truncate_text(text)))
    }
}

/// Paths whose contents hold secrets. The core refuses to show secret values
/// outside `auto` mode; a read-only method must not be a way around that.
fn is_secret_path(path: &Path) -> bool {
    // /proc/<pid>/environ holds the skill's secrets as environment variables
    // and looks like an ordinary file; /dev and /sys are not files to read.
    if ["/proc", "/dev", "/sys"]
        .iter()
        .any(|p| path.starts_with(p))
    {
        return true;
    }
    if cfg!(windows) && has_stream_marker(&path.to_string_lossy()) {
        return true;
    }
    // Split on both separators so a path written with the "wrong" one (or a
    // verbatim `\\?\` path joined with '/') still yields real file names.
    // Windows also ignores trailing dots and spaces in a name.
    let names: Vec<String> = path
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .flat_map(|s| s.split(['/', '\\']))
        .map(|s| {
            let s = s.to_lowercase();
            if cfg!(windows) {
                s.trim_end_matches(['.', ' ']).to_string()
            } else {
                s
            }
        })
        .filter(|s| !s.is_empty())
        .collect();
    if names
        .iter()
        .any(|n| matches!(n.as_str(), ".ssh" | ".gnupg" | ".aws"))
    {
        return true;
    }
    let Some(name) = names.last() else {
        return false;
    };
    name == "secrets.toml"
        || name == ".env"
        || name.starts_with(".env.")
        || name == ".netrc"
        || (name.starts_with("id_") && !name.ends_with(".pub"))
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name.ends_with(".session")
}

/// On Windows a path argument may mix '/' and '\\'. Verbatim (`\\?\`) paths
/// accept only '\\', so make every separator native before building a path.
fn native_separators(s: &str) -> String {
    if cfg!(windows) {
        s.replace('/', "\\")
    } else {
        s.to_string()
    }
}

/// A ':' past the drive prefix is an NTFS alternate data stream
/// (`secrets.toml::$DATA`), a second name for the same file.
fn has_stream_marker(p: &str) -> bool {
    let p = p.strip_prefix(r"\\?\").unwrap_or(p);
    let rest = match p.as_bytes() {
        [d, b':', ..] if d.is_ascii_alphabetic() => &p[2..],
        _ => p,
    };
    rest.contains(':')
}

/// Checks the path as written and as it resolves, so a symlink cannot hide it.
fn refuse_secret(path: &Path) -> Result<(), SkillError> {
    let resolved = std::fs::canonicalize(path).ok();
    if is_secret_path(path) || resolved.as_deref().is_some_and(is_secret_path) {
        return Err(SkillError::InvalidArgs(format!(
            "{} holds secrets; reading it is refused. Only the user can read secret values.",
            path.display()
        )));
    }
    Ok(())
}

fn read_file_text(path: &Path) -> Result<String, SkillError> {
    use std::io::Read;
    refuse_secret(path)?;
    let meta = std::fs::metadata(path)
        .map_err(|e| SkillError::ExecutionFailed(format!("{}: {}", path.display(), e)))?;
    // A FIFO or device is not a file: reading it can block or consume data.
    if !meta.is_file() {
        return Err(SkillError::InvalidArgs(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take((MAX_OUTPUT_CHARS * 4) as u64)
        .read_to_end(&mut bytes)?;
    Ok(decode_console_output(&bytes))
}

fn list_dir_text(path: &Path) -> Result<String, SkillError> {
    let mut rows = Vec::new();
    let mut total = 0usize;
    for entry in std::fs::read_dir(path)
        .map_err(|e| SkillError::ExecutionFailed(format!("{}: {}", path.display(), e)))?
    {
        let entry = entry?;
        total += 1;
        if rows.len() >= LIST_MAX_ENTRIES {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let (kind, size) = match entry.metadata() {
            Ok(m) => (kind_of(&m), m.len()),
            Err(_) => ("?", 0),
        };
        rows.push(format!("{kind}\t{size}\t{name}"));
    }
    rows.sort_by(|a, b| a.rsplit('\t').next().cmp(&b.rsplit('\t').next()));
    let mut out = rows.join("\n");
    if total > rows.len() {
        out.push_str(&format!(
            "\n... [{} more entries not shown]",
            total - rows.len()
        ));
    }
    if out.is_empty() {
        out = "(empty directory)".to_string();
    }
    Ok(out)
}

fn kind_of(m: &std::fs::Metadata) -> &'static str {
    let t = m.file_type();
    if t.is_symlink() {
        "symlink"
    } else if t.is_dir() {
        "dir"
    } else if t.is_file() {
        "file"
    } else {
        "other"
    }
}

fn stat_text(path: &Path) -> Result<String, SkillError> {
    match std::fs::symlink_metadata(path) {
        Ok(m) => {
            let modified = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| format!("{} (unix seconds)", d.as_secs()))
                .unwrap_or_else(|| "unknown".to_string());
            Ok(format!(
                "path: {}\ntype: {}\nsize: {}\nmodified: {}\nreadonly: {}",
                path.display(),
                kind_of(&m),
                m.len(),
                modified,
                m.permissions().readonly()
            ))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(format!("path: {}\nexists: false", path.display()))
        }
        Err(e) => Err(SkillError::ExecutionFailed(format!(
            "{}: {}",
            path.display(),
            e
        ))),
    }
}

fn grep_text(pattern: &str, root: &Path) -> Result<String, SkillError> {
    use std::io::Read;
    let needle = pattern.to_lowercase();
    let mut hits: Vec<String> = Vec::new();
    let mut files = 0usize;
    // The root may be a symlink (macOS /tmp); resolve it once. Below it,
    // symlinks are skipped.
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    refuse_secret(&root)?;
    let mut stack = vec![(root, 0usize)];
    let mut capped = false;

    while let Some((path, depth)) = stack.pop() {
        if is_secret_path(&path) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if depth >= GREP_MAX_DEPTH {
                continue;
            }
            let Ok(rd) = std::fs::read_dir(&path) else {
                continue;
            };
            let mut kids: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            kids.sort();
            for kid in kids.into_iter().rev() {
                let skip = kid
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| GREP_SKIP_DIRS.contains(&n));
                if !skip {
                    stack.push((kid, depth + 1));
                }
            }
        } else if meta.is_file() && meta.len() <= GREP_MAX_FILE_BYTES {
            files += 1;
            if files > GREP_MAX_FILES {
                capped = true;
                break;
            }
            let mut bytes = Vec::new();
            let Ok(file) = std::fs::File::open(&path) else {
                continue;
            };
            if file
                .take(GREP_MAX_FILE_BYTES)
                .read_to_end(&mut bytes)
                .is_err()
                || bytes.contains(&0)
            {
                continue;
            }
            for (i, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
                if line.to_lowercase().contains(&needle) {
                    let shown: String = line.chars().take(300).collect();
                    hits.push(format!("{}:{}: {}", path.display(), i + 1, shown));
                    if hits.len() >= GREP_MAX_MATCHES {
                        capped = true;
                        break;
                    }
                }
            }
            if capped {
                break;
            }
        }
    }

    if hits.is_empty() {
        return Ok("no matches".to_string());
    }
    let mut out = hits.join("\n");
    if capped {
        out.push_str("\n... [search stopped at a limit; narrow the path or pattern]");
    }
    Ok(out)
}

#[cfg(not(target_os = "windows"))]
fn pick_unix_shell() -> &'static str {
    const CANDIDATES: [&str; 4] = [
        "/bin/bash",
        "/usr/bin/bash",
        "/usr/local/bin/bash",
        "/opt/homebrew/bin/bash",
    ];
    for p in CANDIDATES {
        if Path::new(p).exists() {
            return p;
        }
    }
    "/bin/sh"
}

fn decode_console_output(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }

    #[cfg(target_os = "windows")]
    {
        let (oem, ..) = encoding_rs::IBM866.decode(bytes);
        if !oem.contains('\u{FFFD}') {
            return oem.into_owned();
        }
        let (ansi, ..) = encoding_rs::WINDOWS_1251.decode(bytes);
        if !ansi.contains('\u{FFFD}') {
            return ansi.into_owned();
        }
        String::from_utf8_lossy(bytes).into_owned()
    }

    #[cfg(not(target_os = "windows"))]
    {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn kills_by_pattern(command: &str) -> bool {
    let low = command.to_lowercase();
    low.contains("pkill -f") || low.contains("pkill -9 -f") || low.contains("killall")
}

fn truncate_text(s: String) -> String {
    match s.char_indices().nth(MAX_OUTPUT_CHARS) {
        Some((idx, _)) => format!(
            "{}\n... [output truncated at {} chars]",
            &s[..idx],
            MAX_OUTPUT_CHARS
        ),
        None => s,
    }
}

fn strip_quotes(s: &str) -> &str {
    let b = s.as_bytes();
    if b.len() >= 2
        && ((b[0] == b'"' && b[b.len() - 1] == b'"') || (b[0] == b'\'' && b[b.len() - 1] == b'\''))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn expand_vars(input: &str) -> String {
    let work = if input == "~" || input.starts_with("~/") || input.starts_with("~\\") {
        match home_dir() {
            Some(h) => format!("{}{}", h.display(), &input[1..]),
            None => input.to_string(),
        }
    } else {
        input.to_string()
    };

    let chars: Vec<char> = work.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(work.len());
    let mut i = 0;

    while i < n {
        let c = chars[i];

        if c == '%' {
            if let Some(j) = (i + 1..n).find(|&j| chars[j] == '%') {
                let name: String = chars[i + 1..j].iter().collect();
                if !name.is_empty() {
                    out.push_str(&std::env::var(&name).unwrap_or_default());
                    i = j + 1;
                    continue;
                }
            }
        } else if c == '$' {
            if i + 1 < n && chars[i + 1] == '{' {
                if let Some(j) = (i + 2..n).find(|&j| chars[j] == '}') {
                    let mut name: String = chars[i + 2..j].iter().collect();
                    if let Some(rest) = name.strip_prefix("env:") {
                        name = rest.to_string();
                    }
                    out.push_str(&std::env::var(&name).unwrap_or_default());
                    i = j + 1;
                    continue;
                }
            } else {
                let mut k = i + 1;
                let tail: String = chars[k..].iter().collect();
                if tail.to_lowercase().starts_with("env:") {
                    k += 4;
                }
                let start = k;
                while k < n && (chars[k].is_alphanumeric() || chars[k] == '_') {
                    k += 1;
                }
                if k > start {
                    let name: String = chars[start..k].iter().collect();
                    out.push_str(&std::env::var(&name).unwrap_or_default());
                    i = k;
                    continue;
                }
            }
        }

        out.push(c);
        i += 1;
    }

    out
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn strip_unc(p: &Path) -> String {
    let s = p.display().to_string();
    s.strip_prefix(r"\\?\").map(|x| x.to_string()).unwrap_or(s)
}

async fn kill_process_tree(pid: Option<u32>) {
    let Some(pid) = pid else { return };

    #[cfg(unix)]
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }

    #[cfg(windows)]
    {
        let _ = tokio::process::Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .output()
            .await;
    }
}

#[async_trait::async_trait]
impl SkillModule for ShellExecutor {
    fn get_metadata(&self) -> &ModuleMetadata {
        &self.metadata
    }

    fn health_check(&self) -> bool {
        true
    }

    fn available_methods(&self) -> Vec<MethodInfo> {
        let looking = |method: &str, description: &str, args: &str| MethodInfo {
            method: method.to_string(),
            description: description.to_string(),
            args_description: args.to_string(),
            read_only: true,
        };
        vec![
            looking(
                "read_file",
                "Read a text file. Read-only: never starts a program and never writes; \
                 usable in plan and watch modes. Regular files only.",
                "A path (relative to the current directory, or absolute).",
            ),
            looking(
                "list_dir",
                "List a directory: type, size and name of each entry. Read-only; never \
                 starts a program.",
                "A path. Empty means the current directory.",
            ),
            looking(
                "stat",
                "Say whether a path exists and what it is (file, directory, symlink), its \
                 size and modification time. Read-only.",
                "A path.",
            ),
            looking(
                "grep",
                "Search text files under a path for a literal, case-insensitive string; \
                 prints path:line: text. Read-only; no regex, no shell.",
                "pattern | path. The path is optional (default: current directory). \
                 Example: TODO | src",
            ),
            looking(
                "pwd",
                "Show the current working directory of this caller. Read-only.",
                "Nothing. Pass an empty string.",
            ),
            MethodInfo {
                method: String::from("execute_command"),
                description: String::from(
                    "Execute ANY shell command or program and return its combined output \
                 (run programs, build projects, write files, run python/node scripts, \
                 git, package managers, etc.).",
                ),
                args_description: String::from(
                    "A single command string.\n\
                 - Windows: run through PowerShell (UTF-8 forced, ExecutionPolicy \
                 Bypass). Use PowerShell syntax, e.g. Set-Content -Path file.py -Value '...', \
                 python script.py, Get-ChildItem C:\\Users, cargo build.\n\
                 - Linux/macOS: run through bash (falls back to sh). Full bash syntax \
                 works: pipes, &&, redirects, heredocs (cat > f.py << 'EOF' ... EOF), \
                 subshells. E.g. python3 script.py, ls -la /home.\n\
                 Pipes/redirects and multi-statement commands (a; b | c) work. Native \
                 exit codes are honored (a successful cargo build is NOT a failure). \
                 To write a file, either redirect/heredoc (bash) or use Set-Content/Out-File \
                 (PowerShell), then run it as a separate or chained command.\n\
                 A STANDALONE cd/Set-Location persists across calls (virtual cwd, since \
                 each call is a fresh process); inside a compound command it only affects \
                 that one invocation - prefer passing paths explicitly (--manifest-path, \
                 -Path). Commands are killed after 300s.\n\
                 STDIN IS CLOSED: nothing can be typed in response to a prompt, so any \
                 command that waits for input hangs until the timeout kills it. Always \
                 pass non-interactive flags (apt-get -y, npm init -y, git commit -m, \
                 ssh -o BatchMode=yes) or pipe the answers in.\n\
                 Output is truncated at 200000 characters, with a marker at the cut - \
                 filter noisy commands (Select-Object -First, head, grep) instead of \
                 dumping whole logs.\n\
                 On failure the error text carries the exit code plus the captured \
                 [STDOUT] and [STDERR] sections, so a non-zero exit still shows whatever \
                 the command printed before dying - read them before retrying.",
                ),
                read_only: false,
            },
        ]
    }

    async fn execute(&self, method: &str, args: &str) -> Result<SkillOutput, SkillError> {
        match method {
            "execute_command" => {}
            "read_file" | "list_dir" | "stat" | "grep" | "pwd" => {
                return self.look(method, args);
            }
            _ => {
                return Err(SkillError::NotFound(format!(
                    "Unknown method '{}', expected 'execute_command', 'read_file', \
                     'list_dir', 'stat', 'grep' or 'pwd'",
                    method
                )));
            }
        }
        if args.trim().is_empty() {
            return Err(SkillError::InvalidArgs("Empty command".to_string()));
        }

        if let Some(result) = self.try_intercept_cd(args) {
            return match result {
                Ok(message) => Ok(SkillOutput::Text(message)),
                Err(message) => Err(SkillError::ExecutionFailed(message)),
            };
        }

        let cwd = self.cwd_of(&caller_key());

        let mut command;

        #[cfg(target_os = "windows")]
        {
            let wrapped = format!(
                "$ProgressPreference='SilentlyContinue'; \
                [Console]::OutputEncoding=[System.Text.Encoding]::UTF8; \
                [Console]::InputEncoding=[System.Text.Encoding]::UTF8; \
                $OutputEncoding=[System.Text.Encoding]::UTF8; \
                $PSDefaultParameterValues['Get-Content:Encoding']='utf8'; \
                $ErrorActionPreference='Stop'; \
                try {{ \
                    & {{\n{}\n}} | Out-String -Width {}; \
                    if ($null -ne $LASTEXITCODE -and $LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }} \
                    exit 0 \
                }} catch {{ \
                    [Console]::Error.WriteLine($_.Exception.Message); \
                    exit 1 \
                }}",
                args, PS_OUTPUT_WIDTH
            );

            command = tokio::process::Command::new("powershell");
            command.args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &wrapped,
            ]);
        }

        #[cfg(not(target_os = "windows"))]
        {
            command = tokio::process::Command::new(pick_unix_shell());
            command.args(["-c", args]);
        }

        command.current_dir(&cwd);
        command.stdout(std::process::Stdio::piped());
        command.stderr(std::process::Stdio::piped());
        command.stdin(std::process::Stdio::null());
        command.kill_on_drop(true);

        #[cfg(unix)]
        unsafe {
            command.pre_exec(|| {
                if libc::setpgid(0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        #[cfg(windows)]
        {
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            command.creation_flags(CREATE_NEW_PROCESS_GROUP);
        }

        let child = command.spawn().map_err(|e| {
            SkillError::ExecutionFailed(format!("Failed to execute command: {}", e))
        })?;
        let pid = child.id();

        let output = match tokio::time::timeout(COMMAND_TIMEOUT, child.wait_with_output()).await {
            Ok(Ok(output)) => output,
            Ok(Err(e)) => {
                return Err(SkillError::ExecutionFailed(format!(
                    "Failed to wait for command: {}",
                    e
                )));
            }
            Err(_elapsed) => {
                kill_process_tree(pid).await;
                return Err(SkillError::ExecutionFailed(format!(
                    "[TIMEOUT] Command exceeded {}s and was killed: {}",
                    COMMAND_TIMEOUT.as_secs(),
                    args
                )));
            }
        };

        let stdout = truncate_text(decode_console_output(&output.stdout));
        let stderr = truncate_text(decode_console_output(&output.stderr));

        if !output.status.success() {
            let code = output
                .status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "signal".to_string());

            let mut msg = format!("Command exited with status {}", code);

            let low = stderr.to_lowercase();
            if low.contains("access denied")
                || low.contains("permission denied")
                || low.contains("requires elevation")
                || low.contains("отказано")
                || low.contains("доступ")
            {
                msg.push_str(
                    " (looks like a permissions problem — on Windows run elevated, \
                     on Unix consider sudo)",
                );
            } else if low.contains("command not found")
                || low.contains("is not recognized")
                || low.contains("no such file or directory")
            {
                msg.push_str(
                    " (program not found — check it is installed and on PATH; \
                     JumaBek inherits the PATH of the process that launched it)",
                );
            } else if output.status.code().is_none() && kills_by_pattern(args) {
                msg.push_str(
                    " (killed by a signal, and the command matches processes by pattern — \
                     pkill -f and killall match whole command lines, including the line of \
                     the shell running this very command, so the pattern killed the shell \
                     itself and nothing after it ran. Match something longer that only the \
                     target has, such as pkill -f '/node_modules/.bin/vite', or find the pid \
                     first and kill that pid)",
                );
            }

            if !stdout.trim().is_empty() {
                msg.push_str(&format!("\n[STDOUT]\n{}", stdout.trim()));
            }
            if !stderr.trim().is_empty() {
                msg.push_str(&format!("\n[STDERR]\n{}", stderr.trim()));
            }
            return Err(SkillError::ExecutionFailed(msg));
        }

        let mut result_text = if stdout.trim().is_empty() {
            "Command executed successfully (no output)".to_string()
        } else {
            stdout
        };
        if !stderr.trim().is_empty() {
            result_text.push_str(&format!("\n[STDERR]\n{}", stderr.trim()));
        }

        Ok(SkillOutput::Text(result_text))
    }
}

#[tokio::main]
async fn main() {
    jumabek_sdk::runtime::run_skill(ShellExecutor::new())
        .await
        .unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_caller_starts_from_the_process_directory() {
        let skill = ShellExecutor::new();
        assert_eq!(skill.cwd_of("agent-a"), process_default_cwd());
        assert_eq!(skill.cwd_of("agent-b"), process_default_cwd());
    }

    #[test]
    fn one_callers_cd_does_not_move_another() {
        let skill = ShellExecutor::new();
        let elsewhere = std::env::temp_dir().canonicalize().expect("temp dir");

        skill
            .virtual_cwd
            .lock()
            .unwrap()
            .insert("agent-a".to_string(), elsewhere.clone());

        assert_eq!(skill.cwd_of("agent-a"), elsewhere);
        assert_eq!(
            skill.cwd_of("agent-b"),
            process_default_cwd(),
            "one agent's cd relocated another"
        );
    }

    #[test]
    fn a_caller_that_sends_no_identity_gets_one_shared_directory() {
        assert_eq!(caller_key(), NO_CALLER, "outside a call there is no caller");

        let skill = ShellExecutor::new();
        let elsewhere = std::env::temp_dir().canonicalize().expect("temp dir");
        skill
            .virtual_cwd
            .lock()
            .unwrap()
            .insert(NO_CALLER.to_string(), elsewhere.clone());

        assert_eq!(skill.cwd_of(NO_CALLER), elsewhere);
    }

    #[test]
    fn a_pattern_kill_is_recognised_however_it_is_written() {
        for command in [
            "pkill -f vite",
            "pkill -9 -f vite",
            "killall node",
            "echo start; PKILL -F Vite; echo done",
        ] {
            assert!(kills_by_pattern(command), "missed: {command}");
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .canonicalize()
            .expect("temp dir")
            .join(format!("shell_executor_ro_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn run(skill: &ShellExecutor, method: &str, args: &str) -> Result<SkillOutput, SkillError> {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(skill.execute(method, args))
    }

    fn text(out: Result<SkillOutput, SkillError>) -> String {
        match out.expect("call failed") {
            SkillOutput::Text(t) => t,
            other => panic!("not text: {other:?}"),
        }
    }

    #[test]
    fn the_looking_methods_are_declared_read_only_and_execute_is_not() {
        for m in ShellExecutor::new().available_methods() {
            assert_eq!(
                m.read_only,
                m.method != "execute_command",
                "wrong flag on {}",
                m.method
            );
        }
    }

    #[test]
    fn read_only_methods_read_files_and_directories() {
        let dir = scratch("reads");
        std::fs::write(dir.join("a.txt"), "hello\nNeedle here\n").unwrap();
        let skill = ShellExecutor::new();
        let d = dir.display().to_string();

        assert!(text(run(&skill, "read_file", &format!("{d}/a.txt"))).contains("hello"));
        assert!(text(run(&skill, "list_dir", &d)).contains("a.txt"));
        assert!(text(run(&skill, "stat", &format!("{d}/a.txt"))).contains("type: file"));
        assert!(text(run(&skill, "stat", &format!("{d}/nope"))).contains("exists: false"));
        let found = text(run(&skill, "grep", &format!("needle | {d}")));
        assert!(found.contains("a.txt:2:"), "{found}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_syntax_in_a_read_only_argument_is_never_interpreted() {
        let dir = scratch("inject");
        let d = dir.display().to_string();
        let marker = dir.join("marker");
        let skill = ShellExecutor::new();

        for (method, args) in [
            ("read_file", format!("{d}/x; touch {}", marker.display())),
            ("read_file", format!("$(touch {})", marker.display())),
            ("list_dir", format!("{d} && touch {}", marker.display())),
            ("stat", format!("{d}/a | tee {}", marker.display())),
            ("grep", format!("x > {}", marker.display())),
            ("grep", format!("x | {d}; touch {}", marker.display())),
        ] {
            let _ = run(&skill, method, &args);
            assert!(!marker.exists(), "{method} {args} created a file");
        }
        assert!(
            std::fs::read_dir(&dir).unwrap().next().is_none(),
            "the directory was written to"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn there_is_no_way_to_write_through_the_read_only_methods() {
        let skill = ShellExecutor::new();
        for method in ["write_file", "delete", "remove", "mkdir", "exec", "run"] {
            assert!(
                matches!(run(&skill, method, "x"), Err(SkillError::NotFound(_))),
                "{method} is not a method"
            );
        }
        // A redirect is only an odd file name, and naming a missing file fails.
        let dir = scratch("redirect");
        let target = dir.join("out.txt");
        let args = format!("/etc/hostname > {}", target.display());
        assert!(run(&skill, "read_file", &args).is_err());
        assert!(!target.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn secret_files_cannot_be_read_or_searched() {
        let dir = scratch("secrets");
        let d = dir.display().to_string();
        let skill = ShellExecutor::new();
        for name in [
            "secrets.toml",
            ".env",
            ".env.local",
            "id_ed25519",
            "k.pem",
            "a.key",
        ] {
            std::fs::write(dir.join(name), "token = \"hunter2\"\n").unwrap();
            assert!(
                matches!(
                    run(&skill, "read_file", &format!("{d}/{name}")),
                    Err(SkillError::InvalidArgs(_))
                ),
                "{name} was readable"
            );
        }
        std::fs::create_dir_all(dir.join(".ssh")).unwrap();
        std::fs::write(dir.join(".ssh").join("config"), "hunter2").unwrap();
        std::fs::write(dir.join("plain.txt"), "nothing here").unwrap();

        assert_eq!(
            text(run(&skill, "grep", &format!("hunter2 | {d}"))),
            "no matches"
        );
        assert!(run(&skill, "grep", &format!("hunter2 | {d}/secrets.toml")).is_err());
        assert!(run(&skill, "read_file", &format!("{d}/.ssh/config")).is_err());
        // Names are visible, contents are not.
        assert!(text(run(&skill, "list_dir", &d)).contains("secrets.toml"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_to_a_secret_file_is_refused_and_a_symlinked_root_still_searches() {
        let dir = scratch("symlink");
        let real = dir.join("secrets.toml");
        std::fs::write(&real, "hunter2").unwrap();
        let link = dir.join("innocent.txt");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let skill = ShellExecutor::new();

        assert!(run(&skill, "read_file", &link.display().to_string()).is_err());
        assert_eq!(
            text(run(&skill, "grep", &format!("hunter2 | {}", dir.display()))),
            "no matches"
        );

        let open = scratch("symroot");
        std::fs::write(open.join("a.txt"), "findme").unwrap();
        let rootlink = dir.join("rootlink");
        std::os::unix::fs::symlink(&open, &rootlink).unwrap();
        let found = text(run(
            &skill,
            "grep",
            &format!("findme | {}", rootlink.display()),
        ));
        assert!(found.contains("a.txt:1:"), "{found}");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&open);
    }

    #[test]
    fn a_session_file_is_refused_and_stream_markers_are_recognised() {
        let dir = scratch("session");
        let f = dir.join("telegram.session");
        std::fs::write(&f, [0u8, 1, 2]).unwrap();
        let skill = ShellExecutor::new();
        assert!(run(&skill, "read_file", &f.display().to_string()).is_err());
        let _ = std::fs::remove_dir_all(&dir);

        assert!(is_secret_path(Path::new(r"\\?\C:\x/secrets.toml")));
        assert!(is_secret_path(Path::new(r"C:\x\.ssh\config")));
        assert!(!is_secret_path(Path::new(r"\\?\C:\x/plain.txt")));
        assert!(has_stream_marker(r"C:\x\secrets.toml::$DATA"));
        assert!(has_stream_marker(r"\\?\C:\x\a.txt:hidden"));
        assert!(!has_stream_marker(r"C:\x\a.txt"));
        assert!(!has_stream_marker(r"\\?\C:\x\a.txt"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_environ_cannot_be_read_or_searched() {
        let skill = ShellExecutor::new();
        assert!(run(&skill, "read_file", "/proc/self/environ").is_err());
        assert!(run(&skill, "grep", "PATH | /proc/self").is_err());
    }

    #[test]
    fn read_only_methods_reject_empty_and_odd_arguments() {
        let skill = ShellExecutor::new();
        for (m, a) in [
            ("read_file", ""),
            ("stat", "  "),
            ("grep", ""),
            ("read_file", "a\0b"),
        ] {
            assert!(
                matches!(run(&skill, m, a), Err(SkillError::InvalidArgs(_))),
                "{m} {a:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_non_regular_file_is_refused_not_read() {
        let skill = ShellExecutor::new();
        assert!(matches!(
            run(&skill, "read_file", "/dev/null"),
            Err(SkillError::InvalidArgs(_))
        ));
    }

    #[test]
    fn an_ordinary_kill_is_left_alone() {
        for command in ["kill -9 4213", "ls -la", "cargo build", "kill $(cat pid)"] {
            assert!(
                !kills_by_pattern(command),
                "would blame self-termination for: {command}"
            );
        }
    }
}
