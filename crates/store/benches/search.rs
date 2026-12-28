//! Full-text searches over 10,000 and 100,000 messages, as the user types them: the queries
//! `perf_searches_ten_thousand_messages_in_under_50_ms` holds to the spec's 50 ms.

#[path = "../tests/common/mod.rs"]
mod common;

use std::cell::LazyCell;

use common::{fill_with_words, key, open, search};
use criterion::{Criterion, criterion_group, criterion_main};
use mail_store::Store;

const QUERIES: [(&str, &str); 5] = [
    ("word_in_every_message", "example"),
    ("filter_alone", "is:unread"),
    ("negated_word", "-w1ord"),
    ("sender_and_either_word", "from:sender42 (w2a OR w3) -is:starred"),
    ("three_words", "w10ord w20ord w30ord"),
];

fn searching(c: &mut Criterion) {
    for count in [10_000, 100_000] {
        let mailbox = LazyCell::new(|| {
            let mut fixture = open();
            fixture.store = Store::open_with_large_cache(&fixture.path, &key()).unwrap();
            fill_with_words(&mut fixture, count);
            fixture
        });
        let mut group = c.benchmark_group(format!("search_{count}"));
        for (name, query) in QUERIES {
            group.bench_function(name, |b| {
                let store = &mailbox.store;
                b.iter(|| search(store, query, 50));
            });
        }
        group.finish();
    }
}

criterion_group!(benches, searching);
criterion_main!(benches);
