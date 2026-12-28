#!/usr/bin/env python3
"""#667: moves each area of crates/app/src/settings.rs into its own file under settings/, the inbox
sections out of settings/accounts.rs, and the layout of update::about_section into settings/about.rs.
Items move whole; only visibility, `use` lines and the calls listed here change. Run once from the
repo root, then `cargo fmt --all`."""
import pathlib
import re

APP = pathlib.Path("crates/app/src")
DIR = APP / "settings"


class Source:
    def __init__(self, path):
        self.path = path
        self.lines = path.read_text().split("\n")

    def cut(self, start):
        """Removes the item whose first line starts with `start`, with its docs and attributes."""
        found = [i for i, line in enumerate(self.lines) if line.startswith(start)]
        assert len(found) == 1, f"{self.path}: {start!r} found {len(found)} times"
        first = last = found[0]
        indent = start[: len(start) - len(start.lstrip())]
        while self.lines[first - 1].startswith((f"{indent}///", f"{indent}#[")):
            first -= 1
        if not self.lines[last].endswith(";"):
            while self.lines[last] != f"{indent}}}":
                last += 1
        item = "\n".join(self.lines[first : last + 1])
        end = last + 1
        if self.lines[end] == "" and self.lines[first - 1] in ("", "impl SettingsScreen {"):
            end += 1
        elif self.lines[first - 1] == "" and self.lines[end] == "}":
            first -= 1
        del self.lines[first:end]
        return item

    def swap(self, pairs):
        text = "\n".join(self.lines)
        for old, new in pairs:
            assert text.count(old) == 1, f"{self.path}: {old!r} found {text.count(old)} times"
            text = text.replace(old, new)
        self.lines = text.split("\n")

    def save(self):
        self.path.write_text("\n".join(self.lines))


def swap(text, pairs):
    for old, new in pairs:
        assert text.count(old) == 1, f"{old!r} found {text.count(old)} times"
        text = text.replace(old, new)
    return text


def shown(item):
    """`item`, visible to the other settings files."""
    return re.sub(r"^( *)(?=(async )?(fn|struct|enum) )", r"\1pub(super) ", item, count=1, flags=re.M)


def write(name, header, before=(), methods=(), after=()):
    parts = [header.strip("\n"), *before]
    if methods:
        parts.append("impl SettingsScreen {\n" + "\n\n".join(methods) + "\n}")
    (DIR / name).write_text("\n\n".join([*parts, *after]) + "\n")


root = Source(APP / "settings.rs")
accounts = Source(DIR / "accounts.rs")
update = Source(APP / "update.rs")


def method(name):
    return root.cut(f"    fn {name}")


def function(name):
    return root.cut(f"fn {name}")


write(
    "controls.rs",
    """
//! What every settings view is laid out with (docs/DESIGN.md, "Settings"): sections, fields, the
//! controls that save themselves, inline forms and fingerprints.

use engine::Settings;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, SharedString, Styled as _, TestSupportExt as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _,
};

use super::SettingsScreen;
use crate::theme::{self, StyledText as _, TextRole};
""",
    methods=[shown(method("segmented<")), shown(method("toggle("))],
    after=[
        root.cut("pub(crate) struct Section "),
        root.cut("impl Section "),
        root.cut("impl RenderOnce for Section "),
        root.cut("pub(crate) struct Field "),
        root.cut("impl Field "),
        root.cut("impl RenderOnce for Field "),
        root.cut("pub(crate) fn segment("),
        shown(function("on_screen(")),
        shown(function("labelled(")),
        shown(function("form_buttons(")),
        shown(function("mono(")),
        root.cut("pub(crate) fn fingerprint("),
        shown(function("spaced(")),
    ],
)

write(
    "appearance.rs",
    """
//! Settings › Appearance: the theme, the list's density and the accent.

use engine::{Accent, Appearance, Density};
use gpui_kit::Context;

use super::SettingsScreen;
use super::controls::Section;
""",
    methods=[shown(method("appearance("))],
)

