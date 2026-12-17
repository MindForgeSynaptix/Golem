//! Vektory v RAM: přesné (ne přibližné) hledání skalárním součinem nad normalizovanými vektory.
//! Při 10K vzpomínek × 1024 složek je to ~10M násobení – jednotky ms, bez ANN struktury, bez
//! ztráty přesnosti a bez další závislosti. Nad ~200K uzlů zvážit HNSW (docs/06, dodatek ADR-002).

use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct VectorIndex {
    dim: usize,
    ids: Vec<String>,
    pos: HashMap<String, usize>,
    data: Vec<f32>,
}

impl VectorIndex {
    pub fn new(dim: usize) -> Self {
        Self {
            dim,
            ..Default::default()
        }
    }

    pub fn dim(&self) -> usize {
        self.dim
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// Vloží nebo přepíše vektor (jiný rozměr se ignoruje – patří k jinému modelu).
    pub fn upsert(&mut self, id: &str, v: &[f32]) -> bool {
        if self.dim == 0 {
            self.dim = v.len();
        }
        if v.len() != self.dim {
            return false;
        }
        match self.pos.get(id) {
            Some(&i) => self.data[i * self.dim..(i + 1) * self.dim].copy_from_slice(v),
            None => {
                self.pos.insert(id.to_string(), self.ids.len());
                self.ids.push(id.to_string());
                self.data.extend_from_slice(v);
            }
        }
        true
    }

    pub fn remove(&mut self, id: &str) {
        let Some(i) = self.pos.remove(id) else { return };
        let last = self.ids.len() - 1;
        if i != last {
            let moved = self.ids[last].clone();
            let (a, b) = self.data.split_at_mut(last * self.dim);
            a[i * self.dim..(i + 1) * self.dim].copy_from_slice(&b[..self.dim]);
            self.ids[i] = moved.clone();
            self.pos.insert(moved, i);
        }
        self.ids.pop();
        self.data.truncate(last * self.dim);
    }

    pub fn get(&self, id: &str) -> Option<&[f32]> {
        self.pos
            .get(id)
            .map(|&i| &self.data[i * self.dim..(i + 1) * self.dim])
    }

    /// Nejpodobnějších `k` (kosinus = skalární součin normalizovaných vektorů).
    pub fn search(&self, q: &[f32], k: usize) -> Vec<(String, f32)> {
        if q.len() != self.dim || k == 0 || self.ids.is_empty() {
            return vec![];
        }
        let mut scored: Vec<(usize, f32)> = self
            .data
            .chunks_exact(self.dim)
            .map(|row| dot(row, q))
            .enumerate()
            .collect();
        let k = k.min(scored.len());
        scored.select_nth_unstable_by(k - 1, |a, b| b.1.total_cmp(&a.1));
        scored.truncate(k);
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        scored
            .into_iter()
            .map(|(i, s)| (self.ids[i].clone(), s))
            .collect()
    }
}

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    // 8 nezávislých součtů – kompilátor z toho udělá SIMD
    let mut acc = [0f32; 8];
    let chunks = a.len() / 8;
    for c in 0..chunks {
        for l in 0..8 {
            acc[l] += a[c * 8 + l] * b[c * 8 + l];
        }
    }
    let mut s: f32 = acc.iter().sum();
    for i in chunks * 8..a.len() {
        s += a[i] * b[i];
    }
    s
}

/// f32 → little-endian bajty (sloupec `memory_vectors.vec`).
pub fn to_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn from_blob(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(v: &[f32]) -> Vec<f32> {
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().map(|x| x / n).collect()
    }

    #[test]
    fn search_upsert_remove() {
        let mut ix = VectorIndex::new(0);
        ix.upsert("a", &unit(&[1.0, 0.0, 0.0]));
        ix.upsert("b", &unit(&[0.9, 0.1, 0.0]));
        ix.upsert("c", &unit(&[0.0, 0.0, 1.0]));
        assert!(!ix.upsert("x", &[1.0, 0.0]), "jiný rozměr");
        let r = ix.search(&unit(&[1.0, 0.05, 0.0]), 2);
        assert_eq!(
            r.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        ix.remove("a");
        assert_eq!(ix.len(), 2);
        assert_eq!(ix.search(&unit(&[1.0, 0.0, 0.0]), 1)[0].0, "b");
        assert!(ix.get("c").is_some() && ix.get("a").is_none());
        let v = unit(&[0.3, 0.4, 0.5]);
        assert_eq!(from_blob(&to_blob(&v)), v);
        let long: Vec<f32> = (0..19).map(|i| i as f32).collect();
        assert_eq!(
            dot(&long, &long),
            (0..19).map(|i| (i * i) as f32).sum::<f32>()
        );
    }
}
