use std::path::PathBuf;
use std::sync::Mutex;

use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::bert::{BertModel, Config};
use tokenizers::{PaddingParams, PaddingStrategy, Tokenizer, TruncationParams};

use crate::embedding::model::{self, ModelSpec, Status};
use crate::embedding::{Embedder, Kind};
use crate::error::{JumabekError, JumabekResult};

const MAX_TOKENS: usize = 512;
const BATCH: usize = 16;

struct Loaded {
    model: BertModel,
    tokenizer: Tokenizer,
}

pub struct E5Engine {
    tag: String,
    dir: PathBuf,
    loaded: Mutex<Option<Loaded>>,
}

pub fn not_installed_hint() -> String {
    format!(
        "the model for smart search is not installed: `jumabek model download` fetches it ({})",
        model::APPROX_SIZE
    )
}

impl E5Engine {
    pub fn open() -> JumabekResult<E5Engine> {
        let spec = ModelSpec::e5_small();
        let root = model::models_root()
            .ok_or_else(|| JumabekError::ConfigError("cannot resolve the home directory".into()))?;
        E5Engine::at(model::model_dir(&root, &spec), &spec)
    }

    pub fn at(dir: PathBuf, spec: &ModelSpec) -> JumabekResult<E5Engine> {
        match model::status(&dir, spec) {
            Status::Installed => Ok(E5Engine {
                tag: spec.tag(),
                dir,
                loaded: Mutex::new(None),
            }),
            Status::Missing => Err(JumabekError::ConfigError(not_installed_hint())),
            other => Err(JumabekError::ConfigError(format!(
                "{}: `jumabek model download` puts it right",
                other.describe(spec)
            ))),
        }
    }

    fn load(&self) -> JumabekResult<Loaded> {
        let fail = |what: &str, e: &dyn std::fmt::Display| {
            JumabekError::InternalError(format!("cannot load the embedding model ({what}): {e}"))
        };

        let config_text = std::fs::read_to_string(self.dir.join("config.json"))
            .map_err(|e| fail("config.json", &e))?;
        let config: Config =
            serde_json::from_str(&config_text).map_err(|e| fail("config.json", &e))?;

        let mut tokenizer = Tokenizer::from_file(self.dir.join("tokenizer.json"))
            .map_err(|e| fail("tokenizer.json", &e))?;
        let pad_id = tokenizer.token_to_id("<pad>").unwrap_or(1);
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: MAX_TOKENS,
                ..Default::default()
            }))
            .map_err(|e| fail("tokenizer.json", &e))?;
        tokenizer.with_padding(Some(PaddingParams {
            strategy: PaddingStrategy::BatchLongest,
            pad_id,
            pad_token: "<pad>".to_string(),
            ..Default::default()
        }));

        let device = Device::Cpu;
        let tensors = candle_core::safetensors::load(self.dir.join("model.safetensors"), &device)
            .map_err(|e| fail("model.safetensors", &e))?;
        let vars = VarBuilder::from_tensors(tensors, DType::F32, &device);
        let model = BertModel::load(vars, &config).map_err(|e| fail("weights", &e))?;

        Ok(Loaded { model, tokenizer })
    }

    fn run(loaded: &Loaded, texts: &[String]) -> JumabekResult<Vec<Vec<f32>>> {
        let broke = |e: &dyn std::fmt::Display| {
            JumabekError::InternalError(format!("could not embed: {e}"))
        };

        let encodings = loaded
            .tokenizer
            .encode_batch(texts.to_vec(), true)
            .map_err(|e| broke(&e))?;
        let width = encodings.first().map(|e| e.len()).unwrap_or(0);
        let rows = encodings.len();

        let mut ids: Vec<u32> = Vec::with_capacity(rows * width);
        let mut mask: Vec<u32> = Vec::with_capacity(rows * width);
        for encoding in &encodings {
            ids.extend_from_slice(encoding.get_ids());
            mask.extend_from_slice(encoding.get_attention_mask());
        }

        let device = Device::Cpu;
        let ids = Tensor::from_vec(ids, (rows, width), &device).map_err(|e| broke(&e))?;
        let mask = Tensor::from_vec(mask, (rows, width), &device).map_err(|e| broke(&e))?;
        let kinds = ids.zeros_like().map_err(|e| broke(&e))?;

        let hidden = loaded
            .model
            .forward(&ids, &kinds, Some(&mask))
            .map_err(|e| broke(&e))?;

        pool_and_normalise(&hidden, &mask)
            .and_then(|pooled| pooled.to_vec2::<f32>())
            .map_err(|e| broke(&e))
    }
}

