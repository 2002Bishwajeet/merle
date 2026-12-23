//! The account setup form: the address and app password, then one line with the servers
//! autoconfig found (`engine::autoconfig`), whose Edit reveals the IMAP and SMTP fields. On the
//! first launch the same form is split into two of docs/DESIGN.md's "Onboarding" steps, the
//! address and then the sign-in, inside the onboarding's step shell. The login is checked against
//! the server before the account is saved, with its password in the keyring (SPEC §3.1). A Gmail or Microsoft 365 server signs in with
//! OAuth in the system browser instead, where the build has the provider's client, and the
//! keyring keeps the refresh token. The same form edits an account, in a dialog.

use engine::autoconfig::{Found, Source};
use engine::{Account, AccountId, Provider, SmtpServer, TlsMode};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::form::{field, v_form};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};

use crate::components::{muted_line, step_button, step_heading};
use crate::mail::{AccountError, AccountField, Mail, NewAccount};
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
    /// Empty for one named like the IMAP server.
    pub smtp_host: String,
    pub smtp_port: String,
    pub smtp_starttls: bool,
    /// Empty for the IMAP username.
    pub smtp_username: String,
    /// Editing a saved account, whose saved password an empty one keeps.
    pub editing: bool,
    /// The provider to sign in with in the browser instead of a password.
    pub oauth: Option<Provider>,
}

impl AccountForm {
    pub fn validate(&self) -> Result<NewAccount, AccountError> {
        let email = self.email.trim();
        let host = self.host.trim();
        let error = |field, message: &str| Err(AccountError::new(field, message));
        if !email.contains('@') {
            return Err(AccountError::new(
                AccountField::Email,
                "Enter your email address, like ada@example.org.",
            ));
        }
        if self.password.is_empty() && !self.editing && self.oauth.is_none() {
            return Err(AccountError::new(
                AccountField::Password,
                "Enter the app password.",
            ));
        }
        if host.is_empty() {
            return error(
                AccountField::ImapHost,
                "Enter the IMAP server, like imap.example.org.",
            );
        }
        let Some(port) = parse_port(&self.port) else {
            return error(AccountField::ImapPort, "The IMAP port is a number, usually 993.");
        };
        if self.starttls {
            return error(
                AccountField::ImapSecurity,
                "STARTTLS isn't supported for IMAP yet. Use the server's TLS port, usually 993.",
            );
        }
        let username = Some(self.username.trim())
            .filter(|name| !name.is_empty())
            .unwrap_or(email);
        let smtp = match self.smtp_host.trim() {
            "" => None,
            smtp_host => {
                let Some(smtp_port) = parse_port(&self.smtp_port) else {
                    return error(AccountField::SmtpPort, "The SMTP port is a number, usually 465.");
                };
                Some(SmtpServer {
                    host: smtp_host.to_owned(),
                    port: smtp_port,
                    tls: if self.smtp_starttls {
                        TlsMode::StartTls
                    } else {
                        TlsMode::Implicit
                    },
                    username: Some(self.smtp_username.trim())
                        .filter(|name| !name.is_empty())
                        .unwrap_or(username)
                        .to_owned(),
                })
            }
        };
        Ok(NewAccount {
            email: email.to_owned(),
            password: self.password.clone(),
            host: host.to_owned(),
            port,
            username: username.to_owned(),
            smtp,
            oauth: self.oauth,
        })
    }
}

fn parse_port(typed: &str) -> Option<u16> {
    typed.trim().parse::<u16>().ok().filter(|port| *port > 0)
}

