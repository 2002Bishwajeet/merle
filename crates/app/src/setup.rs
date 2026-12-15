//! The account setup screen: the address and app password, the IMAP server with its port and
//! security, the username, and the SMTP server with its port and security. The servers are
//! looked up from the address while the user hasn't typed one (`engine::autoconfig`). The login
//! is checked against the server before the account is saved, with its password in the keyring
//! (SPEC §3.1). The same form edits an account.

use engine::autoconfig::{Found, Source};
use engine::{Account, AccountId, SmtpEndpoint, TlsMode};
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
    /// Empty for the SMTP server named like the IMAP one.
    pub smtp_host: String,
    pub smtp_port: String,
    pub smtp_starttls: bool,
    /// Empty for the email address.
    pub username: String,
    /// Editing a saved account, whose saved password an empty one keeps.
    pub editing: bool,
}

impl AccountForm {
    pub fn validate(&self) -> Result<NewAccount, String> {
        let email = self.email.trim();
        let host = self.host.trim();
        let username = self.username.trim();
        if !email.contains('@') {
            return Err("Enter your email address, like ada@example.org.".into());
        }
        if self.password.is_empty() && !self.editing {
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
        let smtp_port = match self.smtp_port.trim().parse::<u16>() {
            Ok(port) if port > 0 => port,
            _ => return Err("The SMTP port is a number, usually 465 or 587.".into()),
        };
        let smtp_host = match self.smtp_host.trim() {
            "" => SmtpEndpoint::named_like(host).host,
            smtp_host => smtp_host.to_owned(),
        };
        Ok(NewAccount {
            email: email.to_owned(),
            password: self.password.clone(),
            host: host.to_owned(),
            port,
            username: if username.is_empty() { email } else { username }.to_owned(),
            smtp: SmtpEndpoint {
                host: smtp_host,
                port: smtp_port,
                tls: if self.smtp_starttls {
                    TlsMode::StartTls
                } else {
                    TlsMode::Implicit
                },
            },
        })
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
    smtp_starttls: bool,
    cancellable: bool,
    error: Option<SharedString>,
    checking: Option<Task<()>>,
    /// The address last looked up, and the server found for it.
    looked_up: Option<(String, Option<Found>)>,
    looking_up: Option<Task<()>>,
    /// The server fields as the latest lookup filled them, to tell whether the user changed
    /// them. The next lookup empties them, so they never outlive the answer they came from.
    filled: Option<Servers>,
    /// The user ticked that they checked servers found over plain HTTP or by DNS.
    servers_checked: bool,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Servers {
    host: String,
    port: String,
    username: String,
    starttls: bool,
    smtp_host: String,
    smtp_port: String,
    smtp_starttls: bool,
}

impl Servers {
    fn empty() -> Servers {
        Servers {
            host: String::new(),
            port: IMAPS_PORT.to_owned(),
            username: String::new(),
            starttls: false,
            smtp_host: String::new(),
            smtp_port: SMTPS_PORT.to_owned(),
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
        let smtp_host = input("Same as the IMAP server, with smtp.", window, cx);
        let smtp_port = cx.new(|cx| InputState::new(window, cx).default_value(SMTPS_PORT));
        let mut subscriptions: Vec<Subscription> =
            [&email, &password, &host, &port, &username, &smtp_host, &smtp_port]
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
            smtp_starttls: false,
            cancellable,
            error: None,
            checking: None,
            looked_up: None,
            looking_up: None,
            filled: None,
            servers_checked: false,
            _subscriptions: subscriptions,
        }
    }

    /// The form for changing `account`, filled in with it; an empty password keeps the saved one.
    pub fn edit(mail: Entity<Mail>, account: &Account, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut setup = Self::new(mail, true, window, cx);
        setup.editing = Some(account.id);
        let email = account.identities.default_identity().email;
        let username = if account.username == email {
            String::new()
        } else {
            account.username.clone()
        };
        for (input, value) in [
            (&setup.email, email),
            (&setup.host, account.host.clone()),
            (&setup.port, account.port.to_string()),
            (&setup.username, username),
            (&setup.smtp_host, account.smtp.host.clone()),
            (&setup.smtp_port, account.smtp.port.to_string()),
        ] {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        setup.smtp_starttls = account.smtp.tls == TlsMode::StartTls;
        setup.password.update(cx, |password, cx| {
            password.set_placeholder("Leave empty to keep the saved password", window, cx);
        });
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
            smtp_host: value(&self.smtp_host),
            smtp_port: value(&self.smtp_port),
            smtp_starttls: self.smtp_starttls,
            username: value(&self.username),
            editing: self.editing.is_some(),
        }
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
            smtp_starttls: self.smtp_starttls,
        }
    }

    /// Whether the server fields hold nothing the user typed: empty, or as the lookup filled them.
    fn untouched(&self, cx: &App) -> bool {
        let servers = self.servers(cx);
        servers == Servers::empty() || self.filled.as_ref() == Some(&servers)
    }

    /// Whether the form still holds the host the lookup filled, whatever else was edited.
    fn guessed_host_in_form(&self, cx: &App) -> bool {
        self.filled
            .as_ref()
            .is_some_and(|filled| filled.host == self.servers(cx).host)
    }

    /// A server found over plain HTTP or by DNS, still in the form and not yet checked.
    fn unchecked_servers(&self, cx: &App) -> Option<&Found> {
        let (_, found) = self.looked_up.as_ref()?;
        let found = found.as_ref().filter(|found| !found.trusted())?;
        (self.guessed_host_in_form(cx) && !self.servers_checked).then_some(found)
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
        let smtp = found.smtp.as_ref();
        let servers = Servers {
            host: found.host.clone(),
            port: found.port.to_string(),
            username,
            starttls: found.starttls,
            smtp_host: smtp.map(|smtp| smtp.host.clone()).unwrap_or_default(),
            smtp_port: smtp.map_or_else(|| SMTPS_PORT.to_owned(), |smtp| smtp.port.to_string()),
            smtp_starttls: smtp.is_some_and(|smtp| smtp.tls == TlsMode::StartTls),
        };
        self.set_servers(servers, window, cx);
        self.servers_checked = false;
        self.filled = Some(self.servers(cx));
    }

    fn set_servers(&mut self, servers: Servers, window: &mut Window, cx: &mut Context<Self>) {
        for (input, value) in [
            (&self.host, servers.host),
            (&self.port, servers.port),
            (&self.username, servers.username),
            (&self.smtp_host, servers.smtp_host),
            (&self.smtp_port, servers.smtp_port),
        ] {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.starttls = servers.starttls;
        self.smtp_starttls = servers.smtp_starttls;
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
        if !self.guessed_host_in_form(cx) {
            return None;
        }
        let line = match &found.source {
            Source::Domain => format!("Found in {domain}'s own settings."),
            Source::Ispdb => format!(
                "Found in Thunderbird's provider database{}.",
                found
                    .provider
                    .as_ref()
                    .map(|provider| format!(" ({provider})"))
                    .unwrap_or_default()
            ),
            Source::DomainOverHttp => format!(
                "Found in {domain}'s settings over an unencrypted connection, which someone on \
                 the network could have changed. Check the server before connecting."
            ),
            Source::Mx(exchanger) => format!(
                "Guessed from {domain}'s mail server, {exchanger}, which someone on the network \
                 could have changed. Check the server before connecting."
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

    fn submit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.checking.is_some() {
            return;
        }
        if self.unchecked_servers(cx).is_some() {
            self.error = Some("Check the server, then tick \u{201c}I checked this server\u{201d}.".into());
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
        let editing = self.editing;
        let adding = self.mail.update(cx, |mail, cx| match editing {
            Some(id) => mail.edit_account(id, account, cx),
            None => mail.add_account(account, cx),
        });
        self.checking = Some(cx.spawn(async move |this, cx| {
            let added = adding.await;
            this.update(cx, |this, cx| {
                this.checking = None;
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
        let lookup_line = self.lookup_line(cx);
        let confirm = lookup_line.as_ref().is_some_and(|(_, warning)| *warning);
        let (title, commit) = match self.editing {
            Some(_) => ("Edit account", "Save"),
            None => ("Add a mail account", "Add account"),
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
                            .child(div().text_role(TextRole::Title).child(title))
                            .child(
                                div()
                                    .text_role(TextRole::Chrome)
                                    .text_color(theme.muted_foreground)
                                    .child("Use an app password from your mail provider. It is kept in the system keyring."),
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
                            .child(
                                field()
                                    .label("App password")
                                    .child(named("setup-password", Input::new(&self.password).mask_toggle())),
                            )
                            .child(field().label("IMAP server").child(named("setup-host", Input::new(&self.host))))
                            .child(field().label("Port").child(named("setup-port", Input::new(&self.port))))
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
                            .child(field().label("Username").child(named("setup-username", Input::new(&self.username))))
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
                            .when(confirm, |form| {
                                form.child(
                                    field().child(
                                        Checkbox::new("setup-servers-checked")
                                            .label("I checked this server")
                                            .checked(self.servers_checked)
                                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                                this.servers_checked = *checked;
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
                            .when(self.cancellable, |buttons| {
                                buttons.child(
                                    Button::new("cancel-setup")
                                        .ghost()
                                        .label("Cancel")
                                        .disabled(checking)
                                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SetupEvent::Cancelled))),
                                )
                            })
                            .child(
                                Button::new("add-account")
                                    .primary()
                                    .label(if checking { "Connecting…" } else { commit })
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use engine::autoconfig::{ISPDB, Net};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, WindowOptions};

    use super::*;

    /// The provider database knows example.com, and example.net's mail goes to its server.
    struct MxNet;

    impl Net for MxNet {
        fn get(&self, url: &str) -> Option<String> {
            (url == format!("{ISPDB}example.com")).then(|| {
                "<clientConfig version=\"1.1\"><emailProvider id=\"example.com\"><incomingServer \
                 type=\"imap\"><hostname>imap.example.com</hostname><port>993</port><socketType>SSL\
                 </socketType><username>%EMAILADDRESS%</username></incomingServer><outgoingServer \
                 type=\"smtp\"><hostname>smtp.example.com</hostname><port>587</port><socketType>\
                 STARTTLS</socketType></outgoingServer></emailProvider></clientConfig>"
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
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let mut profile = crate::Profile::scratch(directory.path());
        profile.autoconfig = Arc::new(MxNet);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| AccountSetup::new(mail, false, window, cx))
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

    fn servers_now(cx: &mut TestAppContext, setup: &Entity<AccountSetup>) -> Servers {
        cx.update(|cx| setup.read(cx).servers(cx))
    }

    #[gpui_kit::test]
    async fn a_looked_up_smtp_server_fills_the_fields_and_a_new_address_resets_them(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_setup(cx).await;
        enter_address(cx, window, &setup, "grace@example.com");
        wait_for_lookup(cx, &setup);
        let found = servers_now(cx, &setup);
        enter_address(cx, window, &setup, "grace@other.org");
        wait_for_lookup(cx, &setup);
        let reset = servers_now(cx, &setup);
        assert_eq!(
            (
                (
                    found.smtp_host.as_str(),
                    found.smtp_port.as_str(),
                    found.smtp_starttls
                ),
                reset
            ),
            (("smtp.example.com", "587", true), Servers::empty())
        );
    }

    #[gpui_kit::test]
    async fn an_smtp_server_the_user_typed_survives_a_lookup(cx: &mut TestAppContext) {
        let (_directory, window, setup) = open_setup(cx).await;
        cx.update_window(window, |_, window, cx| {
            setup.update(cx, |setup, cx| {
                setup
                    .smtp_host
                    .update(cx, |input, cx| input.set_value("smtp.mine.net", window, cx));
            });
        })
        .unwrap();
        enter_address(cx, window, &setup, "grace@example.com");
        wait_for_lookup(cx, &setup);
        let servers = servers_now(cx, &setup);
        assert_eq!(
            (servers.host, servers.smtp_host),
            (String::new(), "smtp.mine.net".to_owned())
        );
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

    fn alice() -> AccountForm {
        AccountForm {
            email: " alice@example.org ".into(),
            password: "app password".into(),
            host: "imap.example.org".into(),
            port: "993".into(),
            starttls: false,
            smtp_host: String::new(),
            smtp_port: "465".into(),
            smtp_starttls: false,
            username: String::new(),
            editing: false,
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
    fn the_username_defaults_to_the_email_address() {
        assert_eq!(
            alice().validate(),
            Ok(NewAccount {
                email: "alice@example.org".into(),
                password: "app password".into(),
                host: "imap.example.org".into(),
                port: 993,
                username: "alice@example.org".into(),
                smtp: SmtpEndpoint::named_like("imap.example.org"),
            })
        );
    }

    #[test]
    fn the_smtp_server_is_what_the_user_chose() {
        let form = AccountForm {
            smtp_host: " smtp.office365.com ".into(),
            smtp_port: "587".into(),
            smtp_starttls: true,
            ..alice()
        };
        assert_eq!(
            form.validate().map(|account| account.smtp),
            Ok(SmtpEndpoint {
                host: "smtp.office365.com".into(),
                port: 587,
                tls: TlsMode::StartTls
            })
        );
    }

    #[test]
    fn the_smtp_port_must_be_a_number() {
        let form = AccountForm {
            smtp_port: "smtps".into(),
            ..alice()
        };
        assert_eq!(
            form.validate(),
            Err("The SMTP port is a number, usually 465 or 587.".into())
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