write(
    "notifications.rs",
    """
//! Settings › Notifications. The switches are the tray menu's, kept with the notification queue (#22).

use gpui_kit::Context;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::switch::Switch;

use super::SettingsScreen;
use super::controls::{Field, Section};
use crate::desktop;
""",
    methods=[shown(method("notifications("))],
)

write(
    "compose.rs",
    """
//! Settings › Compose: how a message starts, and the identities it is sent from.

use gpui_kit::Context;

use super::SettingsScreen;
use super::controls::{Field, Section};
""",
    methods=[shown(method("compose("))],
)

CONTACTS = re.compile(
    r"        let contacts = (Section::new\(\"Contacts' keys\"\).*?\.child\(find_form\([^\n]*\)\));\n", re.S
)
encryption = shown(method("encryption("))
contacts_section = CONTACTS.search(encryption).group(1)
encryption = swap(
    CONTACTS.sub("", encryption),
    [("vec![keys, contacts, ", "vec![keys, self.contacts(cx), ")],
)

write(
    "contacts.rs",
    """
//! Settings › Encryption, other people's keys: which of them to use, and finding one online.

use std::rc::Rc;

use engine::{Acceptance, is_valid_email};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, InteractiveElement as _, IntoElement, ListSizingBehavior,
    ParentElement as _, SharedString, Styled as _, TestSupportExt as _, WeakEntity, div,
    prelude::FluentBuilder as _, uniform_list,
};

use super::SettingsScreen;
use super::controls::{Section, labelled, mono, segment, spaced};
use crate::openpgp::{ContactKey, origin_label};
use crate::theme::{self, StyledText as _, TextRole};
""",
    methods=[
        "    pub(super) fn contacts(&self, cx: &Context<Self>) -> Section {\n"
        "        let this = cx.entity().downgrade();\n"
        f"        {contacts_section}\n"
        "    }",
        method("find_key("),
        shown(method("set_acceptance(")),
        shown(method("decide_pending_key(")),
        method("decided_key("),
        method("copy_contact_key("),
    ],
    after=[
        function("contact_list("),
        shown(function("contacts_list<")),
        function("acceptance_label("),
        function("find_form("),
    ],
)

FORMS = [
    shown(root.cut(f"struct {name} ")).replace("    importing:", "    pub(super) importing:").replace(
        "    exporting:", "    pub(super) exporting:"
    )
    for name in ("Import", "Export", "Pkcs12Import")
]

write(
    "encryption.rs",
    """
//! Settings › Encryption: the user's own keys and S/MIME certificates, and what a message is
//! encrypted with as it goes. `contacts` has other people's keys.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

use engine::Address;
use gpui_kit::component::button::{Button, ButtonVariant};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, SharedString, Styled as _, Task,
    TestSupportExt as _, WeakEntity, Window, div,
};
use mail_pgp::{Fingerprint, PublicKey, own_encryption_key, own_signing_key};
use mail_smime::Certificate;

use super::SettingsScreen;
use super::contacts::contacts_list;
use super::controls::{Field, Section, fingerprint, form_buttons, labelled};
use crate::attachments::download_dir;
use crate::openpgp::usable;
use crate::theme::{self, StyledText as _, TextRole};
""",
    before=FORMS,
    methods=[
        encryption,
        method("smime_sections("),
        method("generate("),
        shown(method("copy(")),
        method("start_export("),
        method("finish_export("),
        method("start_import("),
        method("finish_import("),
        method("choose_pkcs12("),
        method("finish_pkcs12("),
        method("confirm_remove_certificate("),
        method("remove_certificate("),
    ],
    after=[
        shown(function("key_note(")),
        function("generate_field("),
        function("key_field("),
        function("import_form("),
        function("export_form("),
        root.cut("enum Removed "),
        function("certificate_description("),
        function("remove_certificate_button("),
        function("contact_certificate_list("),
        function("pkcs12_form("),
    ],
)

