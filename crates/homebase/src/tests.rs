use std::thread;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use engine::Secret;
use identity::{ADDRESS, CURRENT, DOMAIN, Drive, IDENT, Identity, OLD, Owner, PASSWORD, come_back, query};
use serde_json::{Value, json};
use zeroize::ZeroizeOnDrop;

use crate::drive::{EMAIL_DRIVE, EMAIL_DRIVE_TYPE};
use crate::login::config;
use crate::{AppPassword, Error, Keyring, Login, Mailbox, Mode, Result, SignIn};

mod identity;

const DEVICE: &str = "Bag End";
const WAIT: Duration = Duration::from_secs(20);

/// Signs in on `identity` as `owner` decides, and gives what the browser is shown too.
fn sign_in(identity: &Identity, owner: &Owner) -> (String, Result<Login>) {
    let sign_in = SignIn::with(identity.agent(), DOMAIN, DEVICE).unwrap();
    let url = sign_in.url().to_owned();
    let waiting = thread::spawn(move || sign_in.finish(WAIT));
    (identity.browse(&url, owner), waiting.join().unwrap())
}

fn keyrings() -> Vec<Keyring> {
    let keyring = |(fingerprint, armour): (&str, &str), is_current| Keyring {
        fingerprint: fingerprint.into(),
        secret_key: armour.into(),
        is_current,
    };
    vec![keyring(OLD, false), keyring(CURRENT, true)]
}

#[test]
fn the_whole_sign_in_ends_with_a_mailbox_and_a_password() {
    let identity = Identity::with(Drive::Private);
    let (shown, login) = sign_in(&identity, &Owner::Agrees);
    let login = login.unwrap();
    let mailbox = login.mailbox().unwrap();
    let password = login.make_app_password(&mailbox.address, DEVICE).unwrap();
    assert_eq!(shown, "HTTP/1.1 303 See Other");
    assert_eq!(login.to_secret(), identity.login().to_secret());
    assert_eq!(
        (mailbox.address.as_str(), mailbox.keyrings),
        (ADDRESS, keyrings())
    );
    assert_eq!(password.secret, Secret::from(PASSWORD));
}

#[test]
fn the_sign_in_asks_for_read_and_write_on_the_email_drive_and_nothing_else() {
    let sign_in = SignIn::start(" Frodo.Example.com ", DEVICE).unwrap();
    let page = sign_in.url().split('?').next().unwrap();
    let asked = query(sign_in.url());
    let mut request: Value = serde_json::from_str(asked["permission_request"].as_str().unwrap()).unwrap();
    let drives: Value = serde_json::from_str(request["d"].take().as_str().unwrap()).unwrap();
    assert_eq!(page, "https://frodo.example.com/api/v2/youauth/authorize");
    assert_eq!(
        drives,
        json!([{ "a": EMAIL_DRIVE, "t": EMAIL_DRIVE_TYPE, "ts": "email", "p": 3 }])
    );
    assert_eq!(
        request,
        json!({
            "appId": "1b5a9f0de3244d809829b129384d5a50",
            "n": "Merle",
            "as": "merle",
            "fn": DEVICE,
            "d": null,
            "cd": "[]",
            "return": asked["redirect_uri"],
        })
    );
    assert_eq!(
        [
            &asked["client_id"],
            &asked["client_type"],
            &asked["client_info"],
            &asked["zk_app_key"]
        ],
        ["1b5a9f0de3244d809829b129384d5a50", "app", DEVICE, "1"]
    );
}

#[test]
fn an_identity_is_a_bare_domain() {
    let typed = [
        "frodo",
        "",
        "https://frodo.example.com",
        "frodo.example.com:8443",
        "a@b.example",
        "a.example/x",
        "a..b",
    ];
    for typed in typed {
        assert_eq!(
            SignIn::start(typed, DEVICE).unwrap_err(),
            Error::NotAnIdentity,
            "{typed}"
        );
    }
}

#[test]
fn a_name_is_an_identity_only_when_it_answers_as_one() {
    let check = |failing: &[(&str, u16)], name: &str| {
        let identity = Identity::failing(Drive::Private, failing);
        SignIn::with(identity.agent(), name, DEVICE).unwrap().check()
    };
    assert_eq!(check(&[], DOMAIN), Ok(()));
    // The same server under another name, and a website that has nothing there or shows a page.
    assert_eq!(check(&[], "sam.example.com"), Err(Error::NotAnIdentity));
    for status in [404, 403, 302, 200] {
        assert_eq!(
            check(&[(IDENT, status)], DOMAIN),
            Err(Error::NotAnIdentity),
            "{status}"
        );
    }
    assert!(matches!(
        check(&[(IDENT, 503)], DOMAIN),
        Err(Error::Refused { status: 503, .. })
    ));
}

#[test]
fn a_refusal_in_the_browser_ends_the_sign_in() {
    let identity = Identity::with(Drive::Private);
    let (shown, login) = sign_in(&identity, &Owner::Declines);
    assert_eq!(shown, "HTTP/1.1 303 See Other");
    assert_eq!(login.err(), Some(Error::Declined));
    assert!(identity.lines().is_empty(), "nothing is asked of the identity");
}

