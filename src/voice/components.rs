use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::embedding::model::{self, FileSpec, ModelSpec, Status};
use crate::voice::installed;

#[derive(Debug, Clone, Copy)]
pub struct Component {
    pub name: &'static str,
    pub version: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    pub licence: &'static str,
    pub destination: &'static str,
}

pub const SPEAKER: Component = Component {
    name: "speaker-campplus",
    version: "campplus-zh_en-16k-192",
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx",
    size: 28_281_165,
    sha256: "53cab20ba8f2eb2f6e2d89ecc18e88ef3222169b61b4419cbc13666744a4574b",
    licence: "Apache-2.0 weights; the training data is undisclosed, so commercial use is unconfirmed",
    destination: "models/speaker-campplus",
};

impl Component {
    fn base_and_file(&self) -> (&'static str, &'static str) {
        self.url.rsplit_once('/').unwrap_or(("", self.url))
    }

    pub fn dir(&self, home: &Path) -> PathBuf {
        self.destination
            .split('/')
            .fold(home.to_path_buf(), |path, part| path.join(part))
    }

    pub fn file(&self, home: &Path) -> PathBuf {
        self.dir(home).join(self.base_and_file().1)
    }

    pub fn spec(&self) -> ModelSpec {
        let (base, file) = self.base_and_file();
        ModelSpec {
            name: self.name.to_string(),
            revision: self.version.to_string(),
            base_url: base.to_string(),
            files: vec![FileSpec {
                name: file.to_string(),
                size: self.size,
                sha256: self.sha256.to_string(),
            }],
        }
    }

    pub fn status(&self, home: &Path) -> Status {
        model::status(&self.dir(home), &self.spec())
    }

    pub fn verified(&self, home: &Path) -> bool {
        self.status(home) == Status::Installed
            && digest(&self.file(home)).is_ok_and(|found| found == self.sha256)
    }

    pub fn file_name(&self) -> &'static str {
        self.base_and_file().1
    }
}

fn digest(path: &Path) -> std::io::Result<String> {
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(model::hex(&hasher.finalize()));
        }
        hasher.update(&buffer[..read]);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    WindowsX64,
    LinuxX64,
    MacArm64,
    MacX64,
    Other,
}

impl Platform {
    pub fn of(os: &str, arch: &str) -> Platform {
        match (os, arch) {
            ("windows", "x86_64") => Platform::WindowsX64,
            ("linux", "x86_64") => Platform::LinuxX64,
            ("macos", "aarch64") => Platform::MacArm64,
            ("macos", "x86_64") => Platform::MacX64,
            _ => Platform::Other,
        }
    }

    pub fn current() -> Platform {
        Platform::of(std::env::consts::OS, std::env::consts::ARCH)
    }

    pub fn name(self) -> &'static str {
        match self {
            Platform::WindowsX64 => "Windows x64",
            Platform::LinuxX64 => "Linux x64",
            Platform::MacArm64 => "macOS on Apple silicon",
            Platform::MacX64 => "macOS on Intel",
            Platform::Other => "this platform",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    Small,
    Medium,
    Turbo,
}

impl Model {
    pub const ALL: [Model; 3] = [Model::Small, Model::Medium, Model::Turbo];

    pub fn name(self) -> &'static str {
        match self {
            Model::Small => "small",
            Model::Medium => "medium",
            Model::Turbo => "turbo",
        }
    }

    pub fn measured(self) -> &'static str {
        match self {
            Model::Small => "word errors: ru 17 %, en 15 %, kk 81 % · 2.3 s per phrase",
            Model::Medium => "word errors: ru 16 %, en 9 %, kk 72 % · 7 s per phrase",
            Model::Turbo => "word errors: ru 9 %, en 8 %, kk 43 % · 12 s per phrase",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Files,
    Archive,
    Programs(&'static [&'static str]),
    Python,
}

#[derive(Debug, Clone)]
pub struct Unit {
    pub name: String,
    pub version: String,
    pub parts: Vec<Component>,
    pub kind: Kind,
    pub unpacked: u64,
}

impl Unit {
    fn new(name: &str, parts: Vec<Component>, kind: Kind, unpacked: u64) -> Unit {
        Unit {
            name: name.to_string(),
            version: parts
                .first()
                .map(|part| part.version.to_string())
                .unwrap_or_default(),
            parts,
            kind,
            unpacked,
        }
    }

    pub fn dir(&self, home: &Path) -> PathBuf {
        home.join("voice")
            .join(&self.name)
            .join(installed::folder_for(home, &self.name, &self.version))
    }

    fn revised_version(&self, home: &Path) -> String {
        if self.kind != Kind::Python {
            return self.version.clone();
        }
        let pins: String = self.parts.iter().map(|part| part.sha256).collect();
        let digest: String = model::hex(&Sha256::digest(pins.as_bytes()))
            .chars()
            .take(8)
            .collect();
        let revised = format!("{}+{digest}", self.version);
        let record = installed::load(home);
        if record.entry(&self.name, &revised).is_some() {
            return revised;
        }
        let lacks_a_wheel = record
            .entry(&self.name, &self.version)
            .is_some_and(|entry| {
                self.parts.iter().skip(1).any(|part| {
                    let mut fields = part.file_name().split('-');
                    let marker = format!(
                        "/{}-{}.dist-info/",
                        fields.next().unwrap_or_default(),
                        fields.next().unwrap_or_default()
                    );
                    !entry.files.iter().any(|file| file.contains(&marker))
                })
            });
        if lacks_a_wheel {
            revised
        } else {
            self.version.clone()
        }
    }
}

#[derive(Debug, Clone)]
pub struct Catalog {
    pub whisper: Option<Unit>,
    pub models: Vec<(Model, Unit)>,
    pub speech: Option<Unit>,
    pub voices: Unit,
    pub player: Option<Unit>,
    pub speaker: Component,
}

