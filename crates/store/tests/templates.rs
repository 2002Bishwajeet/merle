//! The user's templates (#914).

mod common;

use common::open;
use mail_store::Template;

fn template(name: &str, text: &str) -> Template {
    Template {
        name: name.into(),
        subject: String::new(),
        text: text.into(),
        html: format!("<div>{text}</div>"),
    }
}

#[test]
fn templates_are_kept_by_name_changed_in_place_and_deleted() {
    let mut fixture = open();
    let store = &mut fixture.store;
    let hours = store
        .save_template(None, &template("opening hours", "9 to 5"))
        .unwrap();
    let address = store
        .save_template(None, &template("Address", "4 rue Lepic"))
        .unwrap();
    let changed = Template {
        subject: "When we open".into(),
        ..template("opening hours", "10 to 6")
    };
    assert_eq!(store.save_template(hours, &changed).unwrap(), hours);
    assert_eq!(
        store.templates().unwrap(),
        [
            (address.unwrap(), template("Address", "4 rue Lepic")),
            (hours.unwrap(), changed.clone())
        ]
    );

    store.delete_template(hours.unwrap()).unwrap();
    assert_eq!(
        store.save_template(hours, &changed).unwrap(),
        None,
        "one deleted since doesn't come back"
    );
    let next = store.save_template(None, &changed).unwrap();
    assert!(next.is_some() && next != hours, "an id isn't given out again");
}
