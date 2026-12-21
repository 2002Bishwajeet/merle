//! The notification queue's saved state, read back through the engine's public API.

use engine::{AccountId, AlertId, MailKey, MailboxId, NewMail, Notifier, Uid};

fn key(uid: u32) -> MailKey {
    MailKey {
        account: AccountId(1),
        mailbox: MailboxId(10),
        uid: Uid::new(uid).unwrap(),
    }
}

#[test]
fn a_damaged_queue_loads_what_it_can() {
    let saved = Notifier::default().save();
    let format = saved.lines().next().unwrap();
    let text = format!(
        "{format}\nquiet 1\n1 10 0 3 1\n1 10 5 x 1\n1 10 6 4 1 9\n1 10 7 5 1\n1 10 8 {} 1\n",
        u64::MAX
    );
    let (mut notifier, _) = Notifier::load(&text);
    assert_eq!(
        notifier.withdraw(&[key(6), key(7), key(8)]),
        [AlertId(5)]
    );
    notifier.quiet = false;
    let new = NewMail {
        key: key(9),
        from: None,
        subject: None,
        seen: false,
    };
    assert_eq!(notifier.arrived(&[new], &[])[0].id, AlertId(6));
}
