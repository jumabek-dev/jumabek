use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;

use crate::embedding::consent::{self, Decision};
use crate::embedding::model::{self, ModelSpec, Progress, Status};

fn locate(spec: &ModelSpec) -> Result<(PathBuf, PathBuf), String> {
    let root =
        model::models_root().ok_or_else(|| "cannot resolve the home directory".to_string())?;
    let dir = model::model_dir(&root, spec);
    Ok((root, dir))
}

pub fn status_lines() -> Vec<String> {
    let spec = ModelSpec::e5_small();
    let Ok((root, dir)) = locate(&spec) else {
        return vec!["cannot resolve the home directory".to_string()];
    };
    let current = model::status(&dir, &spec);
    let mut lines = vec![
        format!("model     {}", spec.tag()),
        format!("folder    {}", dir.display()),
        format!("state     {}", current.describe(&spec)),
    ];
    if current != Status::Installed {
        if consent::declined(&model::consent_file(&root), &spec) {
            lines.push("answer    you declined the download; it is not offered again".to_string());
        }
        lines.push(format!(
            "install   `jumabek model download` ({})",
            model::APPROX_SIZE
        ));
    }
    lines
}

pub fn status() {
    println!();
    for line in status_lines() {
        println!("  {line}");
    }
    println!();
}

pub async fn download() -> Result<(), String> {
    let spec = ModelSpec::e5_small();
    let (root, dir) = locate(&spec)?;
    if model::status(&dir, &spec) == Status::Installed {
        println!("  {} is already installed", spec.tag());
        return Ok(());
    }

    println!(
        "  downloading {} ({}) into {}",
        spec.tag(),
        model::APPROX_SIZE,
        dir.display()
    );
    let mut shown: Option<(String, u64)> = None;
    let mut show = |p: &Progress| {
        let percent = (p.done * 100).checked_div(p.total).unwrap_or(100);
        if shown.as_ref() == Some(&(p.file.to_string(), percent)) {
            return;
        }
        shown = Some((p.file.to_string(), percent));
        print!("\r  {:<20} {:>3}%", p.file, percent);
        if p.done >= p.total {
            println!();
        }
        let _ = std::io::stdout().flush();
    };
    model::download(&spec, &dir, &mut show).await?;

    consent::forget(&model::consent_file(&root));
    println!("  installed: smart search is on");
    Ok(())
}

pub fn remove() -> Result<(), String> {
    let spec = ModelSpec::e5_small();
    let (root, dir) = locate(&spec)?;
    let removed = model::remove(&dir).map_err(|e| {
        format!(
            "cannot remove {}: {e}. Close any running JumaBek and try again",
            dir.display()
        )
    })?;
    if removed {
        println!("  removed {}; search falls back to plain text", spec.name);
    } else {
        println!("  {} was not installed", spec.name);
    }
    let _ = consent::record_declined(&model::consent_file(&root), &spec);
    Ok(())
}

pub async fn offer() -> Result<(), String> {
    let spec = ModelSpec::e5_small();
    let (root, dir) = locate(&spec)?;
    let state = model::consent_file(&root);
    let interactive = std::io::stdin().is_terminal();
    let decision = consent::decide(
        &model::status(&dir, &spec),
        consent::declined(&state, &spec),
        interactive,
    );

    match decision {
        Decision::AlreadyInstalled | Decision::Declined => Ok(()),
        Decision::NobodyToAsk => {
            println!(
                "  smart search needs a model ({}): run `jumabek model download` to get it",
                model::APPROX_SIZE
            );
            Ok(())
        }
        Decision::Ask => {
            print!(
                "  Download the model for smart search (\u{2248}{})? [y/N] ",
                model::APPROX_SIZE
            );
            let _ = std::io::stdout().flush();
            let mut answer = String::new();
            std::io::stdin()
                .lock()
                .read_line(&mut answer)
                .map_err(|e| e.to_string())?;
            if crate::update::asked_yes(&answer) {
                download().await
            } else {
                consent::record_declined(&state, &spec)
                    .map_err(|e| format!("cannot remember the answer: {e}"))?;
                println!("  left out; `jumabek model download` gets it any time.");
                Ok(())
            }
        }
    }
}
