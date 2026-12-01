//! Benchmarks of the filter-list blocker, run with `cargo bench`.
//!
//! * `Blocklist::should_block`: on the UI thread for **every** request the
//!   web view makes, so it must stay in the microseconds.
//! * `Blocklist::hiding_script`: once when the lists are ready and each
//!   time blocking is switched back on.
//!
//! The lists are synthetic but EasyList-sized (about 40 000 rules of the
//! usual shapes), so the numbers are close to the real lists' without a
//! download.

use criterion::{Criterion, criterion_group, criterion_main};
use std::fmt::Write;
use std::hint::black_box;
use streamforge::blocklist::{Blocklist, ResourceKind};

/// Rules per shape; four shapes make about 40 000 rules.
const RULES_PER_SHAPE: usize = 10_000;

/// A list with domain blocks, path patterns, exceptions and hiding rules.
fn synthetic_list() -> String {
    let mut list = String::with_capacity(RULES_PER_SHAPE * 4 * 40);
    for i in 0..RULES_PER_SHAPE {
        // `writeln!` into a String cannot fail; the Result is ignored.
        let _ = writeln!(list, "||ads{i}.example^");
        let _ = writeln!(list, "/banner{i}/*$script,third-party");
        let _ = writeln!(list, "@@||cdn{i}.example/ok^");
        let _ = writeln!(list, "youtube.com,twitch.tv##.promo-{i}");
    }
    list
}

fn bench_blocklist(c: &mut Criterion) {
    let blocklist = Blocklist::from_lists([synthetic_list()]);
    let page = "https://www.youtube.com/watch?v=abc";
    let blocked = "https://ads5000.example/tag.js";
    let allowed = "https://i.ytimg.com/vi/abc/hqdefault.jpg";

    c.bench_function("Blocklist::should_block (blocked)", |b| {
        b.iter(|| blocklist.should_block(black_box(blocked), page, ResourceKind::Script));
    });
    c.bench_function("Blocklist::should_block (allowed)", |b| {
        b.iter(|| blocklist.should_block(black_box(allowed), page, ResourceKind::Image));
    });
    c.bench_function("Blocklist::hiding_script", |b| {
        b.iter(|| black_box(&blocklist).hiding_script());
    });
}

criterion_group!(benches, bench_blocklist);
criterion_main!(benches);
