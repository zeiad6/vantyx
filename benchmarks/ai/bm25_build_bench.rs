//! Standalone BM25 index-build microbenchmark.
//!
//! The module is included directly so the benchmark has no crate dependency
//! and can be compiled with `rustc -O`:
//!
//! ```sh
//! rustc -O benchmarks/ai/bm25_build_bench.rs -o /tmp/opencode/bm25_build_bench
//! /tmp/opencode/bm25_build_bench 10000
//! ```

#[path = "../../src/ai/bm25.rs"]
mod bm25;

use std::time::Instant;

fn main() {
    let documents: usize = std::env::args()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(10_000);

    let started = Instant::now();
    let mut index = bm25::Bm25Index::new();
    for ordinal in 0..documents {
        let text = format!(
            "document {ordinal} covers local retrieval, lexical ranking, language models, \
             vector search, and evaluation of grounded answers with citations"
        );
        index.insert(format!("doc-{ordinal:05}"), text);
    }
    let elapsed = started.elapsed();

    // A search checksum proves the built index still ranks the same corpus.
    let hits = index.search("retrieval language models citations", 10);
    let checksum: f32 = hits.iter().map(|hit| hit.score).sum();
    println!(
        "documents={documents} build_ms={} per_document_us={:.3} indexed={} checksum={checksum:.6}",
        elapsed.as_millis(),
        elapsed.as_secs_f64() * 1_000_000.0 / documents as f64,
        index.len()
    );
}
