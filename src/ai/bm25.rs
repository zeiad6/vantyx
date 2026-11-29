//! Deterministic BM25 lexical retrieval. This is keyword search, not semantic
//! search; hybrid callers must label the difference.

use std::cmp::Ordering;
use std::collections::HashMap;

pub const K1: f32 = 1.2;
pub const B: f32 = 0.75;

/// Lowercases and splits on non-alphanumeric characters.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for character in text.chars() {
        if character.is_alphanumeric() {
            current.extend(character.to_lowercase());
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

#[derive(Clone, Debug)]
struct Document {
    id: String,
    text: String,
    term_frequencies: HashMap<String, usize>,
    length: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bm25Hit {
    pub id: String,
    pub score: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Bm25Index {
    documents: Vec<Document>,
    /// Id-to-position lookup. Without it, replacing or looking up a document
    /// scans the whole vector, which made building a 10,000-chunk index
    /// quadratic in the number of chunks.
    positions: HashMap<String, usize>,
}

impl Bm25Index {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.documents.len()
    }

    pub fn is_empty(&self) -> bool {
        self.documents.is_empty()
    }

    pub fn insert(&mut self, id: impl Into<String>, text: impl Into<String>) -> Option<String> {
        let text = text.into();
        let tokens = tokenize(&text);
        let mut term_frequencies = HashMap::new();
        for token in &tokens {
            *term_frequencies.entry(token.clone()).or_insert(0) += 1;
        }
        let document = Document {
            id: id.into(),
            text,
            term_frequencies,
            length: tokens.len(),
        };
        if let Some(&index) = self.positions.get(&document.id) {
            let previous = std::mem::replace(&mut self.documents[index], document);
            return Some(previous.id);
        }
        self.positions
            .insert(document.id.clone(), self.documents.len());
        self.documents.push(document);
        None
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let Some(index) = self.positions.remove(id) else {
            return false;
        };
        self.documents.swap_remove(index);
        // `swap_remove` moved the last document into `index`; keep its lookup
        // position current. Search sorts by score and id, so vector order is
        // not observable.
        if let Some(moved) = self.documents.get(index) {
            self.positions.insert(moved.id.clone(), index);
        }
        true
    }

    pub fn text(&self, id: &str) -> Option<&str> {
        self.positions
            .get(id)
            .map(|index| self.documents[*index].text.as_str())
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<Bm25Hit> {
        if limit == 0 || self.documents.is_empty() {
            return Vec::new();
        }
        let mut seen = std::collections::HashSet::new();
        let terms: Vec<String> = tokenize(query)
            .into_iter()
            .filter(|term| seen.insert(term.clone()))
            .collect();
        if terms.is_empty() {
            return Vec::new();
        }

        let document_count = self.documents.len() as f32;
        let average_length = self
            .documents
            .iter()
            .map(|document| document.length)
            .sum::<usize>() as f32
            / document_count;
        let average_length = average_length.max(1.0);

        // Inverse document frequency depends only on the term, so compute it
        // once per query term instead of rescanning every document for each
        // (document, term) pair. The old form was O(documents^2 * terms) and
        // dominated query latency on a full 10,000-chunk index.
        let idf: Vec<f32> = terms
            .iter()
            .map(|term| {
                let document_frequency = self
                    .documents
                    .iter()
                    .filter(|candidate| candidate.term_frequencies.contains_key(term))
                    .count() as f32;
                (1.0 + (document_count - document_frequency + 0.5) / (document_frequency + 0.5))
                    .ln()
            })
            .collect();

        let mut hits = Vec::with_capacity(self.documents.len());
        for document in &self.documents {
            let mut score = 0.0_f32;
            for (term, idf) in terms.iter().zip(&idf) {
                let Some(&frequency) = document.term_frequencies.get(term) else {
                    continue;
                };
                let length_ratio = document.length as f32 / average_length;
                let denominator = frequency as f32 + K1 * (1.0 - B + B * length_ratio);
                score += idf * (frequency as f32 * (K1 + 1.0)) / denominator;
            }
            if score > 0.0 {
                hits.push(Bm25Hit {
                    id: document.id.clone(),
                    score,
                });
            }
        }
        hits.sort_by(|left, right| {
            right
                .score
                .partial_cmp(&left.score)
                .unwrap_or(Ordering::Equal)
                .then_with(|| left.id.cmp(&right.id))
        });
        hits.truncate(limit);
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_punctuation_and_unicode() {
        assert_eq!(tokenize("Hello, world! 42"), vec!["hello", "world", "42"]);
        assert_eq!(tokenize("naïve café"), vec!["naïve", "café"]);
    }

    #[test]
    fn ranks_matching_documents_first() {
        let mut index = Bm25Index::new();
        index.insert("rust", "Rust is a systems programming language");
        index.insert("python", "Python is a scripting language");
        index.insert("coffee", "Coffee is a drink");
        let hits = index.search("systems language", 2);
        assert_eq!(hits[0].id, "rust");
        assert_eq!(hits.len(), 2);
    }

    #[test]
    fn returns_nothing_for_an_empty_query() {
        let mut index = Bm25Index::new();
        index.insert("a", "some text");
        assert!(index.search("", 5).is_empty());
        assert!(index.search("text", 0).is_empty());
    }

    #[test]
    fn replaces_and_removes_documents() {
        let mut index = Bm25Index::new();
        assert!(index.insert("a", "first").is_none());
        assert!(index.insert("a", "second").is_some());
        assert_eq!(index.text("a"), Some("second"));
        assert!(index.remove("a"));
        assert!(!index.remove("a"));
        assert!(index.is_empty());
    }

    #[test]
    fn removal_keeps_later_documents_addressable() {
        let mut index = Bm25Index::new();
        index.insert("a", "alpha");
        index.insert("b", "beta");
        index.insert("c", "gamma");
        index.insert("d", "delta");
        assert!(index.remove("b"));
        // The last document moved into the removed slot; every remaining id
        // must still resolve and be removable exactly once.
        assert_eq!(index.text("d"), Some("delta"));
        assert_eq!(index.text("a"), Some("alpha"));
        assert_eq!(index.text("c"), Some("gamma"));
        assert_eq!(index.len(), 3);
        assert!(index.remove("d"));
        assert!(index.remove("c"));
        assert!(index.remove("a"));
        assert!(index.is_empty());
        assert!(!index.remove("b"));
    }

    #[test]
    fn search_order_does_not_depend_on_removal_order() {
        let mut first = Bm25Index::new();
        let mut second = Bm25Index::new();
        for (id, text) in [
            ("a", "shared alpha"),
            ("b", "shared beta"),
            ("c", "shared gamma"),
        ] {
            first.insert(id, text);
            second.insert(id, text);
        }
        first.remove("a");
        second.remove("c");
        let query = "shared";
        let first_hits: Vec<String> = first
            .search(query, 10)
            .into_iter()
            .map(|hit| hit.id)
            .collect();
        let second_hits: Vec<String> = second
            .search(query, 10)
            .into_iter()
            .map(|hit| hit.id)
            .collect();
        assert_eq!(first_hits, vec!["b", "c"]);
        assert_eq!(second_hits, vec!["a", "b"]);
    }

    #[test]
    fn duplicate_query_terms_do_not_change_scores() {
        let mut index = Bm25Index::new();
        index.insert("d1", "alpha alpha beta");
        index.insert("d2", "beta gamma");
        let single = index.search("alpha beta", 2);
        let repeated = index.search("alpha beta alpha beta", 2);
        assert_eq!(single.len(), 2);
        assert_eq!(single, repeated);
    }

    #[test]
    fn matches_hand_computed_bm25_scores() {
        let mut index = Bm25Index::new();
        index.insert("d1", "alpha alpha beta");
        index.insert("d2", "beta gamma");
        let hits = index.search("alpha beta", 2);
        assert_eq!(hits[0].id, "d1");
        assert_eq!(hits[1].id, "d2");
        let idf_alpha = 2.0_f32.ln();
        let idf_beta = 1.2_f32.ln();
        let d1 = idf_alpha * 4.4 / 3.38 + idf_beta * 2.2 / 2.38;
        let d2 = idf_beta * 2.2 / 2.02;
        assert!(
            (hits[0].score - d1).abs() < 1e-5,
            "{} vs {d1}",
            hits[0].score
        );
        assert!(
            (hits[1].score - d2).abs() < 1e-5,
            "{} vs {d2}",
            hits[1].score
        );
    }
}