#[test]
fn a_first_sign_in_without_an_email_drive_says_that_email_may_not_be_set_up() {
    let identity = Identity::with(Drive::Missing);
    let error = sign_in(&identity, &Owner::Agrees).1.err().unwrap();
    assert_eq!(error, Error::Declined);
    assert!(error.to_string().contains("email isn't set up on this identity"));
    assert!(identity.lines().is_empty(), "nothing is asked of the identity");
}

#[test]
fn a_sign_in_that_the_app_cancels_is_not_a_declined_one() {
    let identity = Identity::with(Drive::Private);
    let sign_in = SignIn::with(identity.agent(), DOMAIN, DEVICE).unwrap();
    sign_in.canceller().cancel();
    let cancelled = sign_in.finish(WAIT).err();
    assert!(matches!(cancelled, Some(Error::SignIn(engine::Error::Auth(_)))));
}

#[test]
fn an_answer_with_another_state_is_turned_away() {
    let identity = Identity::with(Drive::Private);
    let sign_in = SignIn::with(identity.agent(), DOMAIN, DEVICE).unwrap();
    let url = sign_in.url().to_owned();
    let waiting = thread::spawn(move || sign_in.finish(WAIT));
    let forged = come_back(&url, "identity=x&public_key=k&salt=c2FsdA%3D%3D&state=another");
    assert_eq!(forged, "HTTP/1.1 400 Bad Request");
    assert!(identity.lines().is_empty(), "nothing is asked of the identity");
    identity.browse(&url, &Owner::Agrees);
    assert!(waiting.join().unwrap().is_ok(), "the real answer still counts");
}

#[test]
fn a_login_from_before_the_email_drive_went_says_that_email_is_not_set_up() {
    let identity = Identity::with(Drive::Missing);
    let login = identity.login();
    assert_eq!(login.mailbox(), Err(Error::EmailNotSetUp));
    assert_eq!(
        login.make_app_password(ADDRESS, DEVICE),
        Err(Error::EmailNotSetUp)
    );
    assert_eq!(
        identity.lines(),
        ["GET /api/v2/mail/status", "GET /api/v2/auth/context"],
        "nothing is made"
    );
}

#[test]
fn a_private_drives_keyrings_are_read_with_the_current_one_marked() {
    let mailbox = Identity::with(Drive::Private).login().mailbox();
    assert_eq!(
        mailbox,
        Ok(Mailbox {
            address: ADDRESS.into(),
            mode: Mode::Encrypted,
            keyrings: keyrings(),
        })
    );
    // Its files can't be opened, and saying that there are none would lose the owner's old mail.
    let unfilled = Identity::with(Drive::PrivateWithoutOurKey).login().mailbox();
    assert_eq!(unfilled, Err(Error::SignInAgain));
}

#[test]
fn an_older_drives_keyrings_are_read_too() {
    assert_eq!(
        Identity::with(Drive::Older).login().mailbox(),
        Ok(Mailbox {
            address: ADDRESS.into(),
            mode: Mode::Standard,
            keyrings: keyrings(),
        })
    );
}

#[test]
fn every_page_of_keyrings_is_read() {
    let identity = Identity::paging(Drive::Private, 1);
    assert_eq!(identity.login().mailbox().unwrap().keyrings, keyrings());
    let queries = identity
        .lines()
        .iter()
        .filter(|line| line.ends_with("/query-batch"))
        .count();
    assert_eq!(queries, 3);
    // A page that never moves on.
    let endless = Identity::paging(Drive::Private, 0).login().mailbox();
    assert!(matches!(endless, Err(Error::Protocol(_))));
}

#[test]
fn an_app_password_is_named_after_the_device_and_recorded_on_the_drive() {
    for (drive, lock) in [(Drive::Private, "zkDrive"), (Drive::Older, "aes")] {
        let identity = Identity::with(drive);
        let password = identity.login().make_app_password(ADDRESS, DEVICE);
        assert_eq!(
            password,
            Ok(AppPassword {
                id: "7/a".into(),
                secret: PASSWORD.into(),
            })
        );
        let asked = identity.asked();
        let [_, issue, record] = &asked[..] else {
            panic!("asked {:?}", identity.lines());
        };
        assert_eq!(
            (issue.line.as_str(), &issue.body),
            (
                "POST /api/v2/mail/app-passwords",
                &json!({ "primaryEmailAddress": ADDRESS, "label": "Merle on Bag End" })
            )
        );
        assert_eq!(
            record.body["content"],
            json!({
                "id": "7/a",
                "label": "Merle on Bag End",
                "secret": PASSWORD,
                "emailAddress": ADDRESS,
                "createdUtc": 1_798_574_567_000_i64,
            })
        );
        let descriptor = &record.body["descriptor"];
        let metadata = &descriptor["fileMetadata"];
        assert_eq!(descriptor["encryptedKeyHeader"]["type"], lock);
        assert_eq!(
            [
                &metadata["appData"]["fileType"],
                &metadata["isEncrypted"],
                &metadata["allowDistribution"]
            ],
            [&json!(7304), &json!(true), &json!(false)]
        );
        assert_eq!(
            metadata["accessControlList"],
            json!({ "requiredSecurityGroup": "owner" })
        );
    }
}

