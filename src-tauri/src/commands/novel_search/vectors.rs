//! Optional on-device word embeddings. Projects can supply a small vocabulary
//! in config/search_vectors.json, e.g. {"鲛珠":[1,0],"海泪":[1,0],"雪夜":[0,1]}.
//! Longest matching words contribute to a normalized mean vector. No network,
//! model runtime or external embedding service is required.
use super::stable_summary_hash;
use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

const MAX_VECTOR_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_DIMENSIONS: usize = 2048;
const MAX_WORD_CHARS: usize = 32;
const MIN_SIMILARITY: f64 = 0.65;

#[derive(Default)]
pub(super) struct WordVectors {
    hash: Option<String>,
    terms: HashMap<String, Vec<f32>>,
    max_chars: usize,
    dimensions: usize,
}

impl WordVectors {
    pub fn refresh(&mut self, root: &Path) -> Result<bool, String> {
        let path = root.join("config/search_vectors.json");
        let metadata = match fs::metadata(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let changed = self.hash.is_some();
                if changed {
                    *self = Self::default();
                }
                return Ok(changed);
            }
            Err(error) => return Err(format!("检查词向量文件失败: {error}")),
            Ok(metadata) => metadata,
        };
        if metadata.len() > MAX_VECTOR_FILE_BYTES {
            return Err("search_vectors.json 不得超过 8 MiB".into());
        }
        let contents =
            fs::read_to_string(&path).map_err(|error| format!("读取词向量文件失败: {error}"))?;
        let hash = stable_summary_hash(&contents);
        if self.hash.as_ref() == Some(&hash) {
            return Ok(false);
        }
        let entries: HashMap<String, Vec<f32>> = serde_json::from_str(&contents)
            .map_err(|error| format!("解析 search_vectors.json 失败: {error}"))?;
        let dimensions = entries.values().next().map_or(0, Vec::len);
        if !(1..=MAX_DIMENSIONS).contains(&dimensions) {
            return Err("search_vectors.json 需要词条和 1 到 2048 维的向量".into());
        }
        let mut terms = HashMap::new();
        let mut max_chars = 0;
        for (word, vector) in entries {
            let word = word.trim().to_lowercase();
            let chars = word.chars().count();
            if !(1..=MAX_WORD_CHARS).contains(&chars)
                || vector.len() != dimensions
                || vector.iter().any(|v| !v.is_finite())
                || terms.insert(word, vector).is_some()
            {
                return Err("search_vectors.json 含无效或重复词条、非有限数值或维数不一致".into());
            }
            max_chars = max_chars.max(chars);
        }
        *self = Self {
            hash: Some(hash),
            terms,
            max_chars,
            dimensions,
        };
        Ok(true)
    }

    pub fn project(&self, text: &str) -> Vec<f32> {
        if self.terms.is_empty() {
            return Vec::new();
        }
        let text = text.to_lowercase();
        let mut offsets: Vec<_> = text.char_indices().map(|(offset, _)| offset).collect();
        offsets.push(text.len());
        let mut total = vec![0.0f64; self.dimensions];
        let mut pos = 0;
        while pos + 1 < offsets.len() {
            let last = (pos + self.max_chars).min(offsets.len() - 1);
            let matched = (pos + 1..=last).rev().find_map(|end| {
                let word = &text[offsets[pos]..offsets[end]];
                self.terms.get(word).map(|vector| (end, vector))
            });
            if let Some((end, vector)) = matched {
                for (sum, element) in total.iter_mut().zip(vector) {
                    *sum += f64::from(*element);
                }
                pos = end;
            } else {
                pos += 1;
            }
        }
        let norm = total.iter().map(|value| value * value).sum::<f64>().sqrt();
        if norm == 0.0 {
            return Vec::new();
        }
        total
            .into_iter()
            .map(|value| (value / norm) as f32)
            .collect()
    }
}

pub(super) fn similarity(query: &[f32], document: &[f32]) -> Option<f64> {
    if query.is_empty() || query.len() != document.len() {
        return None;
    }
    let cosine = query
        .iter()
        .zip(document)
        .map(|(a, b)| f64::from(*a) * f64::from(*b))
        .sum::<f64>();
    (cosine >= MIN_SIMILARITY).then_some(cosine.min(1.0))
}
