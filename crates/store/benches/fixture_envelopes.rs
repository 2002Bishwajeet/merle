//! A first sync of 2,000 messages from the mail fixture into an empty store: what the server sends of
//! each message for the list, and no bodies.

#[path = "../tests/common/mod.rs"]
mod common;

use std::time::Duration;

use common::open;
use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use engine::{AccountId, ImapSession as _, sync_account};
use fixture::{BOB, HOST, IMAPS_PORT, message, multiappend, tls_config};
use imap::Session;

const MESSAGES: usize = 2000;

fn syncing(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut group = c.benchmark_group("sync");
    group
        .throughput(Throughput::Elements(MESSAGES.try_into().unwrap()))
        .sample_size(10)
        .measurement_time(Duration::from_secs(30));
    group.bench_function("2000_envelopes", |b| {
        assert!(fixture::start(), "the mail fixture needs podman");
        fixture::reset();
        multiappend(&BOB, (0..MESSAGES).map(message));
        let connected = || {
            let session = runtime.block_on(async {
                let mut session = Session::connect(HOST, IMAPS_PORT, tls_config()).await?;
                session.login(BOB.email, BOB.password).await?;
                engine::Result::Ok(session)
            });
            (session.unwrap(), open())
        };
        b.iter_batched(
            connected,
            |(mut session, mut local)| {
                let synced = sync_account(&mut session, &mut local.store, AccountId(1), |_| ());
                runtime.block_on(synced).unwrap();
                assert_eq!(local.store.message_count(local.inbox).unwrap(), MESSAGES);
                (session, local)
            },
            BatchSize::PerIteration,
        );
    });
    group.finish();
}

criterion_group!(benches, syncing);
criterion_main!(benches);
