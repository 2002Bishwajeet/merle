//! The account setup screen: the address and app password, the IMAP server with its port and
//! security, the username, and the SMTP server with its own. The servers are looked up from the
//! address while the user hasn't typed any (`engine::autoconfig`). The login is checked against
//! the server before the account is saved, with its password in the keyring (SPEC §3.1). A Gmail
//! or Microsoft 365 server signs in with OAuth in the system browser instead, where the build has
//! the provider's client, and the keyring keeps the refresh token. The same form edits an account.

use engine::autoconfig::{Found, Source};
use engine::{Account, AccountId, Provider, SmtpServer, TlsMode};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::form::{field, v_form};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};

use crate::mail::{Mail, NewAccount};
use crate::theme::{self, StyledText as _, TextRole};

const IMAPS_PORT: &str = "993";
const SMTPS_PORT: &str = "465";

/// What the user typed, before it is checked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountForm {
    pub email: String,
    pub password: String,
    pub host: String,
    pub port: String,
    pub starttls: bool,
    /// Empty for the email address.
    pub username: String,
    /// Editing a saved account, whose saved password an empty one keeps.
    pub editing: bool,
    /// Empty for one named like the IMAP server.
    pub smtp_host: String,
    pub smtp_port: String,
    pub smtp_starttls: bool,
    /// Empty for the IMAP username.
    pub smtp_username: String,
    /// The provider to sign in with in the browser instead of a password.
    pub oauth: Option<Provider>,
}

impl AccountForm {
    pub fn validate(&self) -> Result<NewAccount, String> {
        let email = self.email.trim();
        let host = self.host.trim();
        if !email.contains('@') {
            return Err("Enter your email address, like ada@example.org.".into());
        }
        if self.password.is_empty() && !self.editing && self.oauth.is_none() {
            return Err("Enter the app password.".into());
        }
        if host.is_empty() {
            return Err("Enter the IMAP server, like imap.example.org.".into());
        }
        let port = match self.port.trim().parse::<u16>() {
            Ok(port) if port > 0 => port,
            _ => return Err("The port is a number, usually 993.".into()),
        };
        if self.starttls {
            return Err("STARTTLS isn't supported yet. Use the server's TLS port, usually 993.".into());
        }
        Ok(NewAccount {
            email: email.to_owned(),
            password: self.password.clone(),
            host: host.to_owned(),
            port,
            username: self.login().to_owned(),
            smtp: self.smtp()?,
            oauth: self.oauth,
        })
    }

    fn smtp(&self) -> Result<Option<SmtpServer>, String> {
        let host = self.smtp_host.trim();
        if host.is_empty() {
            return Ok(None);
        }
        let port = match self.smtp_port.trim().parse::<u16>() {
            Ok(port) if port > 0 => port,
            _ => return Err("The SMTP port is a number, usually 465.".into()),
        };
        let username = match self.smtp_username.trim() {
            "" => self.login(),
            username => username,
        };
        Ok(Some(SmtpServer {
            host: host.to_owned(),
            port,
            tls: if self.smtp_starttls {
                TlsMode::StartTls
            } else {
                TlsMode::Implicit
            },
            username: username.to_owned(),
        }))
    }