/// "993 TLS": a port and how it is secured, as the found line says them.
fn security(port: u16, starttls: bool) -> String {
    format!("{port} {}", if starttls { "STARTTLS" } else { "TLS" })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupEvent {
    Added,
    Cancelled,
}

/// The first launch's two steps of the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupStage {
    /// "What's your email address?", whose Continue looks the server up.
    Address,
    /// The app password, or the provider's own sign-in page.
    SignIn,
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
    /// Shown inside a dialog, which carries the title.
    in_dialog: bool,
    /// The IMAP and SMTP fields are shown.
    servers_shown: bool,
    error: Option<AccountError>,
    details_shown: bool,
    checking: Option<Task<()>>,
    /// The provider whose sign-in page is open in the browser, until it comes back.
    signing_in: Option<Provider>,
    /// The address last looked up, and the server found for it.
    looked_up: Option<(String, Option<Found>)>,
    looking_up: Option<Task<()>>,
    /// The server fields as the latest lookup filled them, to tell whether the user changed
    /// them. The next lookup empties them, so they never outlive the answer they came from.
    filled: Option<Servers>,
    /// The hosts found over plain HTTP or by DNS that the user ticked they trust.
    checked_hosts: Vec<String>,
    /// The first launch's step, or `None` for the whole form at once.
    stage: Option<SetupStage>,
    /// Continue was pressed while the lookup ran: the sign-in follows its answer.
    advancing: bool,
    /// The first launch's primary button, focused where there is no field to type in.
    commit: FocusHandle,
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
        match (self.stage, self.oauth(cx)) {
            (Some(SetupStage::SignIn), Some(_)) => self.commit.clone(),
            (Some(SetupStage::SignIn), None) => self.password.read(cx).focus_handle(cx),
            _ => self.email.read(cx).focus_handle(cx),
        }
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
            in_dialog: false,
            servers_shown: false,
            error: None,
            details_shown: false,
            checking: None,
            signing_in: None,
            looked_up: None,
            looking_up: None,
            filled: None,
            checked_hosts: Vec::new(),
            stage: None,
            advancing: false,
            commit: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        }
    }

    /// The first launch's form, one step at a time, starting at the address.
    pub fn first_run(mail: Entity<Mail>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut setup = Self::new(mail, false, window, cx);
        setup.stage = Some(SetupStage::Address);
        setup
    }

    pub fn stage(&self) -> Option<SetupStage> {
        self.stage
    }

    /// From the sign-in back to the address, giving up a browser sign-in that waits. A password
    /// being checked is not abandoned halfway.
    pub fn back_to_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.signing_in.is_some() {
            self.cancel(cx);
        }
        if self.checking.is_some() {
            return;
        }
        self.stage = Some(SetupStage::Address);
        self.error = None;
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// The address step's Continue: looks the server up and goes on to the sign-in once it
    /// answers.
    fn continue_to_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.email.read(cx).value().contains('@') {
            return self.fail(
                AccountError::new(
                    AccountField::Email,
                    "Enter your email address, like ada@example.org.",
                ),
                cx,
            );
        }
        self.error = None;
        self.look_up(window, cx);
        if self.looking_up.is_some() {
            self.advancing = true;
            cx.notify();
        } else {
            self.enter_sign_in(window, cx);
        }
    }

    /// Leaves the address step to the user again: the lookup's answer fills the servers, and the
    /// next Continue goes on.
    pub fn stop_advancing(&mut self) {
        self.advancing = false;
    }

    fn enter_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.advancing = false;
        self.stage = Some(SetupStage::SignIn);
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// The form for changing `account`, filled in with it; an empty password keeps the saved
    /// password of an account that signs in with one.
    pub fn edit(mail: Entity<Mail>, account: &Account, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut setup = Self::new(mail, true, window, cx);
        setup.editing = Some(account.id);
        setup.servers_shown = true;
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

    /// Shown in a dialog, which carries the title.
    pub fn in_dialog(mut self) -> Self {
        self.in_dialog = true;
        self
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
            smtp_host: value(&self.smtp_host),
            smtp_port: value(&self.smtp_port),
            smtp_starttls: self.smtp_starttls,
            smtp_username: value(&self.smtp_username),
            editing: self.editing.is_some(),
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

    /// Whether the IMAP and SMTP fields show.
    pub fn servers_shown(&self) -> bool {
        self.servers_shown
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

    /// The server found over plain HTTP or by DNS, while the form holds any of its hosts.
    fn untrusted(&self, cx: &App) -> Option<&Found> {
        let (_, found) = self.looked_up.as_ref()?;
        found
            .as_ref()
            .filter(|found| !found.trusted() && !self.found_hosts_in_form(cx).is_empty())
    }

    /// The hosts found over plain HTTP or by DNS that the form still holds, which the user must
    /// trust before connecting.
    fn untrusted_hosts(&self, cx: &App) -> Vec<String> {
        let mut hosts = match self.untrusted(cx) {
            Some(_) => self.found_hosts_in_form(cx),
            None => Vec::new(),
        };
        hosts.dedup();
        hosts
    }

    /// The untrusted hosts the form holds that the user hasn't ticked they trust.
    fn unchecked_servers(&self, cx: &App) -> Option<Vec<String>> {
        let unchecked: Vec<String> = self
            .untrusted_hosts(cx)
            .into_iter()
            .filter(|host| !self.checked_hosts.contains(host))
            .collect();
        (!unchecked.is_empty()).then_some(unchecked)
    }

    /// The checkbox trusting the untrusted hosts in the form, naming each of them.
    fn confirmation(&self, cx: &App) -> Option<SharedString> {
        let hosts = self.untrusted_hosts(cx);
        (!hosts.is_empty()).then(|| format!("I trust {}", hosts.join(" and ")).into())
    }

    fn look_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.email.read(cx).value().trim().to_owned();
        let asked = self.looked_up.as_ref().map(|(asked, _)| asked);
        if self.editing.is_some() || !email.contains('@') || asked == Some(&email) {
            return;
        }
        if asked.is_some() {
            self.forget_sign_in(window, cx);
        }
        if !self.untouched(cx) {
            return;
        }
        if self.stage.is_some() {
            self.servers_shown = false;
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

    /// Drops what was filled in, typed and trusted for another address, so none of it reaches this
    /// one's provider.
    fn forget_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_servers(Servers::empty(), window, cx);
        self.filled = None;
        self.checked_hosts.clear();
        self.password
            .update(cx, |password, cx| password.set_value("", window, cx));
    }

    fn found(&mut self, found: Option<Found>, window: &mut Window, cx: &mut Context<Self>) {
        self.fill(found, window, cx);
        if self.advancing && self.stage == Some(SetupStage::Address) {
            self.enter_sign_in(window, cx);
        }
    }

    fn fill(&mut self, found: Option<Found>, window: &mut Window, cx: &mut Context<Self>) {
        self.looking_up = None;
        cx.notify();
        let Some((email, answer)) = self.looked_up.as_mut() else {
            return;
        };
        *answer = found.clone();
        let email = email.clone();
        let Some(found) = found.filter(|_| self.untouched(cx)) else {
            self.servers_shown = true;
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

    /// The line under the password about the lookup: "Found settings for example.com · IMAP 993
    /// TLS · SMTP 465 TLS".
    pub fn lookup_line(&self, cx: &App) -> Option<SharedString> {
        if self.looking_up.is_some() {
            return Some("Looking up the server…".into());
        }
        let (email, found) = self.looked_up.as_ref()?;
        let domain = email.rsplit('@').next().unwrap_or_default();
        let Some(found) = found else {
            return Some(
                format!("No settings found for {domain}. Enter the servers from your provider.").into(),
            );
        };
        if self.found_hosts_in_form(cx).is_empty() {
            return None;
        }
        let smtp = &found.smtp;
        Some(
            format!(
                "Found settings for {domain} · IMAP {} · SMTP {}",
                security(found.port, found.starttls),
                security(smtp.port, smtp.tls == TlsMode::StartTls)
            )
            .into(),
        )
    }

    /// Why the found server can't be trusted, as the notice under the server line says it.
    fn untrusted_notice(&self, found: &Found) -> String {
        let domain = self
            .looked_up
            .as_ref()
            .and_then(|(email, _)| email.rsplit('@').next())
            .unwrap_or_default();
        match &found.source {
            Source::Mx(exchanger) => format!(
                "Guessed from {domain}'s mail server, {exchanger}. Someone on the network could have \
                 changed it, so check it with your provider."
            ),
            _ => format!(
                "{domain} sent these settings over an unencrypted connection. Someone on the network \
                 could have changed them, so check them with your provider."
            ),
        }
    }

    /// Why the account can't be added, under the field it concerns.
    pub fn error(&self) -> Option<&AccountError> {
        self.error.as_ref()
    }

    /// Whether the screen offers a way back; the first account can't be skipped.
    pub fn cancellable(&self) -> bool {
        self.cancellable
    }

    pub fn checking(&self) -> bool {
        self.checking.is_some()
    }

    /// Whether the provider's sign-in page is open in the browser, waiting for it.
    pub fn signing_in(&self) -> bool {
        self.signing_in.is_some()
    }

    fn fail(&mut self, error: AccountError, cx: &mut Context<Self>) {
        if !matches!(
            error.field,
            AccountField::Email | AccountField::Password | AccountField::Trust | AccountField::Form
        ) {
            self.servers_shown = true;
        }
        self.error = Some(error);
        self.details_shown = false;
        cx.notify();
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

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.checking.is_some() {
            return;
        }
        if self.stage == Some(SetupStage::Address) {
            return self.continue_to_sign_in(window, cx);
        }
        self.look_up(window, cx);
        if self.looking_up.is_some() {
            self.error = None;
            cx.notify();
            return;
        }
        if let Some(confirmation) = self
            .confirmation(cx)
            .filter(|_| self.unchecked_servers(cx).is_some())
        {
            let message = format!("Check the servers, then tick \u{201c}{confirmation}\u{201d}.");
            self.error = Some(AccountError::new(AccountField::Trust, message));
            cx.notify();
            return;
        }
        let account = match self.form(cx).validate() {
            Ok(account) => account,
            Err(error) => return self.fail(error, cx),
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
                Err(error) => Err(error.into()),
            };
            this.update(cx, |this, cx| {
                this.checking = None;
                this.signing_in = None;
                match added {
                    Ok(()) => cx.emit(SetupEvent::Added),
                    Err(error) => this.fail(error, cx),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The error under `field`, with what the OS said behind "Details".
    fn error_under(&self, field: AccountField, cx: &Context<Self>) -> Option<AnyElement> {
        let error = self.error.as_ref().filter(|error| error.field == field)?;
        let theme = cx.theme();
        let id = match field {
            AccountField::Email => "setup-error-email",
            AccountField::Password => "setup-error-password",
            AccountField::ImapHost => "setup-error-imap-host",
            AccountField::ImapPort => "setup-error-imap-port",
            AccountField::ImapSecurity => "setup-error-imap-security",
            AccountField::SmtpPort => "setup-error-smtp-port",
            AccountField::Trust => "setup-error-trust",
            AccountField::Form => "setup-error",
        };
        Some(
            v_flex()
                .id(id)
                .test_support()
                .gap(theme.spacing_tokens().xs)
                .text_role(TextRole::Chrome)
                .child(
                    h_flex()
                        .gap(theme.spacing_tokens().sm)
                        .flex_wrap()
                        .child(
                            div()
                                .max_w_full()
                                .text_color(theme.danger)
                                .child(error.message.clone()),
                        )
                        .when(error.detail.is_some(), |line| {
                            line.child(
                                Button::new("setup-error-details")
                                    .link()
                                    .label(if self.details_shown {
                                        "Hide details"
                                    } else {
                                        "Details"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.details_shown = !this.details_shown;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .when_some(
                    error.detail.clone().filter(|_| self.details_shown),
                    |error, detail| {
                        error.child(
                            div()
                                .id("setup-error-detail")
                                .test_support()
                                .text_role(TextRole::Chrome)
                                .font_family(theme.mono_font_family.clone())
                                .text_color(theme.muted_foreground)
                                .child(detail),
                        )
                    },
                )
                .into_any_element(),
        )
    }

    fn server_fields(&self, protocol: &'static str, cx: &Context<Self>) -> impl IntoElement {
        let checking = self.checking.is_some();
        let smtp = protocol == "SMTP";
        let (host, port, username, starttls) = match smtp {
            true => (
                &self.smtp_host,
                &self.smtp_port,
                &self.smtp_username,
                self.smtp_starttls,
            ),
            false => (&self.host, &self.port, &self.username, self.starttls),
        };
        let ids = match smtp {
            true => [
                "setup-smtp-host",
                "setup-smtp-port",
                "setup-smtp-security",
                "setup-smtp-username",
            ],
            false => ["setup-host", "setup-port", "setup-security", "setup-username"],
        };
        let [host_id, port_id, security_id, username_id] = ids;
        let errors = match smtp {
            true => [None, Some(AccountField::SmtpPort), None],
            false => [
                Some(AccountField::ImapHost),
                Some(AccountField::ImapPort),
                Some(AccountField::ImapSecurity),
            ],
        };
        let [host_error, port_error, security_error] =
            errors.map(|field| field.and_then(|field| self.error_under(field, cx)));
        // The first launch sets them two to a row, so both servers and the password fit the step.
        let compact = self.stage.is_some();
        let span = |columns: u16| if compact { columns } else { 1 };
        v_form()
            .columns(if compact { 5 } else { 1 })
            .child(
                field()
                    .col_span(span(3))
                    .label(format!("{protocol} server"))
                    .child(named(host_id, input(host, checking)))
                    .children(host_error),
            )
            .child(
                field()
                    .col_span(span(2))
                    .label("Port")
                    .child(named(port_id, input(port, checking)))
                    .children(port_error),
            )
            .child(
                field()
                    .col_span(span(2))
                    .label("Security")
                    .child(
                        div().id(security_id).test_support().child(
                            ButtonGroup::new(SharedString::from(format!("{security_id}-group")))
                                .outline()
                                .disabled(checking)
                                .child(
                                    Button::new(SharedString::from(format!("{security_id}-tls")))
                                        .h(theme::form_control_height())
                                        .label("TLS")
                                        .selected(!starttls),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("{security_id}-starttls")))
                                        .h(theme::form_control_height())
                                        .label("STARTTLS")
                                        .selected(starttls),
                                )
                                .on_click(cx.listener(move |this, picked: &Vec<usize>, _, cx| {
                                    let starttls = picked.first() == Some(&1);
                                    match smtp {
                                        true => this.smtp_starttls = starttls,
                                        false => this.starttls = starttls,
                                    }
                                    cx.notify();
                                })),
                        ),
                    )
                    .children(security_error),
            )
            .child(
                field()
                    .col_span(span(3))
                    .label("Username")
                    .child(named(username_id, input(username, checking))),
            )
    }
}

impl AccountSetup {
    /// Back (Cancel while the browser sign-in waits) and Sign in, or Cancel and Save, under the form
    /// or in its dialog's footer.
    pub(crate) fn buttons(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let checking = self.checking.is_some();
        let waiting_for_browser = self.signing_in.is_some();
        let (commit, back) = match (self.editing.is_some(), waiting_for_browser) {
            (true, _) => ("Save", "Cancel"),
            (false, true) => ("Sign in", "Cancel"),
            (false, false) => ("Sign in", "Back"),
        };
        let commit: SharedString = match (self.signing_in, self.oauth(cx)) {
            (Some(provider), _) => format!("Waiting for {}…", provider.name()).into(),
            (None, Some(provider)) => format!("Sign in with {}", provider.name()).into(),
            (None, None) => commit.into(),
        };
        h_flex()
            .justify_end()
            .gap(cx.theme().spacing_tokens().sm)
            .when(self.cancellable || waiting_for_browser, |buttons| {
                buttons.child(
                    div().id("setup-cancel").test_support().child(
                        Button::new("cancel-setup")
                            .ghost()
                            .large()
                            .h(theme::form_control_height())
                            .label(back)
                            .disabled(checking && !waiting_for_browser)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    ),
                )
            })
            .child(
                Button::new("add-account")
                    .primary()
                    .large()
                    .h(theme::form_control_height())
                    .label(commit)
                    .loading(checking)
                    .disabled(checking)
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
            )
    }
}

impl AccountSetup {
    /// Why the found server can't be trusted, with the checkbox trusting it.
    fn untrusted_notice_block(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (notice, confirmation) = self
            .untrusted(cx)
            .map(|found| self.untrusted_notice(found))
            .zip(self.confirmation(cx))?;
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        Some(
            v_flex()
                .id("setup-untrusted")
                .test_support()
                .gap(space.sm)
                .p(space.md)
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .text_role(TextRole::Chrome)
                .child(notice)
                .child(
                    Checkbox::new("setup-servers-checked")
                        .label(confirmation)
                        .checked(self.unchecked_servers(cx).is_none())
                        .disabled(self.checking.is_some())
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.checked_hosts = if *checked {
                                this.untrusted_hosts(cx)
                            } else {
                                Vec::new()
                            };
                            this.error = None;
                            cx.notify();
                        })),
                )
                .children(self.error_under(AccountField::Trust, cx))
                .into_any_element(),
        )
    }

    /// The email address's domain, as the sign-in step names it.
    fn domain(&self, cx: &App) -> String {
        let email = self.email.read(cx).value();
        email.trim().rsplit('@').next().unwrap_or_default().to_owned()
    }

    /// "What's your email address?": the address alone, whose Continue looks its server up.
    fn address_step(&self, cx: &Context<Self>) -> AnyElement {
        let space = cx.theme().spacing_tokens();
        v_flex()
            .id("setup-address")
            .test_support()
            .w_full()
            .gap(space.xl)
            .child(step_heading(
                "What's your email address?",
                Some("Merle looks up your provider's settings, so you won't need server names.".into()),
                cx,
            ))
            .child(
                v_form().child(
                    field()
                        .label("Email address")
                        .child(named("setup-email", step_input(&self.email, self.advancing)))
                        .children(self.error_under(AccountField::Email, cx)),
                ),
            )
            .child(
                v_flex()
                    .items_start()
                    .gap(space.md)
                    .child(
                        step_button("setup-continue", "Continue")
                            .track_focus(&self.commit)
                            .loading(self.advancing)
                            .disabled(self.advancing)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    )
                    .child(muted_line(self.sign_in_note(cx), cx)),
            )
            .into_any_element()
    }

    /// How the next step signs in, naming only the providers this build has an OAuth client for.
    fn sign_in_note(&self, cx: &App) -> &'static str {
        let mail = self.mail.read(cx);
        match (
            mail.signs_in_with(Provider::Google),
            mail.signs_in_with(Provider::Microsoft),
        ) {
            (true, true) => "Gmail and Outlook open their own sign-in page. Others use an app password.",
            (true, false) => "Gmail opens its own sign-in page. Others use an app password.",
            (false, true) => "Outlook opens its own sign-in page. Others use an app password.",
            (false, false) => "You sign in with an app password from your provider.",
        }
    }

    /// The servers autoconfig found, in one card whose Change reveals their fields.
    fn found_card(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let servers = self.servers(cx);
        let smtp_host = match servers.smtp_host.as_str() {
            "" => servers.host.clone(),
            host => host.to_owned(),
        };
        let line = |host: &str, port: &str, starttls: bool| {
            let port = port
                .parse()
                .map_or_else(|_| port.to_owned(), |port| security(port, starttls));
            muted_line(format!("{host} · {port}"), cx).tabular_figures()
        };
        let (icon, colour) = match self.untrusted(cx) {
            Some(_) => (IconName::TriangleAlert, theme.muted_foreground),
            None => (IconName::CircleCheck, theme.success),
        };
        h_flex()
            .id("setup-found")
            .test_support()
            .items_start()
            .gap(space.md)
            .p(space.lg)
            .rounded(theme.radius_lg)
            .bg(theme.muted)
            .child(Icon::new(icon).text_color(colour).mt(space.xxs))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space.xxs)
                    .child(
                        div()
                            .text_role(TextRole::List)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Found your servers"),
                    )
                    .child(line(&servers.host, &servers.port, servers.starttls))
                    .child(line(&smtp_host, &servers.smtp_port, servers.smtp_starttls)),
            )
            .child(
                Button::new("setup-edit-servers")
                    .ghost()
                    .self_center()
                    .label("Change")
                    .disabled(self.checking.is_some())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.servers_shown = true;
                        cx.notify();
                    })),
            )
    }

    /// The sign-in step's servers: the card of those found, or their fields once Change is pressed,
    /// a server fails or nothing was found.
    fn step_servers(&self, cx: &Context<Self>) -> AnyElement {
        if !self.servers_shown && !self.found_hosts_in_form(cx).is_empty() {
            return self.found_card(cx).into_any_element();
        }
        let nothing_found = matches!(&self.looked_up, Some((_, None))) && self.looking_up.is_none();
        v_flex()
            .gap(cx.theme().spacing_tokens().md)
            .when(nothing_found, |servers| {
                servers.children(
                    self.lookup_line(cx)
                        .map(|line| muted_line(line, cx).id("setup-lookup").test_support()),
                )
            })
            .child(self.server_fields("IMAP", cx))
            .child(self.server_fields("SMTP", cx))
            .into_any_element()
    }

    /// "Sign in to example.com" with the app password, or "Sign in with Google" in the browser.
    fn sign_in_step(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let checking = self.checking.is_some();
        let step = v_flex().id("setup-sign-in").test_support().w_full().gap(space.xl);
        if let Some(provider) = self.oauth(cx) {
            let name = provider.name();
            let email = self.email.read(cx).value().trim().to_owned();
            let label: SharedString = match self.signing_in {
                Some(_) => format!("Waiting for {name}…").into(),
                None => format!("Continue to {name}").into(),
            };
            return step
                .child(step_heading(
                    format!("Sign in with {name}"),
                    Some(
                        format!(
                            "{email} signs in on {name}'s own page, in your browser. Your password never passes through Merle."
                        )
                        .into(),
                    ),
                    cx,
                ))
                .when(self.servers_shown || self.untrusted(cx).is_some(), |step| {
                    step.child(self.step_servers(cx))
                })
                .children(self.untrusted_notice_block(cx))
                .children(self.error_under(AccountField::Form, cx))
                .child(
                    v_flex()
                        .items_start()
                        .gap(space.md)
                        .child(
                            step_button("add-account", label)
                            .track_focus(&self.commit)
                                .disabled(checking)
                                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                        )
                        .child(muted_line(
                            format!(
                                "Merle asks only for mail access. You can revoke it in your {name} account."
                            ),
                            cx,
                        )),
                )
                .into_any_element();
        }
        let keychain = if cfg!(target_os = "macos") {
            "macOS Keychain"
        } else {
            "system keychain"
        };
        let host = self.servers(cx).host;
        step.child(step_heading(format!("Sign in to {}", self.domain(cx)), None, cx))
            .child(self.step_servers(cx))
            .children(self.untrusted_notice_block(cx))
            .child(
                v_form().child(
                    field()
                        .label("App password")
                        .child(named(
                            "setup-password",
                            step_input(&self.password, checking).mask_toggle(),
                        ))
                        .children(self.error_under(AccountField::Password, cx))
                        .description(format!(
                            "Make one in your provider's security settings. Merle keeps it in the {keychain}."
                        )),
                ),
            )
            .children(self.error_under(AccountField::Form, cx))
            .child(
                v_flex()
                    .items_start()
                    .gap(space.md)
                    .child(
                        step_button("add-account", if checking { "Signing in…" } else { "Sign in" })
                            .track_focus(&self.commit)
                            .disabled(checking)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    )
                    .when(checking, |buttons| {
                        buttons.child(
                            muted_line(format!("Checking with {host}"), cx)
                                .id("setup-checking")
                                .test_support(),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for AccountSetup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.stage {
            Some(SetupStage::Address) => return self.address_step(cx),
            Some(SetupStage::SignIn) => return self.sign_in_step(cx),
            None => {}
        }
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let checking = self.checking.is_some();
        let lookup_line = self.lookup_line(cx);
        let found_line = lookup_line.is_some() && !self.found_hosts_in_form(cx).is_empty();
        let title = match self.editing {
            Some(_) => "Edit account",
            None => "Add a mail account",
        };
        let oauth = self.oauth(cx);
        let intro: SharedString = match oauth {
            Some(provider) => format!(
                "You sign in with {0} in your browser; Merle never sees your password. The \
                 sign-in is kept in the system keyring.",
                provider.name()
            )
            .into(),
            None => "Use an app password from your mail provider. It is kept in the system keyring.".into(),
        };
        let form = v_flex()
            .id("setup-form")
            .test_support()
            .w(theme::welcome_card_width())
            .max_w_full()
            .gap(space.lg)
            .when(!self.in_dialog, |form| {
                form.child(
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
            })
            .child(
                v_form()
                    .child(
                        field()
                            .label("Email address")
                            .child(named("setup-email", input(&self.email, checking)))
                            .children(self.error_under(AccountField::Email, cx)),
                    )
                    .when(oauth.is_none(), |form| {
                        form.child(
                            field()
                                .label("App password")
                                .child(named(
                                    "setup-password",
                                    input(&self.password, checking).mask_toggle(),
                                ))
                                .children(self.error_under(AccountField::Password, cx)),
                        )
                    }),
            )
            .when_some(lookup_line, |form, line| {
                form.child(
                    h_flex()
                        .id("setup-lookup")
                        .test_support()
                        .flex_wrap()
                        .gap(space.sm)
                        .text_role(TextRole::Chrome)
                        .text_color(theme.muted_foreground)
                        .child(line)
                        .when(found_line && !self.servers_shown, |line| {
                            line.child(
                                Button::new("setup-edit-servers")
                                    .link()
                                    .label("Edit")
                                    .disabled(checking)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.servers_shown = true;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
            })
            .children(self.untrusted_notice_block(cx))
            .when(self.servers_shown, |form| {
                form.child(self.server_fields("IMAP", cx))
                    .child(self.server_fields("SMTP", cx))
            })
            .children(self.error_under(AccountField::Form, cx))
            .when(!self.in_dialog, |form| form.child(self.buttons(cx)));
        if self.in_dialog {
            return form.into_any_element();
        }
        // Top-anchored, not centred, so lines appearing under the fields never move them.
        v_flex()
            .id("account-setup")
            .size_full()
            .bg(cx.theme().sidebar)
            .items_center()
            .overflow_y_scroll()
            .p(space.xl)
            .child(form)
            .into_any_element()
    }
}

/// A 40 px input, disabled while the login is checked. `Styled::h` sizes the frame; `Input::h`
/// only sizes a multi-line input.
fn input(state: &Entity<InputState>, checking: bool) -> Input {
    let input = Input::new(state).large().disabled(checking);
    gpui_kit::Styled::h(input, theme::form_control_height())
}

/// A first-launch field: 52 px, disabled while `busy`.
fn step_input(state: &Entity<InputState>, busy: bool) -> Input {
    let input = Input::new(state).large().disabled(busy);
    gpui_kit::Styled::h(input, theme::onboarding_input_height())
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
            if url == format!("{ISPDB}mono.test") {
                return Some(
                    "<clientConfig version=\"1.1\"><emailProvider id=\"mono.test\"><incomingServer \
                     type=\"imap\"><hostname>mail.mono.test</hostname><port>993</port><socketType>SSL\
                     </socketType><username>%EMAILADDRESS%</username></incomingServer><outgoingServer \
                     type=\"smtp\"><hostname>mail.mono.test</hostname><port>587</port><socketType>\
                     STARTTLS</socketType><username>%EMAILADDRESS%</username></outgoingServer>\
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
            match domain {
                "example.net" => Some("mx.example.com".to_owned()),
                "example.edu" => Some("mx.mono.test".to_owned()),
                _ => None,
            }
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

    /// Types `email` over the address, then presses Return in it or clicks the form's button.
    fn change_address(cx: &mut TestAppContext, window: AnyWindowHandle, email: &str, by_return: bool) {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("setup-email", cx);
            window.press("ctrl-a", cx);
            window.input(email, cx);
            if by_return {
                window.press("enter", cx);
            } else {
                window.click("add-account", cx);
            }
        })
        .unwrap();
    }

    fn demo_account() -> Account {
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        crate::demo::seed(&mut store, 0).unwrap();
        store.accounts().unwrap().remove(0)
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

    /// The first launch's form on its sign-in step for `email`, having typed it on the address step.
    fn go_to_sign_in(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        setup: &Entity<AccountSetup>,
        email: &str,
    ) {
        cx.update_window(window, |_, window, cx| {
            setup.update(cx, |setup, cx| {
                setup.back_to_address(window, cx);
                setup
                    .email
                    .update(cx, |input, cx| input.set_value(email.to_owned(), window, cx));
                setup.submit(window, cx);
            });
        })
        .unwrap();
        wait_for_lookup(cx, setup);
        assert_eq!(cx.update(|cx| setup.read(cx).stage()), Some(SetupStage::SignIn));
    }

    /// The IMAP host, port and password in the form, and whether its servers are trusted.
    fn sign_in_form(cx: &mut TestAppContext, setup: &Entity<AccountSetup>) -> (String, String, String, bool) {
        cx.update(|cx| {
            let setup = setup.read(cx);
            let form = setup.form(cx);
            (
                form.host,
                form.port,
                form.password,
                !setup.checked_hosts.is_empty(),
            )
        })
    }

    #[gpui_kit::test]
    async fn another_address_keeps_no_server_trust_or_password_of_the_one_before(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_screen(cx, None, AccountSetup::first_run).await;
        let guessed = "imap.example.com".to_owned();
        let filled = (guessed.clone(), "1993".to_owned(), "secret".to_owned(), true);
        let fill_in = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.click("setup-servers-checked", cx);
            })
            .unwrap();
            type_in(cx, window, &setup, |setup| &setup.port, "1993");
            type_in(cx, window, &setup, |setup| &setup.password, "secret");
        };
        go_to_sign_in(cx, window, &setup, "grace@example.net");
        fill_in(cx);
        go_to_sign_in(cx, window, &setup, "grace@example.net");
        let same_address = sign_in_form(cx, &setup);
        go_to_sign_in(cx, window, &setup, "bob@other.org");
        let other_domain = sign_in_form(cx, &setup);
        go_to_sign_in(cx, window, &setup, "grace@example.net");
        fill_in(cx);
        go_to_sign_in(cx, window, &setup, "bob@example.net");
        let other_mailbox = sign_in_form(cx, &setup);
        type_in(cx, window, &setup, |setup| &setup.password, "bob's");
        assert_eq!(
            (
                same_address,
                other_domain,
                other_mailbox,
                submit(cx, window, &setup)
            ),
            (
                filled,
                (String::new(), "993".to_owned(), String::new(), false),
                (guessed.clone(), "993".to_owned(), String::new(), false),
                (false, guessed, true)
            )
        );
    }

    #[gpui_kit::test]
    async fn adding_an_account_looks_a_changed_address_up_before_signing_in(cx: &mut TestAppContext) {
        let guessed = "imap.example.com".to_owned();
        for by_return in [true, false] {
            let (_directory, window, setup) = open_setup(cx).await;
            enter_address(cx, window, &setup, "grace@example.net");
            wait_for_lookup(cx, &setup);
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.click("setup-servers-checked", cx);
            })
            .unwrap();
            type_in(cx, window, &setup, |setup| &setup.port, "1993");
            let filled = sign_in_form(cx, &setup);
            change_address(cx, window, "bob@example.net", by_return);
            let sending = cx.update(|cx| setup.read(cx).checking());
            let emptied = sign_in_form(cx, &setup);
            wait_for_lookup(cx, &setup);
            let found = sign_in_form(cx, &setup);
            type_in(cx, window, &setup, |setup| &setup.password, "bob's");
            assert_eq!(
                (filled, sending, emptied, found, submit(cx, window, &setup)),
                (
                    (
                        guessed.clone(),
                        "1993".to_owned(),
                        "app password".to_owned(),
                        true
                    ),
                    false,
                    (String::new(), "993".to_owned(), String::new(), false),
                    (guessed.clone(), "993".to_owned(), String::new(), false),
                    (false, guessed.clone(), true)
                ),
                "by Return: {by_return}"
            );
        }
    }

    #[gpui_kit::test]
    async fn an_edited_account_keeps_its_servers_when_the_address_changes(cx: &mut TestAppContext) {
        for by_return in [true, false] {
            let account = demo_account();
            let (_directory, window, setup) = open_screen(cx, None, move |mail, window, cx| {
                AccountSetup::edit(mail, &account, window, cx)
            })
            .await;
            let saved = cx.update(|cx| setup.read(cx).servers(cx));
            change_address(cx, window, "bob@example.net", by_return);
            let (servers, email, saving) = cx.update(|cx| {
                let setup = setup.read(cx);
                (setup.servers(cx), setup.form(cx).email, setup.checking())
            });
            assert_eq!(
                (servers, email.as_str(), saving),
                (saved, "bob@example.net", true),
                "by Return: {by_return}"
            );
        }
    }

    #[gpui_kit::test]
    async fn a_guessed_server_ticked_as_trusted_is_signed_in_to(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_screen(cx, None, AccountSetup::first_run).await;
        go_to_sign_in(cx, window, &setup, "grace@example.net");
        type_in(cx, window, &setup, |setup| &setup.password, "secret");
        let (unticked, ..) = submit(cx, window, &setup);
        cx.update_window(window, |_, window, cx| window.click("setup-servers-checked", cx))
            .unwrap();
        let (ticked, ..) = submit(cx, window, &setup);
        assert_eq!((unticked, ticked), (false, true));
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
                Some(AccountError::new(
                    AccountField::Form,
                    "The sign-in with Google stopped: the sign-in was declined in the browser."
                ))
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

    /// Renders the form; for each id, whether it shows.
    fn shown<const N: usize>(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        ids: [&'static str; N],
    ) -> [bool; N] {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            ids.map(|id| window.try_find(id).is_some())
        })
        .unwrap()
    }

    fn top(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> gpui_kit::Pixels {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.find(id).bounds().origin.y
        })
        .unwrap()
    }

    const FIELDS: [&str; 6] = [
        "setup-email",
        "setup-password",
        "setup-host",
        "setup-smtp-host",
        "setup-smtp-security",
        "setup-edit-servers",
    ];

    #[gpui_kit::test]
    async fn the_address_and_app_password_fields_are_40_px(cx: &mut TestAppContext) {
        let (_directory, window, _setup) = open_setup(cx).await;
        let (heights, control) = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                (
                    ["setup-email", "setup-password"].map(|id| window.find(id).bounds().size.height),
                    theme::form_control_height().to_pixels(window.rem_size()),
                )
            })
            .unwrap();
        assert_eq!(heights, [control, control]);
    }

    #[gpui_kit::test]
    async fn only_the_address_and_app_password_show_until_edit_reveals_imap_and_smtp(
        cx: &mut TestAppContext,
    ) {
        let (_directory, window, setup) = open_setup(cx).await;
        let empty = shown(cx, window, FIELDS);
        enter_address(cx, window, &setup, "grace@example.com");
        wait_for_lookup(cx, &setup);
        let line = cx.update(|cx| setup.read(cx).lookup_line(cx));
        let found = shown(cx, window, FIELDS);
        cx.update_window(window, |_, window, cx| window.click("setup-edit-servers", cx))
            .unwrap();
        let edited = shown(cx, window, FIELDS);
        let form = cx.update(|cx| setup.read(cx).form(cx));
        assert_eq!(
            (
                empty,
                line,
                found,
                edited,
                (form.host, form.port, form.smtp_host, form.smtp_port)
            ),
            (
                [true, true, false, false, false, false],
                Some("Found settings for example.com · IMAP 993 TLS · SMTP 587 STARTTLS".into()),
                [true, true, false, false, false, true],
                [true, true, true, true, true, false],
                (
                    "imap.example.com".to_owned(),
                    "993".to_owned(),
                    "smtp.office365.com".to_owned(),
                    "587".to_owned()
                )
            )
        );
    }

    #[gpui_kit::test]
    async fn a_guessed_server_is_one_notice_with_a_trust_checkbox(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_setup(cx).await;
        enter_address(cx, window, &setup, "grace@example.net");
        wait_for_lookup(cx, &setup);
        let (line, notice, label, warnings) = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                (
                    window.find("setup-lookup").bounds(),
                    window.find("setup-untrusted").bounds(),
                    window.find("setup-servers-checked").label().map(str::to_owned),
                    ["setup-error", "setup-error-trust"].map(|id| window.try_find(id).is_some()),
                )
            })
            .unwrap();
        type_in(cx, window, &setup, |setup| &setup.smtp_host, "smtp.example.net");
        let imap_only = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find("setup-servers-checked").label().map(str::to_owned)
            })
            .unwrap();
        assert_eq!(
            (notice.origin.y >= line.bottom(), label, imap_only, warnings),
            (
                true,
                Some("I trust imap.example.com and smtp.office365.com".to_owned()),
                Some("I trust imap.example.com".to_owned()),
                [false, false]
            )
        );
    }

    #[gpui_kit::test]
    async fn the_form_stays_put_as_the_lookup_line_appears(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_setup(cx).await;
        let before = (top(cx, window, "setup-email"), top(cx, window, "setup-password"));
        enter_address(cx, window, &setup, "grace@example.net");
        wait_for_lookup(cx, &setup);
        let [line, notice] = shown(cx, window, ["setup-lookup", "setup-untrusted"]);
        let after = (top(cx, window, "setup-email"), top(cx, window, "setup-password"));
        assert_eq!((line, notice, after), (true, true, before));
    }

    #[gpui_kit::test]
    async fn errors_sit_under_their_field_with_details_behind_a_toggle(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_setup(cx).await;
        cx.update_window(window, |_, window, cx| {
            setup.update(cx, |setup, cx| {
                setup
                    .email
                    .update(cx, |input, cx| input.set_value("grace@example.org", window, cx));
                setup.submit(window, cx);
            });
        })
        .unwrap();
        let [refused_during_lookup] = shown(cx, window, ["setup-error-password"]);
        wait_for_lookup(cx, &setup);
        submit(cx, window, &setup);
        let password = top(cx, window, "setup-password");
        let refused = top(cx, window, "setup-error-password");
        let fail = |cx: &mut TestAppContext, field, detail: Option<&str>| {
            cx.update(|cx| {
                setup.update(cx, |setup, cx| {
                    setup.fail(
                        AccountError {
                            field,
                            message: "One sentence.".into(),
                            detail: detail.map(str::to_owned),
                        },
                        cx,
                    );
                });
            });
        };
        fail(
            cx,
            AccountField::ImapHost,
            Some("Connection refused (os error 111)"),
        );
        let [password_error, detail] = shown(cx, window, ["setup-error-password", "setup-error-detail"]);
        let unreachable = between(cx, window, "setup-host", "setup-error-imap-host", "setup-port");
        cx.update_window(window, |_, window, cx| window.click("setup-error-details", cx))
            .unwrap();
        let [detail_shown] = shown(cx, window, ["setup-error-detail"]);
        fail(cx, AccountField::ImapPort, None);
        let imap_port = between(
            cx,
            window,
            "setup-port",
            "setup-error-imap-port",
            "setup-security",
        );
        fail(cx, AccountField::ImapSecurity, None);
        let security = between(
            cx,
            window,
            "setup-security",
            "setup-error-imap-security",
            "setup-username",
        );
        fail(cx, AccountField::SmtpPort, None);
        let smtp_port = between(
            cx,
            window,
            "setup-smtp-port",
            "setup-error-smtp-port",
            "setup-smtp-security",
        );
        assert!(!refused_during_lookup);
        assert_eq!(
            (
                refused > password,
                password_error,
                [unreachable, imap_port, security, smtp_port],
                detail,
                detail_shown
            ),
            (true, false, [true; 4], false, true)
        );
    }

    /// Whether `error` is drawn below the field `above` and above the next field, `below`.
    fn between(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        above: &'static str,
        error: &'static str,
        below: &'static str,
    ) -> bool {
        let [above, error, below] = [above, error, below].map(|id| top(cx, window, id));
        above < error && error < below
    }

    #[gpui_kit::test]
    async fn connecting_disables_the_form_and_spins_the_sign_in_button(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_setup(cx).await;
        enter_address(cx, window, &setup, "grace@example.com");
        wait_for_lookup(cx, &setup);
        cx.update_window(window, |_, window, cx| {
            setup.update(cx, |setup, cx| {
                setup
                    .host
                    .update(cx, |input, cx| input.set_value("127.0.0.1", window, cx));
                setup
                    .port
                    .update(cx, |input, cx| input.set_value("9", window, cx));
            });
        })
        .unwrap();
        let disabled = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let setup = setup.read(cx);
                [&setup.email, &setup.password].map(|input| input.read(cx).presentation().is_disabled())
            })
        };
        let width = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find("add-account").bounds().size.width
            })
            .unwrap()
        };
        let (idle_inputs, idle_width) = (disabled(cx), width(cx));
        let (connecting, ..) = submit(cx, window, &setup);
        let (busy_inputs, busy_width) = (disabled(cx), width(cx));
        let label = cx
            .update_window(window, |_, window, _| {
                window.find("add-account").label().map(str::to_owned)
            })
            .unwrap();
        let again = cx
            .update_window(window, |_, window, cx| {
                setup.update(cx, |setup, cx| setup.submit(window, cx));
                setup.read(cx).checking()
            })
            .unwrap();
        assert_eq!(
            (connecting, idle_inputs, busy_inputs, label, again),
            (
                true,
                [false, false],
                [true, true],
                Some("Sign in".to_owned()),
                true
            )
        );
        assert!(
            busy_width > idle_width,
            "the spinner takes room in the Sign in button: {idle_width:?} -> {busy_width:?}"
        );
    }

    #[gpui_kit::test]
    async fn an_untrusted_server_that_serves_imap_and_smtp_is_named_once(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_setup(cx).await;
        enter_address(cx, window, &setup, "grace@example.edu");
        wait_for_lookup(cx, &setup);
        let (connected, ..) = submit(cx, window, &setup);
        let (confirmation, error) = cx.update(|cx| {
            let setup = setup.read(cx);
            (
                setup.confirmation(cx).map(String::from),
                setup.error().map(ToString::to_string),
            )
        });
        assert_eq!(
            (connected, confirmation, error),
            (
                false,
                Some("I trust mail.mono.test".to_owned()),
                Some("Check the servers, then tick \u{201c}I trust mail.mono.test\u{201d}.".to_owned())
            )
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
        let in_notice = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let notice = window.find("setup-untrusted").bounds();
                let error = window.find("setup-error-trust").bounds();
                error.origin.y > notice.origin.y && error.bottom() <= notice.bottom()
            })
            .unwrap();
        type_in(cx, window, &setup, |setup| &setup.smtp_host, "smtp.example.net");
        let imap_only = confirmation(cx);
        tick(cx);
        let imap_ticked = cx.update(|cx| setup.read(cx).unchecked_servers(cx).is_some());
        type_in(cx, window, &setup, |setup| &setup.smtp_host, "smtp.office365.com");
        let smtp_back = refused(cx);
        tick(cx);
        let both_ticked = cx.update(|cx| setup.read(cx).unchecked_servers(cx).is_some());
        let both = "I trust imap.example.com and smtp.office365.com";
        let refusal = format!("Check the servers, then tick \u{201c}{both}\u{201d}.");
        assert_eq!(
            (
                shown,
                unticked,
                in_notice,
                imap_only,
                imap_ticked,
                smtp_back,
                both_ticked
            ),
            (
                Some(both.to_owned()),
                (false, Some(refusal.clone())),
                true,
                Some("I trust imap.example.com".to_owned()),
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
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("setup-edit-servers", cx);
        })
        .unwrap();
        let shown = shown(
            cx,
            window,
            ["setup-smtp-host", "setup-smtp-port", "setup-smtp-username"],
        );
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
    async fn the_smtp_server_found_goes_with_the_account(cx: &mut TestAppContext) {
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
            smtp_host: String::new(),
            smtp_port: SMTPS_PORT.into(),
            smtp_starttls: false,
            smtp_username: String::new(),
            editing: false,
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
            Err(AccountError::new(
                AccountField::SmtpPort,
                "The SMTP port is a number, usually 465."
            ))
        );
    }

    #[test]
    fn a_port_must_be_a_number() {
        let form = AccountForm {
            port: "imaps".into(),
            ..alice()
        };
        assert_eq!(
            form.validate(),
            Err(AccountError::new(
                AccountField::ImapPort,
                "The IMAP port is a number, usually 993."
            ))
        );
    }

    #[test]
    fn an_address_needs_an_at_sign() {
        let form = AccountForm {
            email: "alice".into(),
            ..alice()
        };
        let error = form.validate().unwrap_err();
        assert!(
            error.field == AccountField::Email && error.message.starts_with("Enter your email address"),
            "{error:?}"
        );
    }

    #[test]
    fn a_password_is_required() {
        let form = AccountForm {
            password: String::new(),
            ..alice()
        };
        assert_eq!(
            form.validate(),
            Err(AccountError::new(
                AccountField::Password,
                "Enter the app password."
            ))
        );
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
            Err(AccountError::new(
                AccountField::ImapSecurity,
                "STARTTLS isn't supported for IMAP yet. Use the server's TLS port, usually 993."
            ))
        );
    }

    #[test]
    fn smtp_takes_its_own_server_port_security_and_username() {
        let form = AccountForm {
            smtp_host: "submit.example.org".into(),
            smtp_port: "587".into(),
            smtp_starttls: true,
            smtp_username: "alice.smtp".into(),
            ..alice()
        };
        assert_eq!(
            form.validate().map(|account| account.smtp),
            Ok(Some(SmtpServer {
                host: "submit.example.org".into(),
                port: 587,
                tls: TlsMode::StartTls,
                username: "alice.smtp".into(),
            }))
        );
    }
}