write(
    "agents.rs",
    """
//! Settings › Agents: what agents connected through MCP may see and do, whom they may write to,
//! and every call they made (ADR-0008).

use engine::{AgentTool, is_valid_email};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};

use super::SettingsScreen;
use super::controls::{Field, Section, labelled};
use crate::agents;
use crate::theme::{self, StyledText as _, TextRole};
""",
    before=[root.cut("const AGENT_CHANGES")],
    methods=[
        shown(method("agents(")),
        method("allowlist("),
        method("allow_recipient("),
        method("activity("),
    ],
    after=[function("tool_label(")],
)

updates = swap(
    update.cut("pub(crate) fn about_section("),
    [
        ("pub(crate) fn about_section(", "fn updates("),
        ("settings::checks_updates(", "checks_updates("),
        ("settings::segment(", "segment("),
    ],
)
write(
    "about.rs",
    """
//! Settings › About: the version, the licence, where the mail is kept, and updates, whose state
//! `update` keeps.

use engine::{Settings, UpdateChannel};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, v_flex};
use gpui_kit::{Context, ParentElement as _, Styled as _, div};

use super::controls::{Field, Section, segment};
use super::{SettingsScreen, checks_updates};
use crate::theme::{StyledText as _, TextRole};
use crate::update::{
    PACKAGE_MANAGER, RESTART, State, Updates, channel, channel_switched, check_now, headline, restart,
};
""",
    methods=[swap(shown(method("about(")), [("update::about_section(cx)", "updates(cx)")])],
    after=[updates],
)

write(
    "inbox.rs",
    """
//! Settings › Accounts, for the mail of every account: what is downloaded, the categories of Inbox
//! mail and how junk is told from good mail.

use engine::{Category, DEFAULT_MAX_BODY, LEARN_FROM, Protocol};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, TestSupportExt as _, Window, div,
};

use super::SettingsScreen;
use crate::components::{Avatar, choice, choices, muted_line, page_field};
use crate::mail::AccountState;
use crate::theme::{self, StyledText as _, TextRole};
""",
    before=[root.cut("const MIB")],
    methods=[
        shown(accounts.cut("    fn downloads(")),
        shown(accounts.cut("    fn categories(")),
        shown(accounts.cut("    fn junk(")),
        accounts.cut("    fn junk_switches("),
        accounts.cut("    fn junk_table("),
    ],
    after=[accounts.cut("fn heading("), accounts.cut("fn setting(")],
)

accounts.swap(
    [
        ("use engine::{AccountId, Category, DEFAULT_MAX_BODY, LEARN_FROM, Protocol};", "use engine::AccountId;"),
        (
            "use super::{Check, MIB, SettingsEvent, SettingsScreen, on_screen};",
            "use super::controls::on_screen;\nuse super::{Check, SettingsEvent, SettingsScreen};",
        ),
        ("address_line, choice, choices, muted_line", "address_line, muted_line"),
    ]
)
accounts.save()

identities = Source(DIR / "identities.rs")
identities.swap(
    [
        (
            "use super::{Section, SettingsScreen, form_buttons, labelled, on_screen};",
            "use super::SettingsScreen;\nuse super::controls::{Section, form_buttons, labelled, on_screen};",
        )
    ]
)
identities.save()

