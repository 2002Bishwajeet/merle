//! Parses a first sync's worth of mail: the fixture's messages, over and over.

use std::path::Path;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use mail_mime::parse;

const MESSAGES: usize = 1000;

fn corpus() -> Vec<Vec<u8>> {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/fixture/corpus");
    let mut files: Vec<_> = std::fs::read_dir(corpus)
        .unwrap()
        .flat_map(|mailbox| std::fs::read_dir(mailbox.unwrap().path()).unwrap())
        .map(|file| file.unwrap().path())
        .collect();
    files.sort();
    files.iter().map(|file| std::fs::read(file).unwrap()).collect()
}

fn parsing(c: &mut Criterion) {
    let corpus = corpus();
    let messages: Vec<&[u8]> = corpus.iter().map(Vec::as_slice).cycle().take(MESSAGES).collect();
    let bytes: usize = messages.iter().map(|raw| raw.len()).sum();
    let mut group = c.benchmark_group("parse");
    group.throughput(Throughput::Bytes(bytes.try_into().unwrap()));
    group.bench_function("1000_messages", |b| {
        b.iter(|| {
            for raw in &messages {
                std::hint::black_box(parse(raw));
            }
        });
    });
    group.finish();
}

criterion_group!(benches, parsing);
criterion_main!(benches);
