//! Standalone BM25 query-latency microbenchmark.
//!
//! The module is included directly so the benchmark has no crate dependency
//! and can be compiled with `rustc -O`:
//!
//! ```sh
//! rustc -O benchmarks/ai/bm25_bench.rs -o /tmp/opencode/bm25_bench
//! /tmp/opencode/bm25_bench 10000 200
//! ```

#[path = "../../src/ai/bm25.rs"]
mod bm25;

use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let documents: usize = args.next().and_then(|value| value.parse().ok()).unwrap_or(10_000);
    let repetitions: usize = args.next().and_then(|value| value.parse().ok()).unwrap_or(100);

    let mut index = bm25::Bm25Index::new();
    for ordinal in 0..documents {
        let text = format!(
            "document {ordinal} covers local retrieval, lexical ranking, language models, \
             vector search, and evaluation of grounded answers with citations"
        );
        index.insert(format!("doc-{ordinal:05}"), text);
    }

    let query = "retrieval language models citations";
    // Warm up so the first run does not dominate a short repetition count.
    let warm = index.search(query, 10);
    assert_eq!(warm.len(), 10);

    let started = Instant::now();
    let mut checksum = 0.0_f32;
    for _ in 0..repetitions {
        let hits = index.search(query, 10);
        checksum += hits.first().map_or(0.0, |hit| hit.score);
    }
    let elapsed = started.elapsed();
    println!(
        "documents={documents} repetitions={repetitions} total_ms={} per_query_ms={:.3} checksum={checksum:.6}",
        elapsed.as_millis(),
        elapsed.as_secs_f64() * 1000.0 / repetitions as f64
    );
}