pub fn pool_and_normalise(hidden: &Tensor, mask: &Tensor) -> candle_core::Result<Tensor> {
    let weights = mask.to_dtype(DType::F32)?.unsqueeze(2)?;
    let summed = hidden.broadcast_mul(&weights)?.sum(1)?;
    let counts = weights.sum(1)?.clamp(1e-9, f64::MAX)?;
    let mean = summed.broadcast_div(&counts)?;
    let length = mean.sqr()?.sum_keepdim(1)?.sqrt()?.clamp(1e-12, f64::MAX)?;
    mean.broadcast_div(&length)
}

impl Embedder for E5Engine {
    fn model_tag(&self) -> String {
        self.tag.clone()
    }

    fn embed(&self, texts: &[String], kind: Kind) -> JumabekResult<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }

        let mut guard = self
            .loaded
            .lock()
            .map_err(|_| JumabekError::InternalError("the embedding model died".to_string()))?;
        if guard.is_none() {
            *guard = Some(self.load()?);
        }
        let Some(loaded) = guard.as_ref() else {
            return Ok(Vec::new());
        };

        let prefixed: Vec<String> = texts.iter().map(|t| kind.prefixed(t)).collect();
        let mut out = Vec::with_capacity(prefixed.len());
        for batch in prefixed.chunks(BATCH) {
            out.extend(E5Engine::run(loaded, batch)?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tensor(rows: &[&[f32]]) -> Tensor {
        let flat: Vec<f32> = rows.iter().flat_map(|r| r.iter().copied()).collect();
        Tensor::from_vec(flat, (rows.len(), rows[0].len()), &Device::Cpu).unwrap()
    }

    #[test]
    fn pooled_vectors_have_length_one() {
        let hidden = Tensor::from_vec(
            vec![3.0f32, 4.0, 1.0, 1.0, 0.0, 2.0],
            (1, 3, 2),
            &Device::Cpu,
        )
        .unwrap();
        let mask = Tensor::from_vec(vec![1u32, 1, 1], (1, 3), &Device::Cpu).unwrap();

        let pooled = pool_and_normalise(&hidden, &mask).unwrap();
        let row = pooled.to_vec2::<f32>().unwrap().remove(0);

        let length: f32 = row.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((length - 1.0).abs() < 1e-5, "{row:?}");
    }

    #[test]
    fn padding_positions_do_not_count_towards_the_mean() {
        let hidden = Tensor::from_vec(
            vec![1.0f32, 0.0, 0.0, 9.0, 1.0, 0.0],
            (1, 3, 2),
            &Device::Cpu,
        )
        .unwrap();
        let mask = Tensor::from_vec(vec![1u32, 0, 1], (1, 3), &Device::Cpu).unwrap();

        let pooled = pool_and_normalise(&hidden, &mask).unwrap();
        let row = pooled.to_vec2::<f32>().unwrap().remove(0);

        assert!(
            (row[0] - 1.0).abs() < 1e-5 && row[1].abs() < 1e-5,
            "{row:?}"
        );
    }

    #[test]
    fn each_row_of_a_batch_is_pooled_on_its_own() {
        let hidden = Tensor::from_vec(
            vec![2.0f32, 0.0, 2.0, 0.0, 0.0, 5.0, 0.0, 5.0],
            (2, 2, 2),
            &Device::Cpu,
        )
        .unwrap();
        let mask = tensor(&[&[1.0, 1.0], &[1.0, 1.0]])
            .to_dtype(DType::U32)
            .unwrap();

        let rows = pool_and_normalise(&hidden, &mask)
            .unwrap()
            .to_vec2::<f32>()
            .unwrap();

        assert!((rows[0][0] - 1.0).abs() < 1e-5);
        assert!((rows[1][1] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn a_query_gets_the_query_prefix_and_a_passage_the_passage_prefix() {
        assert_eq!(Kind::Query.prefixed("tea"), "query: tea");
        assert_eq!(Kind::Passage.prefixed("tea"), "passage: tea");
    }

    #[test]
    fn opening_the_engine_without_the_model_says_it_is_not_installed() {
        let dir = std::env::temp_dir().join(format!("jumabek-none-{}", uuid::Uuid::new_v4()));
        let failure = E5Engine::at(dir, &ModelSpec::e5_small()).err().unwrap();
        assert!(failure.to_string().contains("not installed"), "{failure}");
    }

    #[test]
    #[ignore = "needs the real model installed: run `jumabek model download` first"]
    fn the_real_model_puts_a_question_nearer_its_answer_than_an_unrelated_text() {
        let engine = E5Engine::open().expect("the model is not installed");

        let query = engine
            .embed(&["where does the user live?".to_string()], Kind::Query)
            .unwrap()
            .remove(0);
        let passages = engine
            .embed(
                &[
                    "user lives in Almaty".to_string(),
                    "the printer is out of toner".to_string(),
                ],
                Kind::Passage,
            )
            .unwrap();

        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
        assert_eq!(query.len(), 384);
        assert!(dot(&query, &passages[0]) > dot(&query, &passages[1]));
    }
}
