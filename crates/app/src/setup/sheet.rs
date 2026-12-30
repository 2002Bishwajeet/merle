//! The pages of [`AccountSetup`] on the sheet (docs/DESIGN.md, "Adding another account"): one
//! question each to add an account, and the forms that change a saved one.

use engine::Provider;
use engine::autoconfig::Source;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, SharedString, Styled as _, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};

use super::{AccountSetup, SetupStage, app_password_note, asks_for, error_id, named, security};
use crate::components::{
    Avatar, address_lines, choice, choices, error_line, labelled_field, muted_line, note_card, page_button,
    page_cancel, page_field, page_heading,
};
use crate::mail::AccountField;
use crate::texts::{in_a_row, paragraph};
use crate::theme::{self, StyledText as _, TextRole};

/// The longest domain a title takes, in characters.
const DOMAIN_IN_TITLE: usize = 24;
/// The longest pair of hosts the line under the address names, in characters.
const HOSTS_IN_LINE: usize = 40;

impl AccountSetup {
    /// Whether the page asks one thing, so an etching has room beside it.
    pub(crate) fn asks_one_thing(&self, cx: &App) -> bool {
        matches!(self.stage, Some(SetupStage::Address | SetupStage::Homebase))
            || (self.editing.is_none() && !self.asks_for_servers(cx))
    }

    /// Whether the page shows the fields of the incoming and the SMTP server: they were asked for, or
    /// nothing was found.
    fn asks_for_servers(&self, cx: &App) -> bool {
        self.servers_shown || (!self.password_only && self.found_hosts_in_form(cx).is_empty())
    }

    pub(super) fn page(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        match (self.stage, self.password_only) {
            (Some(SetupStage::Address), _) => self.address_page(window, cx),
            (Some(SetupStage::Homebase), _) => self.homebase_page(window, cx),
            (None, false) => self.edit_page(window, cx),
            _ => self.sign_in_page(window, cx),
        }
    }

    fn address_page(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let space = cx.theme().spacing_tokens();
        let error = self.page_error(AccountField::Email, cx);
        let field = page_field(&self.email, true, error.is_some(), window, cx).disabled(self.advancing);
        v_flex()
            .id("setup-address")
            .test_support()
            .gap(space.xl)
            .child(page_heading(
                text!("setup.which_address"),
                Some(self.address_note(cx)),
                cx,
            ))
            .child(v_flex().gap(space.sm).child(named("setup-email", field)).child(
                error.unwrap_or_else(|| muted_line(text!("setup.only_the_domain"), cx).into_any_element()),
            ))
            .child(h_flex().child(self.commit_button(
                "setup-continue",
                if self.advancing {
                    text!("setup.looking_up")
                } else {
                    text!("setup.continue")
                },
                self.advancing,
                cx,
            )))
            .child(self.homebase_choice(cx))
            .into_any_element()
    }

    /// How the next page signs in, naming only the providers this build has an OAuth client for.
    fn address_note(&self, cx: &App) -> SharedString {
        let mail = self.mail.read(cx);
        match [Provider::Google, Provider::Microsoft].map(|provider| mail.signs_in_with(provider)) {
            [true, true] => text!("setup.note.both"),
            [true, false] => text!("setup.note.google"),
            [false, true] => text!("setup.note.microsoft"),
            [false, false] => text!("setup.note.password"),
        }
    }

    fn sign_in_page(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let oauth = self.oauth(cx);
        let servers = self.asks_for_servers(cx);
        let nothing_found = matches!(&self.looked_up, Some((_, None)));
        let domain = self.domain(cx);
        let title = match oauth {
            Some(provider) => text!("sign_in.with", name = provider.name()),
            None if self.password_only => text!("setup.update_password"),
            None if domain.chars().count() > DOMAIN_IN_TITLE => text!("setup.sign_in_to_provider"),
            None => text!("setup.sign_in_to", domain = domain),
        };
        let note = nothing_found.then(|| text!("setup.no_settings"));
        v_flex()
            .id("setup-sign-in")
            .test_support()
            .when(servers, |page| page.min_w(Self::columns_width(window, cx)))
            .gap(space.xl)
            .child(
                v_flex()
                    .gap(space.lg)
                    .child(page_heading(title, note, cx))
                    .child(self.who(cx)),
            )
            .children(self.note(cx))
            .when(servers, |page| page.child(self.server_columns(window, cx)))
            .child(match oauth {
                Some(provider) => div()
                    .text_role(TextRole::List)
                    .child(paragraph(&[
                        text!("setup.own_browser_page", provider = provider.name()),
                        asks_for(provider),
                    ]))
                    .into_any_element(),
                None => self.password_question(!servers, window, cx),
            })
            .children(self.page_error(AccountField::Form, cx))
            .child(self.sign_in_buttons(oauth, window, cx))
            .into_any_element()
    }