    /// The username, or the email address when it is empty.
    fn login(&self) -> &str {
        match self.username.trim() {
            "" => self.email.trim(),
            username => username,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupEvent {
    Added,
    Cancelled,
}

pub struct AccountSetup {
    mail: Entity<Mail>,
    editing: Option<AccountId>,
    email: Entity<InputState>,
    password: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    username: Entity<InputState>,
    starttls: bool,
    smtp_host: Entity<InputState>,
    smtp_port: Entity<InputState>,
    smtp_username: Entity<InputState>,
    smtp_starttls: bool,
    cancellable: bool,
    error: Option<SharedString>,
    checking: Option<Task<()>>,
    /// The provider whose sign-in page is open in the browser, until it comes back.
    signing_in: Option<Provider>,
    /// The address last looked up, and the server found for it.
    looked_up: Option<(String, Option<Found>)>,
    looking_up: Option<Task<()>>,
    /// The server fields as the latest lookup filled them, to tell whether the user changed
    /// them. The next lookup empties them, so they never outlive the answer they came from.
    filled: Option<Servers>,
    /// The hosts found over plain HTTP or by DNS that the user ticked they checked.
    checked_hosts: Vec<String>,
    _subscriptions: Vec<Subscription>,
}

/// The server fields, trimmed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Servers {
    host: String,
    port: String,
    username: String,
    starttls: bool,
    smtp_host: String,
    smtp_port: String,
    smtp_username: String,
    smtp_starttls: bool,
}

impl Servers {
    fn empty() -> Self {
        Self {
            host: String::new(),
            port: IMAPS_PORT.to_owned(),
            username: String::new(),
            starttls: false,
            smtp_host: String::new(),
            smtp_port: SMTPS_PORT.to_owned(),
            smtp_username: String::new(),
            smtp_starttls: false,
        }
    }
}

impl EventEmitter<SetupEvent> for AccountSetup {}

impl Focusable for AccountSetup {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.email.read(cx).focus_handle(cx)
    }
}

impl AccountSetup {
    /// `cancellable` offers a way back, for when there is already an account to go back to.
    pub fn new(mail: Entity<Mail>, cancellable: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let email = input("ada@example.org", window, cx);
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let host = input("imap.example.org", window, cx);
        let port = cx.new(|cx| InputState::new(window, cx).default_value(IMAPS_PORT));
        let username = input("Same as the email address", window, cx);
        let smtp_host = input("smtp.example.org", window, cx);
        let smtp_port = cx.new(|cx| InputState::new(window, cx).default_value(SMTPS_PORT));
        let smtp_username = input("Same as the IMAP username", window, cx);
        let mut subscriptions: Vec<Subscription> = [
            &email,
            &password,
            &host,
            &port,
            &username,
            &smtp_host,
            &smtp_port,
            &smtp_username,
        ]
        .into_iter()
        .map(|input| {
            cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.submit(window, cx);
                }
            })
        })
        .collect();
        subscriptions.push(
            cx.subscribe_in(&email, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::Blur = event {
                    this.look_up(window, cx);
                }
            }),
        );
        email.update(cx, |email, cx| email.focus(window, cx));
        Self {
            mail,
            editing: None,
            email,
            password,
            host,
            port,
            username,
            starttls: false,
            smtp_host,
            smtp_port,
            smtp_username,
            smtp_starttls: false,
            cancellable,
            error: None,
            checking: None,
            signing_in: None,
            looked_up: None,
            looking_up: None,
            filled: None,
            checked_hosts: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    /// The form for changing `account`, filled in with it; an empty password keeps the saved
    /// password of an account that signs in with one.
    pub fn edit(mail: Entity<Mail>, account: &Account, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut setup = Self::new(mail, true, window, cx);
        setup.editing = Some(account.id);
        let email = account.identities.default_identity().email;
        let username = unless_same(&account.username, &email);
        setup
            .email
            .update(cx, |input, cx| input.set_value(email, window, cx));
        setup.set_servers(
            Servers {
                host: account.host.clone(),
                port: account.port.to_string(),
                username,
                starttls: false,
                smtp_host: account.smtp.host.clone(),
                smtp_port: account.smtp.port.to_string(),
                smtp_username: unless_same(&account.smtp.username, &account.username),
                smtp_starttls: account.smtp.tls == TlsMode::StartTls,
            },
            window,
            cx,
        );
        if account.oauth.is_none() {
            setup.password.update(cx, |password, cx| {
                password.set_placeholder("Leave empty to keep the saved password", window, cx);
            });
        }
        setup
    }

    pub fn form(&self, cx: &App) -> AccountForm {
        let value = |input: &Entity<InputState>| input.read(cx).value().to_string();
        AccountForm {
            email: value(&self.email),
            password: value(&self.password),
            host: value(&self.host),
            port: value(&self.port),
            starttls: self.starttls,
            username: value(&self.username),
            editing: self.editing.is_some(),
            smtp_host: value(&self.smtp_host),
            smtp_port: value(&self.smtp_port),
            smtp_starttls: self.smtp_starttls,
            smtp_username: value(&self.smtp_username),
            oauth: self.oauth(cx),
        }
    }

    /// The provider whose server the form holds, when this build can sign in with it in the
    /// browser.
    fn oauth(&self, cx: &App) -> Option<Provider> {
        let host = self.host.read(cx).value();
        Provider::for_host(host.trim()).filter(|provider| self.mail.read(cx).signs_in_with(*provider))
    }

    /// Whether the address's server is being looked up.
    pub fn looking_up(&self) -> bool {
        self.looking_up.is_some()
    }

    fn servers(&self, cx: &App) -> Servers {
        let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        Servers {
            host: value(&self.host),
            port: value(&self.port),
            username: value(&self.username),
            starttls: self.starttls,
            smtp_host: value(&self.smtp_host),
            smtp_port: value(&self.smtp_port),
            smtp_username: value(&self.smtp_username),
            smtp_starttls: self.smtp_starttls,
        }
    }

    /// Whether the server fields hold nothing the user typed: empty, or as the lookup filled them.
    fn untouched(&self, cx: &App) -> bool {
        let servers = self.servers(cx);
        servers == Servers::empty() || self.filled.as_ref() == Some(&servers)
    }

    /// The IMAP and SMTP hosts the lookup filled that the form still holds, whatever else was
    /// edited.
    fn found_hosts_in_form(&self, cx: &App) -> Vec<String> {
        let Some(filled) = &self.filled else {
            return Vec::new();
        };
        let servers = self.servers(cx);
        [
            (&filled.host, servers.host),
            (&filled.smtp_host, servers.smtp_host),
        ]
        .into_iter()
        .filter(|(found, in_form)| *found == in_form)
        .map(|(found, _)| found.clone())
        .collect()
    }

    /// The hosts found over plain HTTP or by DNS that the form still holds, which the user must
    /// check before connecting.
    fn untrusted_hosts(&self, cx: &App) -> Vec<String> {
        let untrusted = self
            .looked_up
            .as_ref()
            .and_then(|(_, found)| found.as_ref())
            .is_some_and(|found| !found.trusted());
        if untrusted {
            self.found_hosts_in_form(cx)
        } else {
            Vec::new()
        }
    }

    /// The hosts found over plain HTTP or by DNS that the form holds and the user hasn't ticked
    /// they checked.
    fn unchecked_servers(&self, cx: &App) -> Option<Vec<String>> {
        let unchecked: Vec<String> = self
            .untrusted_hosts(cx)
            .into_iter()
            .filter(|host| !self.checked_hosts.contains(host))
            .collect();
        (!unchecked.is_empty()).then_some(unchecked)
    }

    fn look_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.email.read(cx).value().trim().to_owned();
        let asked = self.looked_up.as_ref().map(|(asked, _)| asked);
        if self.editing.is_some() || !email.contains('@') || asked == Some(&email) || !self.untouched(cx) {
            return;
        }
        if self.filled.take().is_some() {
            self.set_servers(Servers::empty(), window, cx);
        }
        self.looked_up = Some((email.clone(), None));
        let lookup = self.mail.read(cx).autoconfig(email, cx);
        self.looking_up = Some(cx.spawn_in(window, async move |this, cx| {
            let found = lookup.await;
            this.update_in(cx, |this, window, cx| this.found(found, window, cx))
                .ok();
        }));
        cx.notify();
    }

    fn found(&mut self, found: Option<Found>, window: &mut Window, cx: &mut Context<Self>) {
        self.looking_up = None;
        cx.notify();
        let Some((email, answer)) = self.looked_up.as_mut() else {
            return;
        };
        *answer = found.clone();
        let email = email.clone();
        let Some(found) = found.filter(|_| self.untouched(cx)) else {
            return;
        };
        let username = if found.username.eq_ignore_ascii_case(&email) {
            String::new()
        } else {
            found.username.clone()
        };
        let servers = Servers {
            smtp_username: unless_same(&found.smtp.username, &found.username),
            smtp_host: found.smtp.host,
            smtp_port: found.smtp.port.to_string(),
            smtp_starttls: found.smtp.tls == TlsMode::StartTls,
            host: found.host,
            port: found.port.to_string(),
            username,
            starttls: found.starttls,
        };
        self.set_servers(servers, window, cx);
        self.checked_hosts.clear();
        self.filled = Some(self.servers(cx));
    }

    fn set_servers(&mut self, servers: Servers, window: &mut Window, cx: &mut Context<Self>) {
        for (input, value) in [
            (&self.host, servers.host),
            (&self.port, servers.port),
            (&self.username, servers.username),
            (&self.smtp_host, servers.smtp_host),
            (&self.smtp_port, servers.smtp_port),
            (&self.smtp_username, servers.smtp_username),
        ] {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.starttls = servers.starttls;
        self.smtp_starttls = servers.smtp_starttls;
    }

    /// The checkbox confirming the untrusted hosts in the form, naming each of them.
    fn confirmation(&self, cx: &App) -> Option<SharedString> {
        let hosts = self.untrusted_hosts(cx);
        (!hosts.is_empty()).then(|| format!("I checked {}", hosts.join(" and ")).into())
    }

    /// The line under the address about its lookup, and whether it asks the user to check.
    fn lookup_line(&self, cx: &App) -> Option<(SharedString, bool)> {
        if self.looking_up.is_some() {
            return Some(("Looking up the server…".into(), false));
        }
        let (email, found) = self.looked_up.as_ref()?;
        let domain = email.rsplit('@').next().unwrap_or_default();
        let Some(found) = found else {
            return Some((
                format!("No settings found for {domain}. Enter the server from your provider.").into(),
                false,
            ));
        };
        if self.found_hosts_in_form(cx).is_empty() {
            return None;
        }
        let line = match &found.source {
            Source::Domain => format!("Found in {domain}'s own settings."),
            Source::Ispdb => format!(
                "Found in Thunderbird's provider database{}.",
                found
                    .provider
                    .as_ref()
                    .map_or_default(|provider| format!(" ({provider})"))
            ),
            Source::DomainOverHttp => format!(
                "Found in {domain}'s settings over an unencrypted connection, which someone on \
                 the network could have changed. Check the servers before connecting."
            ),
            Source::Mx(exchanger) => format!(
                "Guessed from {domain}'s mail server, {exchanger}, which someone on the network \
                 could have changed. Check the servers before connecting."
            ),
        };
        Some((line.into(), !found.trusted()))
    }

    /// The sentence under the form when the account can't be added.
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// Whether the screen offers a way back; the first account can't be skipped.
    pub fn cancellable(&self) -> bool {
        self.cancellable
    }

    pub fn checking(&self) -> bool {
        self.checking.is_some()
    }

    /// Gives up waiting for the browser, which closes the sign-in's port, or goes back.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.signing_in.take().is_some() {
            self.checking = None;
            self.error = None;
            cx.notify();
        } else {
            cx.emit(SetupEvent::Cancelled);
        }
    }

    fn submit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.checking.is_some() {
            return;
        }
        if let Some(confirmation) = self
            .confirmation(cx)
            .filter(|_| self.unchecked_servers(cx).is_some())
        {
            self.error = Some(format!("Check the servers, then tick \u{201c}{confirmation}\u{201d}.").into());
            cx.notify();
            return;
        }
        let account = match self.form(cx).validate() {
            Ok(account) => account,
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
                return;
            }
        };
        self.error = None;
        self.signing_in = account.oauth;
        let signing_in = account.oauth.map(|provider| {
            self.mail
                .read(cx)
                .sign_in_with_browser(provider, &account.email, cx)
        });
        self.checking = Some(cx.spawn(async move |this, cx| {
            let mut account = account;
            let signed_in = match signing_in {
                Some(signing_in) => signing_in.await.map(|token| account.password = token),
                None => Ok(()),
            };
            let added = match signed_in {
                Ok(()) => {
                    let adding = this.update(cx, |this, cx| {
                        this.signing_in = None;
                        cx.notify();
                        let editing = this.editing;
                        this.mail.update(cx, |mail, cx| match editing {
                            Some(id) => mail.edit_account(id, account, cx),
                            None => mail.add_account(account, cx),
                        })
                    });
                    let Ok(adding) = adding else { return };
                    adding.await
                }
                Err(error) => Err(error),
            };
            this.update(cx, |this, cx| {
                this.checking = None;
                this.signing_in = None;
                match added {
                    Ok(()) => cx.emit(SetupEvent::Added),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

impl Render for AccountSetup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let checking = self.checking.is_some();
        let waiting_for_browser = self.signing_in.is_some();
        let lookup_line = self.lookup_line(cx);
        let confirmation = self.confirmation(cx);
        let confirmed = self.unchecked_servers(cx).is_none();
        let oauth = self.oauth(cx);
        let (title, commit) = match self.editing {
            Some(_) => ("Edit account", "Save"),
            None => ("Add a mail account", "Add account"),
        };
        let (intro, commit): (SharedString, SharedString) = match oauth {
            Some(provider) => (
                format!(
                    "You sign in with {0} in your browser; Merle never sees your password. The \
                     sign-in is kept in the system keyring.",
                    provider.name()
                )
                .into(),
                format!("Sign in with {}", provider.name()).into(),
            ),
            None => (
                "Use an app password from your mail provider. It is kept in the system keyring.".into(),
                commit.into(),
            ),
        };
        let busy: SharedString = match self.signing_in {
            Some(provider) => format!("Waiting for {}…", provider.name()).into(),
            None => "Connecting…".into(),
        };
        v_flex()
            .id("account-setup")
            .size_full()
            .items_center()
            .justify_center()
            .overflow_y_scroll()
            .p(space.xl)
            .child(
                v_flex()
                    .w(theme::setup_form_width())
                    .max_w_full()
                    .gap(space.lg)
                    .child(
                        v_flex()
                            .gap(space.xs)
                            .child(div().text_role(TextRole::ViewTitle).child(title))
                            .child(
                                div()
                                    .text_role(TextRole::Chrome)
                                    .text_color(theme.muted_foreground)
                                    .child(intro),
                            ),
                    )
                    .child(
                        v_form()
                            .child(
                                field()
                                    .label("Email address")
                                    .child(named("setup-email", Input::new(&self.email)))
                                    .when_some(lookup_line, |field, (line, warning)| {
                                        let colour = if warning {
                                            theme.warning
                                        } else {
                                            theme.muted_foreground
                                        };
                                        field.description_fn(move |_, _| {
                                            div()
                                                .id("setup-lookup")
                                                .test_support()
                                                .text_color(colour)
                                                .child(line.clone())
                                        })
                                    }),
                            )
                            .when(oauth.is_none(), |form| {
                                form.child(
                                    field().label("App password").child(named(
                                        "setup-password",
                                        Input::new(&self.password).mask_toggle(),
                                    )),
                                )
                            })
                            .child(
                                field()
                                    .label("IMAP server")
                                    .child(named("setup-host", Input::new(&self.host))),
                            )
                            .child(
                                field()
                                    .label("Port")
                                    .child(named("setup-port", Input::new(&self.port))),
                            )
                            .child(
                                field().label("Security").child(
                                    RadioGroup::horizontal("security")
                                        .child(Radio::new("tls").label("TLS"))
                                        .child(Radio::new("starttls").label("STARTTLS"))
                                        .selected_index(Some(usize::from(self.starttls)))
                                        .on_click(cx.listener(|this, index: &usize, _, cx| {
                                            this.starttls = *index == 1;
                                            cx.notify();
                                        })),
                                ),
                            )
                            .child(
                                field()
                                    .label("Username")
                                    .child(named("setup-username", Input::new(&self.username))),
                            )
                            .child(
                                field()
                                    .label("SMTP server")
                                    .child(named("setup-smtp-host", Input::new(&self.smtp_host))),
                            )
                            .child(
                                field()
                                    .label("SMTP port")
                                    .child(named("setup-smtp-port", Input::new(&self.smtp_port))),
                            )
                            .child(
                                field().label("SMTP security").child(
                                    RadioGroup::horizontal("smtp-security")
                                        .child(Radio::new("smtp-tls").label("TLS"))
                                        .child(Radio::new("smtp-starttls").label("STARTTLS"))
                                        .selected_index(Some(usize::from(self.smtp_starttls)))
                                        .on_click(cx.listener(|this, index: &usize, _, cx| {
                                            this.smtp_starttls = *index == 1;
                                            cx.notify();
                                        })),
                                ),
                            )
                            .child(
                                field()
                                    .label("SMTP username")
                                    .child(named("setup-smtp-username", Input::new(&self.smtp_username))),
                            )
                            .when_some(confirmation, |form, confirmation| {
                                form.child(
                                    field().child(
                                        Checkbox::new("setup-servers-checked")
                                            .label(confirmation)
                                            .checked(confirmed)
                                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                                this.checked_hosts = if *checked {
                                                    this.untrusted_hosts(cx)
                                                } else {
                                                    Vec::new()
                                                };
                                                this.error = None;
                                                cx.notify();
                                            })),
                                    ),
                                )
                            }),
                    )
                    .when_some(self.error.clone(), |form, error| {
                        form.child(
                            div()
                                .id("setup-error")
                                .test_support()
                                .text_role(TextRole::Chrome)
                                .text_color(theme.danger)
                                .child(error),
                        )
                    })
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(space.sm)
                            .when(self.cancellable || waiting_for_browser, |buttons| {
                                buttons.child(
                                    div().id("setup-cancel").test_support().child(
                                        Button::new("cancel-setup")
                                            .ghost()
                                            .label("Cancel")
                                            .disabled(checking && !waiting_for_browser)
                                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                                    ),
                                )
                            })
                            .child(
                                Button::new("add-account")
                                    .primary()
                                    .label(if checking { busy } else { commit })
                                    .disabled(checking)
                                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                            ),
                    ),
            )
    }
}

