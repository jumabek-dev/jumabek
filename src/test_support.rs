//! Helpers shared by tests that need a built skill binary.

use std::path::PathBuf;

/// Finds a workspace binary (for example `shell_executor`) built by `cargo build --workspace`.
///
/// The test executable may live in `target/<profile>/deps`, or, with a separate
/// `build.build-dir`, somewhere like `target/<profile>/build/<pkg>/<hash>/out`. So the
/// lookup does not assume a fixed depth: it checks `CARGO_TARGET_DIR`, then every ancestor of
/// the test executable (and its `debug`/`release` children). If nothing is found it returns the
/// most likely path, so a failure message still names where the binary was expected.
pub fn built_binary(name: &str) -> PathBuf {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().expect("test executable has a path");

    let mut roots: Vec<PathBuf> = Vec::new();
    roots.extend(exe.ancestors().skip(1).map(PathBuf::from));
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR") {
        roots.push(PathBuf::from(dir));
    }
    roots.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"));

    let (first, second) = if cfg!(debug_assertions) {
        ("debug", "release")
    } else {
        ("release", "debug")
    };

    for root in &roots {
        for candidate in [
            root.join(&file),
            root.join(first).join(&file),
            root.join(second).join(&file),
        ] {
            if candidate.is_file() {
                return candidate;
            }
        }
    }

    let mut dir = exe;
    dir.pop();
    if dir.ends_with("deps") {
        dir.pop();
    }
    dir.join(file)
}