#[test]
fn a_password_whose_record_fails_is_revoked_and_the_failure_reported() {
    let record = format!("POST /api/v2/drives/{EMAIL_DRIVE}/files");
    let revoke = "DELETE /api/v2/mail/app-passwords/7%2Fa";
    let identity = Identity::failing(Drive::Private, &[(&record, 500)]);
    let cause = "the identity answered 500 when asked to record the app password".to_owned();
    assert_eq!(
        identity.login().make_app_password(ADDRESS, DEVICE),
        Err(Error::PasswordRevoked { cause: cause.clone() })
    );
    assert_eq!(identity.lines()[2..], [record.as_str(), revoke]);

    let identity = Identity::failing(Drive::Private, &[(&record, 500), (revoke, 503)]);
    assert_eq!(
        identity.login().make_app_password(ADDRESS, DEVICE),
        Err(Error::PasswordNotRevoked {
            cause,
            revoking: "the identity answered 503 when asked to revoke the app password".into(),
        })
    );
}

#[test]
fn an_app_password_is_revoked_by_its_id() {
    let revoke = "DELETE /api/v2/mail/app-passwords/7%2Fa";
    let identity = Identity::with(Drive::Private);
    assert_eq!(identity.login().revoke_app_password("7/a"), Ok(()));
    assert_eq!(identity.lines(), [revoke]);
    let failing = Identity::failing(Drive::Private, &[(revoke, 401)]);
    assert_eq!(
        failing.login().revoke_app_password("7/a"),
        Err(Error::SignInAgain)
    );
}

#[test]
fn the_login_is_one_secret_that_opens_again() {
    let identity = Identity::with(Drive::Private);
    let kept = identity.login().to_secret();
    let login = Login::read(identity.agent(), &kept).unwrap();
    assert_eq!(login.mailbox().unwrap().keyrings, keyrings());
    assert_eq!(Login::from_secret(&kept).unwrap().to_secret(), kept);
    for damaged in ["", "frodo.example.com dG9rZW4= c2hvcnQ= c2hvcnQ="] {
        assert!(matches!(
            Login::from_secret(&damaged.into()),
            Err(Error::Protocol(_))
        ));
    }
}

#[test]
fn the_login_is_wiped_on_drop() {
    fn wiped_on_drop(_: &impl ZeroizeOnDrop) {}
    // Every field is named, so that a new one is looked at here.
    let Login {
        agent: _,
        identity: _,
        token,
        shared_secret,
        app_key,
    } = &Identity::with(Drive::Private).login();
    wiped_on_drop(token);
    wiped_on_drop(shared_secret);
    wiped_on_drop(app_key);
}

#[test]
fn neither_debug_nor_an_error_shows_the_login() {
    let status = "GET /api/v2/mail/status";
    // The answers to requests that go wrong repeat the token.
    let failures = [500, 401, 200].map(|answered| {
        let identity = Identity::failing(Drive::Private, &[(status, answered)]);
        let login = identity.login();
        let error = login.mailbox().unwrap_err();
        (login, format!("{error} {error:?}"))
    });
    for (login, error) in failures {
        let kept = login.to_secret();
        let token = STANDARD.decode(login.token.expose()).unwrap();
        let damaged = format!("{} more", kept.expose());
        let unread = Login::from_secret(&damaged.into()).unwrap_err();
        let shown = format!("{login:?} {login:#?} {kept:?} {error} {unread} {unread:?}");
        for secret in [&token[..], &login.shared_secret[..], &login.app_key[..]] {
            assert!(!fixture::shows(shown.as_bytes(), secret), "{shown}");
        }
    }
}

#[test]
fn the_identity_is_contacted_over_https_only() {
    let agent = ureq::Agent::from(config().build());
    let refused = agent.get(format!("http://{DOMAIN}/api/v2/mail/status")).call();
    assert!(matches!(refused, Err(ureq::Error::RequireHttpsOnly(_))));
}

#[test]
fn a_redirect_to_another_host_is_refused() {
    let token = "POST /api/v2/youauth/token";
    let identity = Identity::failing(Drive::Private, &[(token, 307), ("GET /api/v2/mail/status", 302)]);
    let (_, login) = sign_in(&identity, &Owner::Agrees);
    assert!(matches!(login, Err(Error::Refused { status: 307, .. })));
    assert!(matches!(
        identity.login().mailbox(),
        Err(Error::Refused { status: 302, .. })
    ));
    let hosts: Vec<String> = identity.asked().into_iter().map(|asked| asked.host).collect();
    assert_eq!(hosts, [DOMAIN, DOMAIN]);
}