fn named(id: &'static str, input: Input) -> impl IntoElement {
    div().id(id).test_support().child(input)
}

/// `username`, or empty when it is `default`, which an empty field stands for.
fn unless_same(username: &str, default: &str) -> String {
    if username == default {
        String::new()
    } else {
        username.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use engine::autoconfig::{ISPDB, Net};
    use engine::oauth::Client;
    use engine::testing::{TokenEndpoint, test_client};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, WindowOptions};

    use super::*;

    /// The provider database knows example.com and gmail.com, and example.net's mail goes to
    /// example.com's server.
    struct MxNet;

    impl Net for MxNet {
        fn get(&self, url: &str) -> Option<String> {
            if url == format!("{ISPDB}gmail.com") {
                return Some(
                    "<clientConfig version=\"1.1\"><emailProvider id=\"googlemail.com\"><incomingServer \
                     type=\"imap\"><hostname>imap.gmail.com</hostname><port>993</port><socketType>SSL\
                     </socketType><username>%EMAILADDRESS%</username></incomingServer>\
                     </emailProvider></clientConfig>"
                        .to_owned(),
                );
            }
            (url == format!("{ISPDB}example.com")).then(|| {
                "<clientConfig version=\"1.1\"><emailProvider id=\"example.com\"><incomingServer \
                 type=\"imap\"><hostname>imap.example.com</hostname><port>993</port><socketType>SSL\
                 </socketType><username>%EMAILADDRESS%</username></incomingServer><outgoingServer \
                 type=\"smtp\"><hostname>smtp.office365.com</hostname><port>587</port><socketType>\
                 STARTTLS</socketType><username>%EMAILADDRESS%</username></outgoingServer>\
                 </emailProvider></clientConfig>"
                    .to_owned()
            })
        }

        fn mx(&self, domain: &str) -> Option<String> {
            (domain == "example.net").then(|| "mx.example.com".to_owned())
        }
    }

    async fn open_setup(
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, AnyWindowHandle, Entity<AccountSetup>) {
        open_setup_with(cx, None).await
    }

    /// [`open_setup`] in a build whose OAuth client for every provider is `oauth`.
    async fn open_setup_with(
        cx: &mut TestAppContext,
        oauth: Option<Client>,
    ) -> (tempfile::TempDir, AnyWindowHandle, Entity<AccountSetup>) {
        open_screen(cx, oauth, |mail, window, cx| {
            AccountSetup::new(mail, false, window, cx)
        })
        .await
    }

    /// The `setup` screen in a build whose OAuth client for every provider is `oauth`.
    async fn open_screen(
        cx: &mut TestAppContext,
        oauth: Option<Client>,
        setup: impl FnOnce(Entity<Mail>, &mut Window, &mut Context<AccountSetup>) -> AccountSetup + 'static,
    ) -> (tempfile::TempDir, AnyWindowHandle, Entity<AccountSetup>) {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let mut profile = crate::Profile::scratch(directory.path());
        profile.autoconfig = Arc::new(MxNet);
        profile.oauth = Arc::new(move |_| oauth.clone());
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| setup(mail, window, cx))
            })
        });
        let (window, setup) = opening.await.expect("open the setup window");
        (directory, window, setup)
    }

    /// Types `email` and leaves the field, which looks its server up.
    fn enter_address(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        setup: &Entity<AccountSetup>,
        email: &str,
    ) {
        cx.update_window(window, |_, window, cx| {
            setup.update(cx, |setup, cx| {
                setup
                    .email
                    .update(cx, |input, cx| input.set_value(email.to_owned(), window, cx));
                setup
                    .password
                    .update(cx, |input, cx| input.set_value("app password", window, cx));
                setup.look_up(window, cx);
            });
        })
        .unwrap();
    }

    fn wait_for_lookup(cx: &mut TestAppContext, setup: &Entity<AccountSetup>) {
        for _ in 0..500 {
            cx.run_until_parked();
            if !cx.update(|cx| setup.read(cx).looking_up()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the lookup never finished");
    }

    /// Submits the form; whether it went on to connect, the host it holds, and whether the
    /// checkbox for an unchecked server shows.
    fn submit(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        setup: &Entity<AccountSetup>,
    ) -> (bool, String, bool) {
        cx.update_window(window, |_, window, cx| {
            setup.update(cx, |setup, cx| setup.submit(window, cx));
            window.render_frame(cx);
            let setup = setup.read(cx);
            (
                setup.checking(),
                setup.form(cx).host,
                window.try_find("setup-servers-checked").is_some(),
            )
        })
        .unwrap()
    }

    #[gpui_kit::test]
    async fn a_server_guessed_from_dns_is_never_connected_to_unchecked(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_setup(cx).await;
        let guessed = "imap.example.com".to_owned();
        enter_address(cx, window, &setup, "grace@example.net");
        wait_for_lookup(cx, &setup);
        let guessed_unchecked = submit(cx, window, &setup);
        enter_address(cx, window, &setup, "grace@other.org");
        let while_looking_up = submit(cx, window, &setup);
        wait_for_lookup(cx, &setup);
        let nothing_found = submit(cx, window, &setup);
        enter_address(cx, window, &setup, "grace@example.net");
        wait_for_lookup(cx, &setup);
        let guessed_again = submit(cx, window, &setup);
        cx.update_window(window, |_, window, cx| window.click("setup-servers-checked", cx))
            .unwrap();
        let ticked = cx.update(|cx| setup.read(cx).unchecked_servers(cx).is_none());
        assert_eq!(
            (
                guessed_unchecked,
                while_looking_up,
                nothing_found,
                guessed_again,
                ticked
            ),
            (
                (false, guessed.clone(), true),
                (false, String::new(), false),
                (false, String::new(), false),
                (false, guessed, true),
                true
            )
        );
    }

    /// The server the form holds after the lookup for a Gmail address, the provider it signs in
    /// with in the browser, and whether it asks for an app password.
    async fn gmail_form(cx: &mut TestAppContext, oauth: Option<Client>) -> (String, Option<Provider>, bool) {
        let (_directory, window, setup) = open_setup_with(cx, oauth).await;
        enter_address(cx, window, &setup, "ada@gmail.com");
        wait_for_lookup(cx, &setup);
        type_in(cx, window, &setup, |setup| &setup.password, "");
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let form = setup.read(cx).form(cx);
            let validated = form.validate().map(|account| account.oauth);
            (
                form.host,
                validated.ok().flatten(),
                window.try_find("setup-password").is_some(),
            )
        })
        .unwrap()
    }

    #[gpui_kit::test]
    async fn a_gmail_oauth_server_offers_browser_sign_in_instead_of_a_password(cx: &mut TestAppContext) {
        let endpoint = TokenEndpoint::start(Vec::new());
        let form = gmail_form(cx, Some(test_client(&endpoint))).await;
        assert_eq!(form, ("imap.gmail.com".to_owned(), Some(Provider::Google), false));
    }

    #[gpui_kit::test]
    async fn a_gmail_server_asks_for_an_app_password_without_an_oauth_client(cx: &mut TestAppContext) {
        let form = gmail_form(cx, None).await;
        assert_eq!(form, ("imap.gmail.com".to_owned(), None, true));
    }

    #[gpui_kit::test]
    async fn an_oauth_sign_in_opens_the_system_browser_and_waits_for_it(cx: &mut TestAppContext) {
        let endpoint = TokenEndpoint::start(Vec::new());
        let (_directory, window, setup) = open_setup_with(cx, Some(test_client(&endpoint))).await;
        enter_address(cx, window, &setup, "ada@gmail.com");
        wait_for_lookup(cx, &setup);
        let (checking, _, _) = submit(cx, window, &setup);
        let waiting = cx.update(|cx| setup.read(cx).signing_in);
        let url = cx.opened_url().unwrap_or_default();
        let page = engine::testing::redirect_back(&url, "error=access_denied");
        for _ in 0..500 {
            cx.run_until_parked();
            if !cx.update(|cx| setup.read(cx).checking()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let error = cx.update(|cx| setup.read(cx).error.clone());
        assert_eq!(
            (
                checking,
                waiting,
                url.starts_with("https://login.invalid/authorize?"),
                url.contains("code_challenge_method=S256") && url.contains("login_hint=ada%40gmail.com"),
                page.contains("The sign-in was cancelled."),
                error
            ),
            (
                true,
                Some(Provider::Google),
                true,
                true,
                true,
                Some("The sign-in with Google stopped: the sign-in was declined in the browser.".into())
            )
        );
    }

    #[gpui_kit::test]
    async fn cancelling_the_oauth_wait_on_first_run_frees_the_port(cx: &mut TestAppContext) {
        let endpoint = TokenEndpoint::start(Vec::new());
        let (_directory, window, setup) = open_setup_with(cx, Some(test_client(&endpoint))).await;
        enter_address(cx, window, &setup, "ada@gmail.com");
        wait_for_lookup(cx, &setup);
        submit(cx, window, &setup);
        let url = cx.opened_url().unwrap_or_default();
        let port: u16 = url
            .split("127.0.0.1%3A")
            .nth(1)
            .and_then(|rest| rest.split("%2F").next())
            .and_then(|port| port.parse().ok())
            .expect("the redirect names a loopback port");
        let offered = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("setup-cancel").is_some()
            })
            .unwrap();
        let held = std::net::TcpListener::bind(("127.0.0.1", port)).is_err();
        cx.update(|cx| setup.update(cx, AccountSetup::cancel));
        let mut freed = false;
        for _ in 0..500 {
            cx.run_until_parked();
            freed = std::net::TcpListener::bind(("127.0.0.1", port)).is_ok();
            if freed {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let (checking, waiting, error) = cx.update(|cx| {
            (
                setup.read(cx).checking(),
                setup.read(cx).signing_in,
                setup.read(cx).error.clone(),
            )
        });
        assert_eq!(
            (offered, held, freed, checking, waiting, error),
            (true, true, true, false, None, None)
        );
    }

    #[gpui_kit::test]
    async fn editing_only_the_username_keeps_a_guessed_server_unchecked(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_setup(cx).await;
        enter_address(cx, window, &setup, "grace@example.net");
        wait_for_lookup(cx, &setup);
        cx.update_window(window, |_, window, cx| {
            setup.update(cx, |setup, cx| {
                setup
                    .username
                    .update(cx, |input, cx| input.set_value("grace.h", window, cx));
            });
        })
        .unwrap();
        let (connected, host, checkbox) = submit(cx, window, &setup);
        assert_eq!(
            (connected, host, checkbox),
            (false, "imap.example.com".to_owned(), true)
        );
    }

    #[gpui_kit::test]
    async fn an_untrusted_smtp_server_on_another_domain_is_never_saved_unconfirmed(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_setup(cx).await;
        let confirmation =
            |cx: &mut TestAppContext| cx.update(|cx| setup.read(cx).confirmation(cx).map(String::from));
        let refused = |cx: &mut TestAppContext| {
            let (connected, ..) = submit(cx, window, &setup);
            let error = cx.update(|cx| setup.read(cx).error().map(ToString::to_string));
            (connected, error)
        };
        let tick = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.click("setup-servers-checked", cx);
            })
            .unwrap();
        };
        enter_address(cx, window, &setup, "grace@example.net");
        wait_for_lookup(cx, &setup);
        let shown = confirmation(cx);
        let unticked = refused(cx);
        type_in(cx, window, &setup, |setup| &setup.smtp_host, "smtp.example.net");
        let imap_only = confirmation(cx);
        tick(cx);
        let imap_ticked = cx.update(|cx| setup.read(cx).unchecked_servers(cx).is_some());
        type_in(cx, window, &setup, |setup| &setup.smtp_host, "smtp.office365.com");
        let smtp_back = refused(cx);
        tick(cx);
        let both_ticked = cx.update(|cx| setup.read(cx).unchecked_servers(cx).is_some());
        let both = "I checked imap.example.com and smtp.office365.com";
        let refusal = format!("Check the servers, then tick \u{201c}{both}\u{201d}.");
        assert_eq!(
            (shown, unticked, imap_only, imap_ticked, smtp_back, both_ticked),
            (
                Some(both.to_owned()),
                (false, Some(refusal.clone())),
                Some("I checked imap.example.com".to_owned()),
                false,
                (false, Some(refusal)),
                false
            )
        );
    }

    #[gpui_kit::test]
    async fn the_server_lookup_fills_the_smtp_fields(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_setup(cx).await;
        enter_address(cx, window, &setup, "grace@example.com");
        wait_for_lookup(cx, &setup);
        let shown = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                ["setup-smtp-host", "setup-smtp-port", "setup-smtp-username"]
                    .map(|id| window.try_find(id).is_some())
            })
            .unwrap();
        let form = cx.update(|cx| setup.read(cx).form(cx));
        assert_eq!(
            (
                shown,
                form.smtp_host.as_str(),
                form.smtp_port.as_str(),
                form.smtp_starttls,
                form.smtp_username.as_str()
            ),
            ([true; 3], "smtp.office365.com", "587", true, "")
        );
    }

    #[gpui_kit::test]
    async fn the_edit_form_shows_the_saved_smtp_server(cx: &mut TestAppContext) {
        let account = Account {
            id: AccountId(3),
            name: None,
            protocol: engine::Protocol::Imap,
            host: "imap.example.org".into(),
            port: 993,
            tls: TlsMode::Implicit,
            username: "ada".into(),
            smtp: SmtpServer {
                host: "out.example.net".into(),
                port: 587,
                tls: TlsMode::StartTls,
                username: "ada@example.org".into(),
            },
            oauth: None,
            identities: engine::Identities::new(engine::Identity {
                name: None,
                email: "ada@example.org".into(),
                reply_to: None,
                signature: String::new(),
            }),
        };
        let saved = account.clone();
        let (_directory, _window, setup) = open_screen(cx, None, move |mail, window, cx| {
            AccountSetup::edit(mail, &saved, window, cx)
        })
        .await;
        let smtp = cx.update(|cx| setup.read(cx).form(cx).validate().unwrap().smtp);
        assert_eq!(smtp, Some(account.smtp));
    }

    #[gpui_kit::test]
    async fn the_smtp_fields_go_with_the_account(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_setup(cx).await;
        let smtp = |cx: &mut TestAppContext| {
            cx.update(|cx| setup.read(cx).form(cx).validate().unwrap().smtp)
                .map(|smtp| (smtp.host, smtp.port, smtp.tls, smtp.username))
        };
        enter_address(cx, window, &setup, "grace@example.com");
        wait_for_lookup(cx, &setup);
        let found = smtp(cx);
        type_in(cx, window, &setup, |setup| &setup.username, "grace.h");
        let other_login = smtp(cx);
        type_in(cx, window, &setup, |setup| &setup.smtp_host, "smtp.example.org");
        type_in(cx, window, &setup, |setup| &setup.smtp_port, "465");
        type_in(cx, window, &setup, |setup| &setup.smtp_username, "grace.smtp");
        let typed = smtp(cx);
        type_in(cx, window, &setup, |setup| &setup.smtp_host, "");
        let emptied = smtp(cx);
        let office365 = |username: &str| {
            Some((
                "smtp.office365.com".to_owned(),
                587,
                TlsMode::StartTls,
                username.to_owned(),
            ))
        };
        assert_eq!(
            (found, other_login, typed, emptied),
            (
                office365("grace@example.com"),
                office365("grace.h"),
                Some((
                    "smtp.example.org".to_owned(),
                    465,
                    TlsMode::StartTls,
                    "grace.smtp".to_owned()
                )),
                None
            )
        );
    }

    /// Sets the input `field` picks to `value`.
    fn type_in(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        setup: &Entity<AccountSetup>,
        field: fn(&AccountSetup) -> &Entity<InputState>,
        value: &str,
    ) {
        cx.update_window(window, |_, window, cx| {
            let input = field(setup.read(cx)).clone();
            input.update(cx, |input, cx| input.set_value(value.to_owned(), window, cx));
        })
        .unwrap();
    }

    fn alice() -> AccountForm {
        AccountForm {
            email: " alice@example.org ".into(),
            password: "app password".into(),
            host: "imap.example.org".into(),
            port: "993".into(),
            starttls: false,
            username: String::new(),
            editing: false,
            smtp_host: String::new(),
            smtp_port: SMTPS_PORT.into(),
            smtp_starttls: false,
            smtp_username: String::new(),
            oauth: None,
        }
    }

    #[test]
    fn an_edited_account_may_leave_the_password_empty() {
        let form = AccountForm {
            password: String::new(),
            editing: true,
            ..alice()
        };
        assert_eq!(form.validate().map(|account| account.password), Ok(String::new()));
    }

    #[test]
    fn the_username_defaults_to_the_email_address_and_the_smtp_server_is_kept() {
        let form = AccountForm {
            smtp_host: " smtp.example.net ".into(),
            ..alice()
        };
        let smtp = SmtpServer::named_like("imap.example.net", "alice@example.org");
        assert_eq!(
            form.validate(),
            Ok(NewAccount {
                email: "alice@example.org".into(),
                password: "app password".into(),
                host: "imap.example.org".into(),
                port: 993,
                username: "alice@example.org".into(),
                smtp: Some(smtp),
                oauth: None,
            })
        );
    }

    #[test]
    fn an_smtp_port_must_be_a_number() {
        let form = AccountForm {
            smtp_host: "smtp.example.org".into(),
            smtp_port: "smtps".into(),
            ..alice()
        };
        assert_eq!(
            form.validate(),
            Err("The SMTP port is a number, usually 465.".into())
        );
    }

    #[test]
    fn a_port_must_be_a_number() {
        let form = AccountForm {
            port: "imaps".into(),
            ..alice()
        };
        assert_eq!(form.validate(), Err("The port is a number, usually 993.".into()));
    }

    #[test]
    fn an_address_needs_an_at_sign() {
        let form = AccountForm {
            email: "alice".into(),
            ..alice()
        };
        assert!(
            form.validate()
                .unwrap_err()
                .starts_with("Enter your email address")
        );
    }

    #[test]
    fn a_password_is_required() {
        let form = AccountForm {
            password: String::new(),
            ..alice()
        };
        assert_eq!(form.validate(), Err("Enter the app password.".into()));
    }

    #[test]
    fn starttls_is_refused_with_what_to_do_instead() {
        let form = AccountForm {
            starttls: true,
            port: "143".into(),
            ..alice()
        };
        assert_eq!(
            form.validate(),
            Err("STARTTLS isn't supported yet. Use the server's TLS port, usually 993.".into())
        );
    }
}
