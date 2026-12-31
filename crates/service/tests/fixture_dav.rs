//! A calendar on the local fixture, which serves CalDAV (ADR-0007).

use engine::Credential;
use fixture::{ALICE, HOST, HTTP_PORT};
use mail_service::dav::{Answer, CALENDARS, Changes, Dav, Found, Written};

fn event(uid: &str, summary: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//Merle//EN\nBEGIN:VEVENT\nUID:{uid}\nDTSTAMP:20270101T090000Z\n\
         DTSTART:20270104T090000Z\nDTEND:20270104T100000Z\nSUMMARY:{summary}\nEND:VEVENT\nEND:VCALENDAR\n"
    )
}

#[test]
fn a_sync_reports_the_added_the_changed_and_the_deleted_event() {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let password = Credential::Password(ALICE.password.into());
    let open = |url: &str| Dav::new(&CALENDARS, url, ALICE.email, &password).unwrap();
    let found = open(&format!("http://{HOST}:{HTTP_PORT}"))
        .find(|_, _| None)
        .unwrap();
    assert!(found[0].writable);
    let calendar = open(&found[0].url);
    let features = calendar.features().unwrap();
    assert!(
        features.iter().any(|feature| feature == "calendar-access"),
        "{features:?}"
    );

    let put = |name: &str, etag: Option<&str>, summary: &str| {
        let href = calendar.new_href(name).unwrap();
        assert_eq!(
            calendar.put(&href, etag, &event(name, summary)),
            Ok(Written::Done)
        );
        href
    };
    let changed = put("changed", None, "Lunch");
    let deleted = put("deleted", None, "Dentist");
    let kept = put("kept", None, "Call");

    let Changes { found, token } = calendar.changes(None).unwrap();
    let Found::All(all) = found else {
        panic!("without a token it is everything: {found:?}");
    };
    let etag = |href: &str| {
        let version = all.iter().find(|(listed, _)| listed == href);
        version.map(|(_, etag)| etag.as_str()).unwrap()
    };
    assert_eq!(all.len(), 3);
    assert!(!etag(&kept).is_empty());

    put("changed", Some(etag(&changed)), "Lunch at one");
    assert_eq!(calendar.delete(&deleted, Some(etag(&deleted))), Ok(Written::Done));
    let added = put("added", None, "Review");

    let update = calendar.changes(token.as_deref()).unwrap();
    let Found::Since {
        changed: mut new,
        deleted: gone,
    } = update.found
    else {
        panic!("only what changed: {:?}", update.found);
    };
    new.sort();
    let hrefs: Vec<&String> = new.iter().map(|(href, _)| href).collect();
    assert_eq!((hrefs, gone), (vec![&added, &changed], vec![deleted]));

    let Answer::Items(events) = calendar.multiget([&changed]).unwrap() else {
        panic!("the event can be read");
    };
    assert_eq!(
        (&events.served[0].href, &events.served[0].etag),
        (&new[1].0, &new[1].1)
    );
    assert!(events.served[0].data.contains("SUMMARY:Lunch at one"));

    let nothing = calendar.changes(update.token.as_deref()).unwrap().found;
    let (changed, deleted) = (Vec::new(), Vec::new());
    assert_eq!(nothing, Found::Since { changed, deleted });
}
