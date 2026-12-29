use engine::Address;

pub(crate) fn sender(from: Option<&Address>) -> String {
    from.map_or_else(
        || "(no sender)".to_owned(),
        |from| {
            from.name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| from.email.clone())
        },
    )
}

/// Everyone a message goes to, by name where they have one: "Ada Lovelace, bob@example.org", or
/// `none` when it goes to nobody.
pub(crate) fn recipients<'a>(to: impl IntoIterator<Item = &'a Address>, none: &str) -> String {
    let names: Vec<String> = to.into_iter().map(|address| sender(Some(address))).collect();
    match names.is_empty() {
        true => none.to_owned(),
        false => names.join(", "),
    }
}

/// Who a message went to, as the reader says under the sender: "to me", or "to Ada, me" with the
/// user's own address, `own`, as "me".
pub(crate) fn addressees<'a>(to: impl IntoIterator<Item = &'a Address>, own: &str) -> String {
    let names: Vec<String> = to
        .into_iter()
        .map(|address| match address.email.eq_ignore_ascii_case(own) {
            true => "me".to_owned(),
            false => sender(Some(address)),
        })
        .collect();
    match names.is_empty() {
        true => "to nobody".to_owned(),
        false => format!("to {}", names.join(", ")),
    }
}

pub(crate) fn subject(subject: Option<&str>) -> String {
    subject
        .filter(|subject| !subject.trim().is_empty())
        .map_or_else(|| text!("message.no_subject").into(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ada(name: Option<&str>) -> Address {
        Address {
            name: name.map(Into::into),
            email: "ada@example.org".into(),
        }
    }

    #[test]
    fn a_sender_is_their_name_or_else_their_address() {
        assert_eq!(
            [
                sender(Some(&ada(Some("Ada Lovelace")))),
                sender(Some(&ada(None))),
                sender(Some(&ada(Some("  ")))),
            ],
            ["Ada Lovelace", "ada@example.org", "ada@example.org"]
        );
    }

    #[test]
    fn recipients_are_listed_by_name_or_else_address() {
        let bob = Address {
            name: None,
            email: "bob@example.org".into(),
        };
        assert_eq!(
            (
                recipients(&[ada(Some("Ada Lovelace")), bob], "nobody"),
                recipients(&[], "nobody")
            ),
            ("Ada Lovelace, bob@example.org".into(), "nobody".into())
        );
    }

    #[test]
    fn recipients_say_to_me_for_the_users_own_address() {
        let me = Address {
            name: Some("Me Myself".into()),
            email: "Me@Example.org".into(),
        };
        assert_eq!(
            [
                addressees(std::slice::from_ref(&me), "me@example.org"),
                addressees(&[ada(Some("Ada")), me], "me@example.org"),
                addressees(&[], "me@example.org"),
            ],
            ["to me", "to Ada, me", "to nobody"]
        );
    }

    #[test]
    fn missing_senders_and_blank_subjects_say_so() {
        assert_eq!(
            (sender(None), subject(None), subject(Some(" \t"))),
            ("(no sender)".into(), "(no subject)".into(), "(no subject)".into())
        );
    }
}
