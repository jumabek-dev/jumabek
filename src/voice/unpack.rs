use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub bytes: u64,
    pub entries: usize,
}

struct Budget {
    bytes: u64,
    entries: usize,
}

impl Budget {
    fn entry(&mut self) -> Result<(), String> {
        self.entries = self
            .entries
            .checked_sub(1)
            .ok_or_else(|| "the archive holds too many entries".to_string())?;
        Ok(())
    }

    fn write(&mut self, from: &mut dyn Read, to: &Path) -> Result<(), String> {
        let shown = to.display();
        let mut out =
            std::fs::File::create(to).map_err(|e| format!("cannot write {shown}: {e}"))?;
        let copied = std::io::copy(&mut from.take(self.bytes.saturating_add(1)), &mut out)
            .map_err(|e| format!("cannot unpack {shown}: {e}"))?;
        self.bytes = self
            .bytes
            .checked_sub(copied)
            .ok_or_else(|| "the archive unpacks to more than is allowed".to_string())?;
        Ok(())
    }
}

fn special_on_windows(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default();
    let stem = stem.trim().to_ascii_uppercase();
    let numbered = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|number| number.len() == 1 && number.bytes().all(|b| b.is_ascii_digit()));
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    );
    device || numbered || part.ends_with(['.', ' '])
}

fn inside(name: &str) -> Result<PathBuf, String> {
    let refuse = || format!("the archive holds an entry that leaves its folder: {name}");
    if name.starts_with('/') || name.contains('\\') || (cfg!(windows) && name.contains(':')) {
        return Err(refuse());
    }
    let mut path = PathBuf::new();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(refuse()),
            part if cfg!(windows) && special_on_windows(part) => return Err(refuse()),
            part => path.push(part),
        }
    }
    Ok(path)
}

fn parent_of(path: &Path) -> Result<(), String> {
    match path.parent() {
        Some(parent) => std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot make {}: {e}", parent.display())),
        None => Ok(()),
    }
}

pub fn zip(
    archive: &Path,
    into: &Path,
    limits: Limits,
    keep: &dyn Fn(&Path) -> bool,
) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| format!("cannot open the archive: {e}"))?;
    let mut zip =
        ::zip::ZipArchive::new(file).map_err(|e| format!("the archive cannot be read: {e}"))?;
    let mut budget = Budget {
        bytes: limits.bytes,
        entries: limits.entries,
    };
    for index in 0..zip.len() {
        let mut entry = zip
            .by_index(index)
            .map_err(|e| format!("the archive cannot be read: {e}"))?;
        budget.entry()?;
        let relative = inside(entry.name())?;
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(format!("the archive holds a link: {}", entry.name()));
        }
        if entry.is_dir() || relative.as_os_str().is_empty() || !keep(&relative) {
            continue;
        }
        let target = into.join(&relative);
        parent_of(&target)?;
        budget.write(&mut entry, &target)?;
    }
    Ok(())
}

pub fn tar_gz(archive: &Path, into: &Path, limits: Limits) -> Result<(), String> {
    let broken = |e: std::io::Error| format!("the archive cannot be read: {e}");
    let file = std::fs::File::open(archive).map_err(|e| format!("cannot open the archive: {e}"))?;
    let mut tar = ::tar::Archive::new(flate2::read::GzDecoder::new(file));
    let mut budget = Budget {
        bytes: limits.bytes,
        entries: limits.entries,
    };
    let mut links = Vec::new();
    for entry in tar.entries().map_err(broken)? {
        let mut entry = entry.map_err(broken)?;
        budget.entry()?;
        let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let target = into.join(inside(&name)?);
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            std::fs::create_dir_all(&target)
                .map_err(|e| format!("cannot make {}: {e}", target.display()))?;
        } else if kind.is_file() {
            parent_of(&target)?;
            let mode = entry.header().mode().unwrap_or(0o644);
            budget.write(&mut entry, &target)?;
            set_mode(&target, mode)?;
        } else if kind.is_symlink() {
            let to = entry
                .link_name_bytes()
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .ok_or_else(|| format!("the archive holds a link to nothing: {name}"))?;
            check_link(into, &target, &to)?;
            links.push((target, to));
        } else {
            return Err(format!(
                "the archive holds an entry that is neither a file, a folder nor a link: {name}"
            ));
        }
    }
    make_links(into, &links)
}

fn check_link(into: &Path, link: &Path, to: &str) -> Result<(), String> {
    let refuse = || {
        format!(
            "the archive holds a link that points outside its folder: {} -> {to}",
            link.display()
        )
    };
    if to.starts_with('/') || to.contains('\\') || (cfg!(windows) && to.contains(':')) {
        return Err(refuse());
    }
    let relative = link.strip_prefix(into).map_err(|_| refuse())?;
    let mut depth = relative.components().count().saturating_sub(1);
    for part in to.split('/') {
        match part {
            "" | "." => {}
            ".." => depth = depth.checked_sub(1).ok_or_else(refuse)?,
            _ => depth += 1,
        }
    }
    Ok(())
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o755 | 0o600))
        .map_err(|e| format!("cannot set the mode of {}: {e}", path.display()))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<(), String> {
    Ok(())
}