    fn password_question(&self, big: bool, window: &Window, cx: &Context<Self>) -> AnyElement {
        let error = self.page_error(AccountField::Password, cx);
        let field = page_field(&self.password, big, error.is_some(), window, cx)
            .disabled(self.checking.is_some())
            .mask_toggle();
        labelled_field(
            text!("setup.app_password"),
            false,
            named("setup-password", field),
            cx,
        )
        .child(error.unwrap_or_else(|| muted_line(app_password_note(), cx).into_any_element()))
        .into_any_element()
    }

    /// The page's button: it signs in at `oauth` in the browser, or does what `label` says.
    fn main_button(
        &self,
        oauth: Option<Provider>,
        label: SharedString,
        window: &Window,
        cx: &Context<Self>,
    ) -> Button {
        match oauth {
            Some(provider) => self.browser_button(provider, window, cx),
            None => self.commit_button("add-account", label, self.checking.is_some(), cx),
        }
    }

    fn sign_in_buttons(
        &self,
        oauth: Option<Provider>,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let space = cx.theme().spacing_tokens();
        let (waiting, checking) = (self.signing_in.is_some(), self.checking.is_some());
        let label = match &self.error {
            _ if checking => text!("sign_in.signing_in"),
            Some(error) if self.in_a_card(error.field, cx) => text!("trouble.try_again"),
            _ => text!("setup.sign_in"),
        };
        let progress = match (waiting, checking) {
            (true, _) => Some(text!("setup.finish_in_browser")),
            (false, true) => Some(text!("setup.asking", host = self.servers(cx).host)),
            (false, false) => None,
        };
        v_flex()
            .gap(space.sm)
            .child(
                h_flex()
                    .gap(space.sm)
                    .child(self.main_button(oauth, label, window, cx))
                    .when(waiting || (self.password_only && !checking), |buttons| {
                        buttons.child(self.cancel_button(cx))
                    }),
            )
            .children(progress.map(|line| muted_line(line, cx).id("setup-checking").test_support()))
    }

    fn edit_page(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let space = cx.theme().spacing_tokens();
        let checking = self.checking.is_some();
        let oauth = self.oauth(cx);
        let email_error = self.page_error(AccountField::Email, cx);
        let password_error = self.page_error(AccountField::Password, cx);
        let email = page_field(&self.email, false, email_error.is_some(), window, cx).disabled(checking);
        let password = page_field(&self.password, false, password_error.is_some(), window, cx)
            .disabled(checking)
            .mask_toggle();
        let label = if checking {
            text!("setup.checking")
        } else {
            text!("dialog.save")
        };
        v_flex()
            .id("setup-edit")
            .test_support()
            .min_w(Self::columns_width(window, cx))
            .gap(space.xl)
            .child(
                v_flex()
                    .gap(space.lg)
                    .child(page_heading(text!("setup.edit"), None, cx))
                    .child(self.who(cx)),
            )
            .child(
                v_flex()
                    .gap(space.sm)
                    .child(
                        h_flex()
                            .gap(space.xl)
                            .items_start()
                            .child(
                                labelled_field(
                                    text!("agents.address"),
                                    true,
                                    named("setup-email", email),
                                    cx,
                                )
                                .flex_1(),
                            )
                            .when(oauth.is_none(), |row| {
                                row.child(
                                    labelled_field(
                                        text!("setup.app_password"),
                                        true,
                                        named("setup-password", password),
                                        cx,
                                    )
                                    .flex_1(),
                                )
                            }),
                    )
                    .children(email_error)
                    .children(password_error),
            )
            .child(self.server_columns(window, cx))
            .children(self.page_error(AccountField::Form, cx))
            .child(
                h_flex()
                    .gap(space.sm)
                    .child(self.main_button(oauth, label, window, cx))
                    .when(!checking || self.signing_in.is_some(), |buttons| {
                        buttons.child(self.cancel_button(cx))
                    }),
            )
            .into_any_element()
    }

