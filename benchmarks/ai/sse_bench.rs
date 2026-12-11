//! Standalone SSE parser throughput benchmark.
//!
//! The parser is included directly so the benchmark has no crate dependency
//! and can be compiled with `rustc -O`:
//!
//! ```sh
//! rustc -O benchmarks/ai/sse_bench.rs -o /tmp/opencode/sse_bench
//! /tmp/opencode/sse_bench 20000
//! ```

#[path = "../../src/ai/sse.rs"]
mod sse;

use std::time::Instant;

fn main() {
    let events: usize = std::env::args()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(20_000);

    // One chunk carrying many complete events. Each event is ten bytes, so the
    // parser must handle thousands of lines without rescanning the remainder
    // of the buffer per line.
    let chunk = "data: x\n\n".repeat(events);
    let mut parser = sse::SseParser::new(64 * 1024);

    let started = Instant::now();
    let parsed = parser.push(&chunk).expect("synthetic SSE must parse");
    let elapsed = started.elapsed();

    let checksum: usize = parsed.iter().map(|event| event.data.len()).sum();
    println!(
        "events={events} chunk_bytes={} parse_ms={} parsed={} checksum={checksum}",
        chunk.len(),
        elapsed.as_millis(),
        parsed.len()
    );
}
