pub mod audio;
pub mod fbank;
pub mod resample;

use std::path::Path;
use std::sync::Arc;

use tract_onnx::prelude::*;

use crate::embedding::model::Status;
use crate::error::{JumabekError, JumabekResult};
use crate::voice::components;
use crate::voice::speaker::Embedding;

const MIN_SECONDS: f64 = 0.5;
const MAX_SECONDS: usize = 60;
const MIN_RMS: f64 = 1e-4;

pub trait Model: Send + Sync {
    fn embed(&self, wave: &[f32], rate: u32) -> JumabekResult<Embedding>;
}

struct Campp {
    plan: Arc<TypedRunnableModel>,
}

fn refused(why: impl std::fmt::Display) -> JumabekError {
    JumabekError::InternalError(format!("built-in speaker recognition: {}", why))
}

fn read_plan(path: &Path) -> TractResult<Arc<TypedRunnableModel>> {
    let mut model = tract_onnx::onnx().model_for_path(path)?;
    let frames = model.symbols.sym("T");
    model.set_input_fact(
        0,
        f32::fact([1.to_dim(), frames.to_dim(), fbank::BINS.to_dim()]).into(),
    )?;
    model.into_optimized()?.into_runnable()
}

pub fn load(home: &Path) -> JumabekResult<Arc<dyn Model>> {
    let component = components::SPEAKER;
    let state = component.status(home);
    if state != Status::Installed {
        return Err(JumabekError::ConfigError(format!(
            "the speaker model is not installed ({}): run `jumabek voice setup speaker` to \
             download it, then turn voice off and on",
            state.describe(&component.spec())
        )));
    }
    let plan = read_plan(&component.file(home)).map_err(|e| {
        refused(format!(
            "the model cannot be loaded ({e}): run `jumabek voice setup speaker` again"
        ))
    })?;
    Ok(Arc::new(Campp { plan }))
}

pub fn prepare(samples: &[f32], rate: u32) -> JumabekResult<Vec<f32>> {
    let limit = MAX_SECONDS * rate as usize;
    let kept = &samples[..samples.len().min(limit + rate as usize)];
    let mut wave = resample::resample(kept, rate, fbank::RATE);
    if (wave.len() as f64) < MIN_SECONDS * f64::from(fbank::RATE) {
        return Err(refused(format!("audio is shorter than {MIN_SECONDS} s")));
    }
    wave.truncate(MAX_SECONDS * fbank::RATE as usize);
    let power = wave
        .iter()
        .map(|&x| f64::from(x) * f64::from(x))
        .sum::<f64>();
    if (power / wave.len() as f64).sqrt() < MIN_RMS {
        return Err(refused("audio is silent"));
    }
    Ok(fbank::features(&wave))
}

impl Model for Campp {
    fn embed(&self, wave: &[f32], rate: u32) -> JumabekResult<Embedding> {
        let features = prepare(wave, rate)?;
        let frames = features.len() / fbank::BINS;
        let input = tract_ndarray::Array3::from_shape_vec((1, frames, fbank::BINS), features)
            .map_err(refused)?;
        let outputs = self
            .plan
            .run(tvec!(input.into_tensor().into()))
            .map_err(refused)?;
        let vector: Vec<f32> = outputs[0]
            .to_plain_array_view::<f32>()
            .map_err(refused)?
            .iter()
            .copied()
            .collect();
        if vector.is_empty()
            || vector.iter().any(|v| !v.is_finite())
            || vector.iter().all(|v| *v == 0.0)
        {
            return Err(refused("the model gave no usable fingerprint"));
        }
        Ok(Embedding {
            model: components::SPEAKER.version.to_string(),
            vector,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chirp(rate: u32, samples: usize) -> Vec<f32> {
        (0..samples)
            .map(|n| {
                let t = n as f64 / f64::from(rate);
                (0.5 * (2.0 * std::f64::consts::PI * (100.0 * t + 2000.0 * t * t)).sin()) as f32
            })
            .collect()
    }

    #[test]
    fn the_features_of_a_synthetic_sweep_match_the_kaldi_reference() {
        let got = fbank::features(&chirp(16000, 8000));

        assert_eq!(got.len(), 48 * fbank::BINS);
        for (frame, bin, expected) in [
            (0, 0, 1.5841),
            (0, 40, -6.2755),
            (10, 5, -1.3699),
            (10, 20, 1.9475),
            (23, 33, -0.0730),
            (23, 60, 0.4828),
            (47, 10, -0.5474),
            (47, 79, 1.7112),
        ] {
            let value: f32 = got[frame * fbank::BINS + bin];
            assert!(
                (value - expected).abs() < 0.01,
                "frame {frame} bin {bin}: {value} instead of {expected}"
            );
        }
    }

    #[test]
    fn resampling_from_48k_matches_the_polyphase_reference() {
        let got = resample::resample(&chirp(48000, 4800), 48000, fbank::RATE);

        assert_eq!(got.len(), 1600);
        for (at, expected) in [
            (0, 0.001754),
            (1, 0.019361),
            (100, -0.478506),
            (800, -0.000001),
            (1599, -0.096257),
        ] {
            let value: f32 = got[at];
            assert!((value - expected).abs() < 1e-4, "sample {at}: {value}");
        }
    }

    #[test]
    fn audio_under_half_a_second_is_refused() {
        let err = prepare(&chirp(16000, 7999), 16000).unwrap_err().to_string();
        assert!(err.contains("shorter"), "{err}");
    }

    #[test]
    fn silent_audio_is_refused() {
        let err = prepare(&[0.00005; 16000], 16000).unwrap_err().to_string();
        assert!(err.contains("silent"), "{err}");
    }

    #[test]
    fn audio_past_a_minute_is_cut_off() {
        let features = prepare(&chirp(16000, 16000 * 62), 16000).unwrap();
        assert_eq!(features.len() / fbank::BINS, 1 + (16000 * 60 - 400) / 160);
    }

    #[test]
    fn without_the_model_the_error_names_the_command_that_downloads_it() {
        let home = crate::voice::speakers::scratch::Dir::new();
        let err = load(home.path()).err().unwrap().to_string();
        assert!(err.contains("jumabek voice setup speaker"), "{err}");
    }

    #[test]
    #[ignore = "needs the real model and JUMABEK_PARITY_TSV (path<TAB>reference embedding per line)"]
    fn the_engine_agrees_with_the_reference_embeddings() {
        let home = std::env::var("JUMABEK_SPEAKER_HOME").expect("JUMABEK_SPEAKER_HOME");
        let table = std::env::var("JUMABEK_PARITY_TSV").expect("JUMABEK_PARITY_TSV");
        let model = load(Path::new(&home)).unwrap();
        let mut lowest = 1.0f32;
        let mut clips = 0;
        for line in std::fs::read_to_string(table).unwrap().lines() {
            let (path, values) = line.split_once('\t').unwrap();
            let reference: Vec<f32> = values.split(',').map(|v| v.parse().unwrap()).collect();
            let audio = audio::parse(&std::fs::read(path).unwrap()).unwrap();
            let got = model.embed(&audio.samples, audio.rate).unwrap();
            let score = crate::voice::speaker::cosine(&got.vector, &reference).unwrap();
            lowest = lowest.min(score);
            clips += 1;
        }
        println!("PARITY clips {clips} lowest cosine {lowest}");
        assert!(clips >= 20 && lowest > 0.999);
    }
}