    pub(super) fn commit_button(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        busy: bool,
        cx: &Context<Self>,
    ) -> Button {
        page_button(id, label, busy, cx)
            .track_focus(&self.commit)
            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
    }

    pub(super) fn cancel_button(&self, cx: &Context<Self>) -> Button {
        page_cancel("setup-cancel", cx).on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
    }

    /// Whose account the page signs in, and at which servers; Change opens their fields.
    fn who(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let email = self.email.read(cx).value().trim().to_owned();
        let saved = self.editing.and_then(|id| {
            let accounts = self.mail.read(cx).accounts();
            let state = accounts.iter().find(|state| state.account.id == id)?;
            Some((state.email(), state.title(), state.photo.clone()))
        });
        let (address, name, photo) = saved.unwrap_or_else(|| (email.clone(), email, None));
        let name = Some(name).filter(|name| *name != address);
        let shown_name = name.clone().unwrap_or_else(|| address.clone());
        let line = |text: String, found: bool| {
            h_flex()
                .items_start()
                .gap(space.xs)
                .when(found, |line| {
                    line.child(
                        Icon::new(IconName::CircleCheck)
                            .flex_shrink_0()
                            .size(TextRole::Chrome.line_height())
                            .text_color(theme.success),
                    )
                })
                .child(muted_line(text, cx).min_w_0())
        };
        let strong = |address: gpui_kit::Div| {
            address
                .text_role(TextRole::List)
                .font_weight(FontWeight::SEMIBOLD)
        };
        h_flex()
            .id("setup-who")
            .test_support()
            .gap(space.md)
            .child(
                Avatar::new(&shown_name, &address)
                    .photo(photo)
                    .large(theme::accounts::page_avatars().0, TextRole::PaneTitle),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .map(|words| match name {
                        Some(name) => words.child(strong(div().truncate().child(name))).child(
                            address_lines(&address)
                                .text_role(TextRole::Chrome)
                                .text_color(theme.muted_foreground),
                        ),
                        None => words.child(strong(address_lines(&address))),
                    })
                    .children(self.servers_line(cx).map(|(text, found)| line(text, found))),
            )
            .when(self.offers_change(cx), |row| {
                row.child(
                    Button::new("setup-edit-servers")
                        .ghost()
                        .label(text!("setup.change"))
                        .disabled(self.checking.is_some())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.servers_shown = true;
                            this.host.update(cx, |host, cx| host.focus(window, cx));
                            cx.notify();
                        })),
                )
            })
    }

    fn offers_change(&self, cx: &App) -> bool {
        !self.asks_for_servers(cx) && self.oauth(cx).is_none()
    }

    /// Where the account signs in, and whether a lookup to rely on found it and nothing is wrong
    /// with it.
    fn servers_line(&self, cx: &App) -> Option<(String, bool)> {
        if self.asks_for_servers(cx) || self.untrusted(cx).is_some() {
            return None;
        }
        let servers = self.servers(cx);
        if self.editing.is_some() {
            return Some((text!("setup.signs_in_at", host = servers.host).into(), false));
        }
        let works = !self
            .error
            .as_ref()
            .is_some_and(|error| self.in_a_card(error.field, cx));
        let hosts = match servers.smtp_host.as_str() {
            "" => servers.host.clone(),
            smtp if smtp == servers.host => servers.host.clone(),
            smtp => in_a_row(&[&servers.host, smtp]),
        };
        let line = match self.oauth(cx) {
            Some(provider) => text!("setup.mail_at", provider = provider.name()),
            None if hosts.chars().count() > HOSTS_IN_LINE => {
                text!("setup.found_servers_of", domain = self.domain(cx))
            }
            None => text!("setup.found_hosts", hosts = hosts),
        };
        Some((line.into(), works))
    }

    /// The card between the address and the password: the servers to check before they are used, or
    /// why the server found can't be.
    fn note(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        if let Some(found) = self.untrusted(cx) {
            let servers = self.servers(cx);
            let smtp_host = Some(servers.smtp_host.clone())
                .filter(|host| !host.is_empty())
                .unwrap_or_else(|| servers.host.clone());
            let line = |host: &str, port: &str, starttls: bool| {
                let port = port
                    .parse()
                    .map_or_else(|_| port.to_owned(), |port| security(port, starttls));
                div()
                    .text_role(TextRole::Meta)
                    .font_family(theme.mono_font_family.clone())
                    .child(format!("{host}  {port}"))
            };
            let title = match &found.source {
                Source::Mx(_) => text!("setup.check_server"),
                _ => text!("setup.check_servers"),
            };
            let (card, words) = note_card(
                Icon::new(IconName::TriangleAlert).text_color(theme.muted_foreground),
                title,
                self.untrusted_notice(found),
                cx,
            );
            let words = words
                .child(line(&servers.host, &servers.port, servers.starttls))
                .child(line(&smtp_host, &servers.smtp_port, servers.smtp_starttls))
                .child(
                    div().pt(space.xs).child(
                        Checkbox::new("setup-servers-checked")
                            .label(text!("setup.my_servers"))
                            .checked(self.unchecked_servers(cx).is_none())
                            .disabled(self.checking.is_some())
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.trust_servers(*checked, cx);
                            })),
                    ),
                )
                .children(self.page_error(AccountField::Trust, cx));
            return Some(
                card.child(words)
                    .id("setup-untrusted")
                    .test_support()
                    .into_any_element(),
            );
        }
        let error = self
            .error
            .as_ref()
            .filter(|error| self.in_a_card(error.field, cx))?;
        let host = self.servers(cx).host;
        let (icon, title, text) = match error.field {
            AccountField::Certificate => (
                Icon::new(IconName::TriangleAlert).text_color(theme.danger),
                text!("trouble.untrusted", host = host),
                text!("setup.untrusted_note"),
            ),
            _ => (
                Icon::new(IconName::WifiOff).text_color(theme.muted_foreground),
                text!("trouble.unreachable_long", host = host),
                text!("setup.unreachable_note"),
            ),
        };
        let (card, words) = note_card(icon, title, text, cx);
        Some(
            card.child(words.children(self.details(error.detail.as_deref(), cx)))
                .id(error_id(error.field))
                .test_support()
                .into_any_element(),
        )
    }

    /// The error under `field`, with what the OS said behind "Details".
    pub(super) fn page_error(&self, field: AccountField, cx: &Context<Self>) -> Option<AnyElement> {
        let error = self
            .error
            .as_ref()
            .filter(|error| error.field == field && !self.in_a_card(field, cx))?;
        Some(
            v_flex()
                .id(error_id(field))
                .test_support()
                .gap(cx.theme().spacing_tokens().xs)
                .child(error_line(error.message.clone(), cx))
                .children(self.details(error.detail.as_deref(), cx))
                .into_any_element(),
        )
    }

    fn details(&self, detail: Option<&str>, cx: &Context<Self>) -> Option<Div> {
        let detail = detail?.to_owned();
        let theme = cx.theme();
        Some(
            v_flex()
                .items_start()
                .gap(theme.spacing_tokens().xs)
                .child(
                    Button::new("setup-error-details")
                        .link()
                        .text_color(theme.foreground)
                        .label(if self.details_shown {
                            text!("setup.hide_details")
                        } else {
                            text!("setup.details")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.details_shown = !this.details_shown;
                            cx.notify();
                        })),
                )
                .when(self.details_shown, |details| {
                    details.child(
                        div()
                            .id("setup-error-detail")
                            .test_support()
                            .text_role(TextRole::Meta)
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.muted_foreground)
                            .child(detail),
                    )
                }),
        )
    }

    /// The room two columns of fields need so that what they ask for isn't cut off.
    fn columns_width(window: &Window, cx: &App) -> Pixels {
        let space = cx.theme().spacing_tokens();
        let same_as = [
            text!("setup.same_as_address"),
            text!("setup.same_as_imap"),
            text!("setup.same_as_pop3"),
        ];
        let column = theme::widest_label(same_as, window) + (space.md + theme::accounts::field_ring()) * 2.;
        column * 2. + space.xl
    }

    /// The incoming and SMTP servers side by side; an error runs under both.
    fn server_columns(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let space = cx.theme().spacing_tokens();
        let checking = self.checking.is_some();
        let field = |id: &'static str, state: &Entity<_>, wrong: bool| {
            named(id, page_field(state, false, wrong, window, cx).disabled(checking))
        };
        let wrong = |field| self.error.as_ref().is_some_and(|error| error.field == field);
        let pair = |incoming: Div, smtp: Div| {
            h_flex()
                .items_start()
                .gap(space.xl)
                .child(incoming.flex_1().min_w_0())
                .child(smtp.flex_1().min_w_0())
        };
        let heading = |protocol| div().text_role(TextRole::Label).child(protocol);
        // Narrower at the sides than a page's other fields, so five digits fit.
        let digits = |id, state: &Entity<_>, wrong| {
            let input = page_field(state, false, wrong, window, cx).px(space.sm);
            named(id, input.disabled(checking))
        };
        let port = |id, state, wrong, security: Div| {
            h_flex()
                .items_start()
                .gap(space.sm)
                .child(
                    labelled_field(text!("setup.port"), true, digits(id, state, wrong), cx)
                        .flex_shrink_0()
                        .w(theme::accounts::port_width()),
                )
                .child(security.flex_1())
        };
        v_flex()
            .id("setup-servers")
            .test_support()
            .gap(space.md)
            .child(match self.editing {
                Some(_) => pair(heading(self.protocol()), heading("SMTP")),
                None => pair(self.protocol_choice(cx), heading("SMTP")).items_center(),
            })
            .child(pair(
                labelled_field(
                    text!("setup.server"),
                    true,
                    field(
                        "setup-host",
                        &self.host,
                        wrong(AccountField::ImapHost) || wrong(AccountField::Certificate),
                    ),
                    cx,
                ),
                labelled_field(
                    text!("setup.server"),
                    true,
                    field(
                        "setup-smtp-host",
                        &self.smtp_host,
                        wrong(AccountField::SmtpHost) || wrong(AccountField::SmtpUnreachable),
                    ),
                    cx,
                ),
            ))
            .children(self.page_error(AccountField::ImapHost, cx))
            .children(self.page_error(AccountField::Certificate, cx))
            .children(self.page_error(AccountField::SmtpHost, cx))
            .children(self.page_error(AccountField::SmtpUnreachable, cx))
            .children(self.anyway_button(cx))
            .child(pair(
                port(
                    "setup-port",
                    &self.port,
                    wrong(AccountField::ImapPort),
                    self.security_choice(false, cx),
                ),
                port(
                    "setup-smtp-port",
                    &self.smtp_port,
                    wrong(AccountField::SmtpPort),
                    self.security_choice(true, cx),
                ),
            ))
            .children(self.page_error(AccountField::ImapPort, cx))
            .children(self.page_error(AccountField::ImapSecurity, cx))
            .children(self.page_error(AccountField::SmtpPort, cx))
            .child(pair(
                labelled_field(
                    text!("setup.username"),
                    true,
                    field("setup-username", &self.username, false),
                    cx,
                ),
                labelled_field(
                    text!("setup.username"),
                    true,
                    field(
                        "setup-smtp-username",
                        &self.smtp_username,
                        wrong(AccountField::SmtpUsername),
                    ),
                    cx,
                ),
            ))
            .children(self.page_error(AccountField::SmtpUsername, cx))
    }

    /// IMAP or POP3, over the incoming server's fields of an account being added.
    fn protocol_choice(&self, cx: &Context<Self>) -> Div {
        let button = |id, label, pop3: bool| {
            choice(id, label, self.pop3 == pop3, cx)
                .disabled(self.checking.is_some())
                .on_click(cx.listener(move |this, _, window, cx| this.choose_protocol(pop3, window, cx)))
        };
        div().child(
            choices(cx)
                .id("setup-protocol")
                .test_support()
                .h(theme::form_control_height())
                .child(button("setup-protocol-imap", "IMAP", false))
                .child(button("setup-protocol-pop3", "POP3", true)),
        )
    }

    fn security_choice(&self, smtp: bool, cx: &Context<Self>) -> Div {
        let (id, starttls) = match smtp {
            true => ("setup-smtp-security", self.smtp_starttls),
            false => ("setup-security", self.starttls),
        };
        let button = |suffix: &str, label, picks_starttls: bool| {
            choice(format!("{id}-{suffix}"), label, starttls == picks_starttls, cx)
                .disabled(self.checking.is_some())
                .on_click(cx.listener(move |this, _, _, cx| {
                    match smtp {
                        true => this.smtp_starttls = picks_starttls,
                        false => this.starttls = picks_starttls,
                    }
                    cx.notify();
                }))
        };
        labelled_field(
            text!("setup.security"),
            true,
            choices(cx)
                .id(id)
                .test_support()
                .h(theme::form_control_height())
                .child(button("tls", "TLS", false))
                .child(button("starttls", "STARTTLS", true)),
            cx,
        )
    }
}