#[cfg(unix)]
fn make_links(into: &Path, links: &[(PathBuf, String)]) -> Result<(), String> {
    for (link, to) in links {
        parent_of(link)?;
        let through_a_link = link
            .ancestors()
            .skip(1)
            .take_while(|folder| *folder != into)
            .any(|folder| folder.is_symlink());
        if through_a_link {
            return Err(format!(
                "the archive holds a link inside a link: {}",
                link.display()
            ));
        }
        std::os::unix::fs::symlink(to, link)
            .map_err(|e| format!("cannot make the link {}: {e}", link.display()))?;
    }
    let root = into
        .canonicalize()
        .map_err(|e| format!("cannot read {}: {e}", into.display()))?;
    for (link, to) in links {
        if !link
            .canonicalize()
            .is_ok_and(|found| found.starts_with(&root))
        {
            let _ = std::fs::remove_file(link);
            return Err(format!(
                "the archive holds a link that points outside its folder: {} -> {to}",
                link.display()
            ));
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn make_links(_into: &Path, links: &[(PathBuf, String)]) -> Result<(), String> {
    match links.first() {
        Some((link, _)) => Err(format!("the archive holds a link: {}", link.display())),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::Write;

    use crate::voice::speakers::scratch::Dir;

    const LIMITS: Limits = Limits {
        bytes: 1024,
        entries: 8,
    };

    fn zip_of(dir: &Dir, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = dir.path().join("made.zip");
        let mut writer = ::zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let options = ::zip::write::SimpleFileOptions::default()
            .compression_method(::zip::CompressionMethod::Stored);
        for (name, body) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(body).unwrap();
        }
        writer.finish().unwrap();
        path
    }

    fn tar_of(dir: &Dir, name: &str, kind: ::tar::EntryType, link: &str) -> PathBuf {
        let path = dir.path().join("made.tar.gz");
        let gzip = flate2::write::GzEncoder::new(
            std::fs::File::create(&path).unwrap(),
            flate2::Compression::fast(),
        );
        let mut builder = ::tar::Builder::new(gzip);
        let mut header = ::tar::Header::new_gnu();
        header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(kind);
        header.as_mut_bytes()[157..157 + link.len()].copy_from_slice(link.as_bytes());
        header.set_size(0);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append(&header, std::io::empty()).unwrap();
        builder.into_inner().unwrap().finish().unwrap();
        path
    }

    fn out(dir: &Dir) -> PathBuf {
        let into = dir.path().join("out");
        std::fs::create_dir_all(&into).unwrap();
        into
    }

    #[test]
    fn device_names_and_trailing_dots_or_spaces_are_special_on_windows() {
        let special = [
            "NUL", "nul.txt", "CON", "COM1", "LPT1", "AUX.txt", "CONIN$", "conout$", "a.", "a ",
        ];
        for name in special {
            assert!(special_on_windows(name), "{name}");
        }
        for name in ["console.py", "null", "com10", "auxiliary", ".hidden"] {
            assert!(!special_on_windows(name), "{name}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn an_archive_entry_named_after_a_device_is_refused() {
        let dir = Dir::new();
        let archive = zip_of(&dir, &[("sub/AUX.txt", b"x")]);

        let err = zip(&archive, &out(&dir), LIMITS, &|_| true).unwrap_err();

        assert!(err.contains("leaves its folder"), "{err}");
    }

    #[test]
    fn a_zip_entry_that_climbs_out_of_its_folder_is_refused() {
        let dir = Dir::new();
        let archive = zip_of(&dir, &[("../escaped.txt", b"x")]);

        let err = zip(&archive, &out(&dir), LIMITS, &|_| true).unwrap_err();

        assert!(err.contains("leaves its folder"), "{err}");
        assert!(!dir.path().join("escaped.txt").exists());
    }

    #[test]
    fn a_tar_entry_that_climbs_out_of_its_folder_is_refused() {
        let dir = Dir::new();
        let archive = tar_of(&dir, "a/../../escaped.txt", ::tar::EntryType::Regular, "");

        let err = tar_gz(&archive, &out(&dir), LIMITS).unwrap_err();

        assert!(err.contains("leaves its folder"), "{err}");
        assert!(!dir.path().join("escaped.txt").exists());
    }

    #[test]
    fn a_tar_link_that_points_outside_its_folder_is_refused() {
        let dir = Dir::new();
        let archive = tar_of(&dir, "a/link", ::tar::EntryType::Symlink, "../../outside");

        let err = tar_gz(&archive, &out(&dir), LIMITS).unwrap_err();

        assert!(err.contains("points outside"), "{err}");
    }

    #[test]
    fn an_archive_that_unpacks_past_the_limit_is_refused() {
        let dir = Dir::new();
        let archive = zip_of(&dir, &[("big", &[0u8; 2000])]);

        let err = zip(&archive, &out(&dir), LIMITS, &|_| true).unwrap_err();

        assert!(err.contains("more than is allowed"), "{err}");
    }
}