update.swap(
    [
        ("use engine::{Settings, UpdateChannel};", "use engine::UpdateChannel;"),
        ("use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};\n", ""),
        ("use gpui_kit::component::switch::Switch;\n", ""),
        (
            "use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};",
            "use gpui_kit::component::WindowExt as _;",
        ),
        ("AsyncApp, Context, Entity,", "AsyncApp, Entity,"),
        ("use crate::settings::{self, Field, Section, SettingsScreen};", "use crate::settings;"),
        ("    use crate::settings::Area;", "    use crate::settings::{Area, SettingsScreen};"),
        ("\nconst RESTART:", "\npub(crate) const RESTART:"),
        ("\nconst PACKAGE_MANAGER:", "\npub(crate) const PACKAGE_MANAGER:"),
        ("\nfn channel(", "\npub(crate) fn channel("),
        ("    fn busy(", "    pub(crate) fn busy("),
        ("\nfn headline(", "\npub(crate) fn headline("),
        ("pub(crate) struct Updates {\n    state:", "pub(crate) struct Updates {\n    pub(crate) state:"),
        ("\nfn check_now(", "\npub(crate) fn check_now("),
        ("\nfn channel_switched(", "\npub(crate) fn channel_switched("),
        ("\nfn restart(", "\npub(crate) fn restart("),
    ]
)
update.save()

USES = re.compile(r"mod accounts;.*?(?=\nactions!)", re.S)
text = "\n".join(root.lines)
text = USES.sub(
    lambda _: """mod about;
mod accounts;
mod agents;
mod appearance;
mod compose;
mod contacts;
mod controls;
mod encryption;
mod identities;
mod inbox;
mod notifications;

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use engine::{AccountId, Appearance, Category, Density, Settings, UpdateChannel};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Global,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _, Window, actions, div,
    prelude::FluentBuilder as _,
};
use mail_pgp::PublicKey;
use mail_smime::Certificate;

use crate::account_trouble::Fix;
use crate::mail::Mail;
use crate::openpgp::ContactKey;
use crate::theme::{self, StyledText as _, TextRole};

pub(crate) use controls::{fingerprint, segment};
""",
    text,
    count=1,
)
root.lines = text.split("\n")
root.swap(
    [
        (
            """//! Settings (#26, #263): one view per area, shown in the sheet while the sidebar lists the
//! areas. Each section is a label column beside a panel of controls (docs/DESIGN.md, "Settings").
//! Every control saves itself and says so; `accounts` lists the accounts, whose edits get a page of
//! their own. The
//! notification switches are the tray menu's, kept with the notification queue (#22).
""",
            """//! Settings (#26, #263): one view per area, shown in the sheet while the sidebar lists the
//! areas. Each section is a label column beside a panel of controls (docs/DESIGN.md, "Settings").
//! Every control saves itself and says so. This file has the screen, the areas and saving; each
//! area has a file of its own, and `controls` what they share.
""",
        ),
        ("    import: Option<Import>,", "    import: Option<encryption::Import>,"),
        ("    export: Option<Export>,", "    export: Option<encryption::Export>,"),
        ("    pkcs12: Option<Pkcs12Import>,", "    pkcs12: Option<encryption::Pkcs12Import>,"),
        (
            "    use super::*;",
            "    use engine::Acceptance;\n\n"
            "    use super::controls::spaced;\n    use super::encryption::key_note;\n    use super::*;",
        ),
    ]
)
root.save()

FEATURES = pathlib.Path("docs/FEATURES.md")
FEATURES.write_text(
    swap(
        FEATURES.read_text(),
        [
            ("`crates/app/src/settings.rs` `junk`", "`crates/app/src/settings/inbox.rs` `junk`"),
            ("`crates/app/src/settings/accounts.rs` `categories`", "`crates/app/src/settings/inbox.rs` `categories`"),
            ("`public_keys`, `crates/app/src/settings.rs`", "`public_keys`, `crates/app/src/settings/encryption.rs`"),
            (
                "`crates/app/src/settings.rs` `smime_groups`",
                "`crates/app/src/settings/encryption.rs` `smime_sections`",
            ),
            (
                "`MailboxAccess`, `crates/app/src/settings.rs`",
                "`MailboxAccess`, `crates/app/src/settings/agents.rs`",
            ),
            (
                "`about_section` `check_and_tell`",
                "`check_and_tell`, `crates/app/src/settings/about.rs` `updates`",
            ),
        ],
    )
)