impl Catalog {
    pub fn revised_for(mut self, home: &Path) -> Catalog {
        if let Some(speech) = &mut self.speech {
            speech.version = speech.revised_version(home);
        }
        self
    }

    pub fn model(&self, wanted: Model) -> Option<&Unit> {
        self.models
            .iter()
            .find(|(model, _)| *model == wanted)
            .map(|(_, unit)| unit)
    }

    pub fn for_platform(platform: Platform) -> Catalog {
        use crate::voice::manifest as pinned;

        let whisper = match platform {
            Platform::WindowsX64 => Some(pinned::WHISPER_WINDOWS),
            Platform::LinuxX64 => Some(pinned::WHISPER_LINUX),
            _ => None,
        }
        .map(|part| Unit::new("whisper-server", vec![part], Kind::Archive, 80_000_000));

        let speech = match platform {
            Platform::WindowsX64 => Some([
                pinned::PYTHON_WINDOWS,
                pinned::PIPER_WINDOWS,
                pinned::ORT_WINDOWS,
                pinned::NUMPY_WINDOWS,
                pinned::PROTOBUF_WINDOWS,
            ]),
            Platform::LinuxX64 => Some([
                pinned::PYTHON_LINUX,
                pinned::PIPER_LINUX,
                pinned::ORT_LINUX,
                pinned::NUMPY_LINUX,
                pinned::PROTOBUF_LINUX,
            ]),
            Platform::MacArm64 => Some([
                pinned::PYTHON_MAC,
                pinned::PIPER_MAC,
                pinned::ORT_MAC,
                pinned::NUMPY_MAC,
                pinned::PROTOBUF_MAC,
            ]),
            _ => None,
        }
        .map(|parts| {
            let mut parts = parts.to_vec();
            parts.extend([pinned::FLATBUFFERS, pinned::PACKAGING, pinned::PATHVALIDATE]);
            let mut unit = Unit::new("piper", parts, Kind::Python, 450_000_000);
            unit.version = format!("{}-py{}", pinned::PIPER_WINDOWS.version, unit.version);
            unit
        });

        let models = [
            (Model::Small, pinned::MODEL_SMALL),
            (Model::Medium, pinned::MODEL_MEDIUM),
            (Model::Turbo, pinned::MODEL_TURBO),
        ]
        .into_iter()
        .map(|(model, part)| {
            let name = format!("whisper-model-{}", model.name());
            (model, Unit::new(&name, vec![part], Kind::Files, 0))
        })
        .collect();

        let voices = Unit::new(
            "piper-voices",
            vec![
                pinned::DMITRI_ONNX,
                pinned::DMITRI_JSON,
                pinned::DMITRI_CARD,
                pinned::JOE_ONNX,
                pinned::JOE_JSON,
                pinned::JOE_CARD,
                pinned::ISSAI_ONNX,
                pinned::ISSAI_JSON,
                pinned::ISSAI_CARD,
            ],
            Kind::Files,
            0,
        );

        let player = (platform == Platform::WindowsX64).then(|| {
            Unit::new(
                "ffmpeg",
                vec![pinned::FFMPEG_WINDOWS],
                Kind::Programs(&["ffmpeg.exe", "ffplay.exe"]),
                230_000_000,
            )
        });

        Catalog {
            whisper,
            models,
            speech,
            voices,
            player,
            speaker: SPEAKER,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLATFORMS: [Platform; 4] = [
        Platform::WindowsX64,
        Platform::LinuxX64,
        Platform::MacArm64,
        Platform::MacX64,
    ];

    fn every_component() -> Vec<Component> {
        PLATFORMS
            .into_iter()
            .flat_map(|platform| {
                let catalog = Catalog::for_platform(platform);
                let units = catalog
                    .whisper
                    .into_iter()
                    .chain(catalog.speech)
                    .chain(catalog.player)
                    .chain([catalog.voices])
                    .chain(catalog.models.into_iter().map(|(_, unit)| unit));
                units
                    .flat_map(|unit| unit.parts)
                    .chain([catalog.speaker])
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn every_download_is_pinned_to_a_full_hash_and_a_size() {
        for part in every_component() {
            let hex = part.sha256.len() == 64 && part.sha256.bytes().all(|b| b.is_ascii_hexdigit());
            assert!(hex && part.size > 0, "{}", part.name);
        }
    }

    #[test]
    fn no_download_address_points_at_something_that_can_move() {
        for part in every_component() {
            let moving = ["/latest/", "/resolve/main/", "/master/"];
            assert!(
                part.url.starts_with("https://") && !moving.iter().any(|m| part.url.contains(m)),
                "{}",
                part.url
            );
        }
    }

    fn offered(platform: Platform) -> (bool, bool, bool) {
        let catalog = Catalog::for_platform(platform);
        (
            catalog.whisper.is_some(),
            catalog.speech.is_some(),
            catalog.player.is_some(),
        )
    }

    #[test]
    fn windows_is_offered_recognition_speech_and_the_player() {
        assert_eq!(
            offered(Platform::of("windows", "x86_64")),
            (true, true, true)
        );
    }

    #[test]
    fn linux_is_offered_recognition_and_speech_but_no_player() {
        assert_eq!(
            offered(Platform::of("linux", "x86_64")),
            (true, true, false)
        );
    }

    #[test]
    fn apple_silicon_is_offered_speech_only() {
        assert_eq!(
            offered(Platform::of("macos", "aarch64")),
            (false, true, false)
        );
    }

    #[test]
    fn an_intel_mac_is_offered_no_download() {
        assert_eq!(
            offered(Platform::of("macos", "x86_64")),
            (false, false, false)
        );
    }
}
