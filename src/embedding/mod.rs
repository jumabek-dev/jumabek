pub mod consent;
pub mod console;
pub mod engine;
pub mod model;

use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::error::{JumabekError, JumabekResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Query,
    Passage,
}

impl Kind {
    pub fn prefixed(self, text: &str) -> String {
        match self {
            Kind::Query => format!("query: {text}"),
            Kind::Passage => format!("passage: {text}"),
        }
    }
}

pub trait Embedder: Send + Sync {
    fn model_tag(&self) -> String;
    fn embed(&self, texts: &[String], kind: Kind) -> JumabekResult<Vec<Vec<f32>>>;
}

pub async fn embed(
    embedder: &Arc<dyn Embedder>,
    texts: Vec<String>,
    kind: Kind,
) -> JumabekResult<Vec<Vec<f32>>> {
    let embedder = Arc::clone(embedder);
    tokio::task::spawn_blocking(move || embedder.embed(&texts, kind))
        .await
        .map_err(|e| JumabekError::InternalError(format!("the embedding task failed: {e}")))?
}

pub fn text_tag(model_tag: &str, text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    format!("{model_tag}:{}", model::hex(&digest[..8]))
}

pub fn to_blob(vector: &[f32]) -> Vec<u8> {
    vector.iter().flat_map(|n| n.to_le_bytes()).collect()
}

pub fn from_blob(blob: &[u8]) -> Vec<f32> {
    blob.as_chunks::<4>()
        .0
        .iter()
        .map(|four| f32::from_le_bytes(*four))
        .collect()
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }

    let mut dot = 0.0;
    let mut left = 0.0;
    let mut right = 0.0;

    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        left += x * x;
        right += y * y;
    }

    if left == 0.0 || right == 0.0 {
        return 0.0;
    }

    dot / (left.sqrt() * right.sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vector_survives_the_trip_through_the_database() {
        let original = vec![0.5, -0.25, 1.0, 0.0];
        assert_eq!(from_blob(&to_blob(&original)), original);
    }

    #[test]
    fn a_blob_that_is_not_a_whole_number_of_floats_is_read_as_far_as_it_goes() {
        let mut blob = to_blob(&[1.0, 2.0]);
        blob.push(9);
        assert_eq!(from_blob(&blob), vec![1.0, 2.0]);
    }

    #[test]
    fn the_same_direction_scores_higher_than_a_different_one() {
        let query = vec![1.0, 0.0];
        assert!(cosine(&query, &[1.0, 0.0]) > cosine(&query, &[0.0, 1.0]));
        assert!((cosine(&query, &[2.0, 0.0]) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn comparing_against_nothing_scores_nothing_rather_than_dividing_by_zero() {
        assert_eq!(cosine(&[], &[]), 0.0);
        assert_eq!(cosine(&[1.0, 0.0], &[0.0, 0.0]), 0.0);
        assert_eq!(cosine(&[1.0], &[1.0, 0.0]), 0.0);
    }

    #[test]
    fn the_same_text_under_the_same_model_gets_the_same_tag() {
        assert_eq!(text_tag("m@1", "tea"), text_tag("m@1", "tea"));
    }

    #[test]
    fn changed_text_or_a_new_model_changes_the_tag() {
        assert_ne!(text_tag("m@1", "tea"), text_tag("m@1", "coffee"));
        assert_ne!(text_tag("m@1", "tea"), text_tag("m@2", "tea"));
    }
}
