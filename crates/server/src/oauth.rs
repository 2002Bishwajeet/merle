//! Signing in to Google and Microsoft from a server, where there is no browser: the owner does it on
//! another device.

use engine::Provider;
use engine::oauth::{Client, DeviceSignIn, Grant, PastedSignIn};

use crate::admin::{Failed, print, read_secret, record};

/// The provider whose IMAP server is `host`.
#[cfg(not(feature = "testing"))]
pub(crate) fn provider(host: &str) -> Option<Provider> {
    Provider::for_host(host)
}

/// The OAuth client of this build for `provider`.
#[cfg(not(feature = "testing"))]
pub(crate) fn client(provider: Provider) -> Option<Client> {
    provider.client()
}

/// As without the feature, or the provider that `MERLE_TEST_OAUTH` starts with, whatever the server.
#[cfg(feature = "testing")]
pub(crate) fn provider(host: &str) -> Option<Provider> {
    match std::env::var("MERLE_TEST_OAUTH") {
        Ok(given) => Provider::from_key(given.split(' ').next()?),
        Err(_) => Provider::for_host(host),
    }
}

/// As without the feature, or a client of the endpoint that `MERLE_TEST_OAUTH` names after the provider,
/// with the client secret after that. Without an endpoint there is none, as in a build without a client id.
#[cfg(feature = "testing")]
pub(crate) fn client(provider: Provider) -> Option<Client> {
    let Ok(given) = std::env::var("MERLE_TEST_OAUTH") else {
        return provider.client();
    };
    let mut words = given.split(' ').skip(1).map(str::to_owned);
    let token_url = words.next()?;
    Some(Client {
        authorize_url: "https://login.invalid/authorize".into(),
        device_url: (provider == Provider::Microsoft).then(|| token_url.clone()),
        token_url,
        client_id: "test-client".into(),
        client_secret: words.next(),
        scope: provider.scope().into(),
        profile_scope: Some("profile".into()),
        extra: Vec::new(),
        redirect_host: "127.0.0.1".into(),
    })
}

/// Has the owner sign in to `provider` as `email` in a browser on any device: with a code to type there
/// where the provider allows that for mail, or by pasting the address the browser ends on. Asks for mail
/// alone: a server shows no name or photo.
pub(crate) fn sign_in(provider: Provider, email: &str) -> Result<Grant, Failed> {
    let mut client = client(provider).ok_or(Failed::NoClient(provider.name()))?;
    client.profile_scope = None;
    let stopped = |error| Failed::OAuth {
        provider: provider.name(),
        error,
    };
    if client.device_url.is_some() {
        let waiting = DeviceSignIn::start(client).map_err(stopped)?;
        print(&record(&[
            "device",
            waiting.verification_uri(),
            waiting.user_code(),
        ]))?;
        log::info!("open that page on any device, type the code there and sign in to this account");
        waiting.finish()
    } else {
        let waiting = PastedSignIn::start(client, email).map_err(stopped)?;
        print(&record(&["browser", waiting.url()]))?;
        log::info!(
            "open that link on any device and sign in to this account. The browser then ends on a page that \
             doesn't load: paste the whole address of that page here"
        );
        let address = read_secret("Address (it isn't shown): ")?;
        #[cfg(feature = "testing")]
        crate::crash_if_asked(&address);
        waiting.finish(address.expose())
    }
    .map_err(stopped)
}
