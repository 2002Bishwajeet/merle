//! What the user can change in Settings (SPEC §3.1, §3.6, §3.7), kept in the store.

use std::ops::Range;
use std::time::SystemTime;

use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _};

use crate::{AccountId, Category, DEFAULT_MAX_BODY, MailboxRole, TabRefused, holds_junk};

/// Light, dark or the blue-tinted dusk, or light or dark as the OS has it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
    /// An alternative dark set with more separation between surfaces. Never chosen by `System`.
    Dusk,
}

/// How much of each message the list shows (docs/DESIGN.md, "List row").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Density {
    /// Two lines beside the avatar, about 84 px: sender and time, then subject and a muted snippet.
    #[default]
    Comfortable,
    /// One line, about 36 px.
    Compact,
}

/// The one accent colour, for the unread dot and the primary action.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Accent {
    #[default]
    Blue,
    Green,
    Orange,
}

/// The language a message's spelling is checked in while it is written, if it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SpellCheck {
    #[default]
    System,
    Off,
    /// The system's name for one of its dictionaries, such as `en_GB`.
    Language(String),
}

impl SpellCheck {
    /// The name it is stored under.
    pub fn key(&self) -> &str {
        match self {
            SpellCheck::System => "system",
            SpellCheck::Off => "off",
            SpellCheck::Language(language) => language,
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "system" => SpellCheck::System,
            "off" => SpellCheck::Off,
            language => SpellCheck::Language(language.to_owned()),
        }
    }
}

/// Which releases Merle updates to (docs/RELEASING.md, "Channels and versions"), from the most
/// stable to the least. Each offers its own releases and those of the channels before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UpdateChannel {
    Stable,
    /// Alphas a person picked for testers.
    Beta,
    /// Built from `main` as changes land.
    Alpha,
}

/// How large the app's text, rows and mail are (docs/DESIGN.md, "Settings").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TextSize {
    Smaller,
    #[default]
    Default,
    Larger,
    Large,
    Largest,
}

/// Where a new message is written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ComposePlace {
    #[default]
    Beside,
    RightCorner,
    Large,
    InReader,
}

/// The bottom corner the compose panel was last dropped in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ComposeCorner {
    #[default]
    Left,
    Right,
}

/// Where a reply is written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReplyPlace {
    #[default]
    UnderMessage,
    Panel,
}

/// What a notification of new mail says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NotifyShows {
    #[default]
    SenderAndSubject,
    SenderOnly,
    OnlyThatMailCame,
}

/// Which of an account's new mail is notified.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NotifyMail {
    #[default]
    All,
    Primary,
    Nothing,
}

/// Which mail makes a sound.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NotifySound {
    /// Mail from people.
    #[default]
    People,
    All,
    Never,
}

/// Which unread mail the number on the app's icon counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IconNumber {
    Primary,
    #[default]
    All,
    None,
}

/// Which senders' photos are shown, and so who is asked for them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SenderPhotos {
    /// Only a photo inside a key the user has; nobody is asked.
    #[default]
    KeysOnly,
    /// Also ask Gravatar about people the user has written to.
    WrittenTo,
    /// Also ask Gravatar about everyone.
    Everyone,
}

macro_rules! keyed {
    ($type:ty { $($variant:ident => $key:literal),+ $(,)? }) => {
        impl $type {
            pub const ALL: &[$type] = &[$(<$type>::$variant),+];

            /// The name the store keeps it under.
            pub fn key(self) -> &'static str {
                match self {
                    $(<$type>::$variant => $key),+
                }
            }

            pub fn from_key(key: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|value| value.key() == key)
            }
        }
    };
}

keyed!(Appearance { System => "system", Light => "light", Dark => "dark", Dusk => "dusk" });
keyed!(Density { Comfortable => "comfortable", Compact => "compact" });
keyed!(Accent { Blue => "blue", Green => "green", Orange => "orange" });
keyed!(TextSize {
    Smaller => "smaller",
    Default => "default",
    Larger => "larger",
    Large => "large",
    Largest => "largest",
});
keyed!(ComposePlace { Beside => "beside", RightCorner => "right_corner", Large => "large", InReader => "in_reader" });
keyed!(ComposeCorner { Left => "left", Right => "right" });
keyed!(ReplyPlace { UnderMessage => "under_message", Panel => "panel" });
keyed!(NotifyShows {
    SenderAndSubject => "sender_and_subject",
    SenderOnly => "sender_only",
    OnlyThatMailCame => "only_that_mail_came",
});
keyed!(NotifyMail { All => "all", Primary => "primary", Nothing => "nothing" });
keyed!(NotifySound { People => "people", All => "all", Never => "never" });
keyed!(IconNumber { Primary => "primary", All => "all", None => "none" });
keyed!(SenderPhotos { KeysOnly => "keys_only", WrittenTo => "written_to", Everyone => "everyone" });
keyed!(UpdateChannel { Stable => "stable", Beta => "beta", Alpha => "alpha" });
keyed!(Acceptance { Undecided => "undecided", Rejected => "rejected", Accepted => "accepted", Verified => "verified" });
keyed!(KeyOrigin { Imported => "imported", Autocrypt => "autocrypt", Wkd => "wkd", Keyserver => "keyserver" });
keyed!(AgentAccess { Nothing => "nothing", Read => "read", Draft => "draft", Send => "send" });
keyed!(AgentTool {
    MarkRead => "mark_read",
    MarkUnread => "mark_unread",
    Flag => "flag",
    Unflag => "unflag",
    Move => "move",
    AddKeyword => "add_keyword",
    RemoveKeyword => "remove_keyword",
    Trash => "trash",
});

/// How far agents may go with an account, each level with what those below it allow.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentAccess {
    /// They aren't told that the account is there.
    #[default]
    Nothing,
    /// List, search and read its mail.
    Read,
    /// Also write, revise and discard drafts to the recipient allowlist.
    Draft,
    /// Also ask to send, which the user approves in the app.
    Send,
}

/// A tool through which agents change mail, each off until the user switches it on for an
/// account. Its key is the MCP tool's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentTool {
    MarkRead,
    MarkUnread,
    Flag,
    Unflag,
    /// Moves to another mailbox agents see, or to the Archive mailbox; never into Junk, Sent or Trash.
    Move,
    AddKeyword,
    RemoveKeyword,
    /// Moves to the account's Trash mailbox, never deleting.
    Trash,
}

/// What the user decided about a contact's OpenPGP key, as Thunderbird asks it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Acceptance {
    /// Not decided yet: a key found online isn't used until the user accepts it.
    #[default]
    Undecided,
    Rejected,
    /// Used, without the user having compared its fingerprint.
    Accepted,
    /// Used, and the user compared its fingerprint with its owner, or imported it.
    Verified,
}

impl Acceptance {
    /// Whether mail is encrypted to a key of `origin` the user decided this about: not when
    /// they rejected it, nor when it was found online and they haven't accepted it yet. A key
    /// mail offered in its Autocrypt header is used until the user rejects it.
    pub fn encrypts(self, origin: KeyOrigin) -> bool {
        match self {
            Acceptance::Rejected => false,
            Acceptance::Undecided => !matches!(origin, KeyOrigin::Wkd | KeyOrigin::Keyserver),
            Acceptance::Accepted | Acceptance::Verified => true,
        }
    }
}

/// Where a contact's OpenPGP key came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOrigin {
    Imported,
    /// The Autocrypt header of mail from the address.
    Autocrypt,
    /// The Web Key Directory of the address's domain.
    Wkd,
    /// keys.openpgp.org.
    Keyserver,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The tag of the language the user chose, such as "de" or "pt-BR"; until they do, Merle follows the
    /// system's.
    pub language: Option<String>,
    pub appearance: Appearance,
    pub density: Density,
    pub accent: Accent,
    /// Encrypt outgoing mail when every recipient's key is known.
    pub auto_encrypt: bool,
    /// Look up a recipient's key on their domain (WKD) and keys.openpgp.org when they are added.
    pub find_keys: bool,
    /// New messages are written in plain text, without formatting.
    pub compose_plain: bool,
    pub spell_check: SpellCheck,
    /// The reader downloads a message up to this many bytes; a larger one waits until asked for.
    pub max_body: u64,
    /// Check for a new release once a day, and download it to install on restart.
    pub check_updates: bool,
    /// The channel the user chose; until they do, Merle follows the one its own version is from.
    pub update_channel: Option<UpdateChannel>,
    /// The message list column's width, in pixels at a 16 px rem.
    /// Between `MIN_LIST_WIDTH` and `MAX_LIST_WIDTH`.
    pub list_width: u32,
    /// Buttons and tooltips name their keys.
    pub show_keys: bool,
    pub text_size: TextSize,
    pub compose_place: ComposePlace,
    pub compose_corner: ComposeCorner,
    pub reply_place: ReplyPlace,
    pub notify_shows: NotifyShows,
    pub notify_accounts: NotifyAccounts,
    pub notify_sound: NotifySound,
    pub icon_number: IconNumber,
    pub quiet_hours: bool,
    /// When quiet hours start and end, in minutes of the day, below 1440.
    pub quiet_from: u16,
    pub quiet_to: u16,
    /// Quiet all day on Saturday and Sunday.
    pub quiet_weekends: bool,
    /// Load remote content in every message by itself, instead of asking for each. Only the app's reader
    /// follows it.
    pub load_pictures: bool,
    pub sender_photos: SenderPhotos,
    /// Ask a company's own domain for its logo.
    pub company_logos: bool,
    pub junk: Junk,
    pub categories: Categories,
    pub agents: Agents,
}

impl Settings {
    /// Whether new mail of `account` that is filed under `category` is notified. Primary takes in
    /// the categories turned off, whose mail is listed there.
    pub fn notifies(&self, account: AccountId, category: Category) -> bool {
        match self.notify_accounts.mail(account) {
            NotifyMail::All => true,
            NotifyMail::Primary => self.categories.listed_in(Category::Primary).contains(&category),
            NotifyMail::Nothing => false,
        }
    }

    /// Whether quiet hours, or a quiet Saturday or Sunday, hold at `now` in `zone`. Quiet hours that
    /// end at the minute they start hold all day.
    pub fn quiet_at(&self, now: SystemTime, zone: &TimeZone) -> bool {
        let Ok(now) = Timestamp::try_from(now) else {
            return false;
        };
        let today = zone.to_datetime(now).date();
        let weekend = matches!(today.weekday(), Weekday::Saturday | Weekday::Sunday);
        let yesterday = today.yesterday().ok();
        (self.quiet_weekends && weekend)
            || (self.quiet_hours
                && yesterday.into_iter().chain([today]).any(|day| {
                    self.quiet_hours_of(day, zone)
                        .is_some_and(|hours| hours.contains(&now))
                }))
    }

    /// The quiet hours that start on `day`. As moments rather than times of day, they end once on the
    /// night the clock goes back over their end.
    fn quiet_hours_of(&self, day: Date, zone: &TimeZone) -> Option<Range<Timestamp>> {
        let overnight = self.quiet_to <= self.quiet_from;
        let last_day = if overnight { day.tomorrow().ok()? } else { day };
        Some(minute_of(day, self.quiet_from, zone)?..minute_of(last_day, self.quiet_to, zone)?)
    }
}

/// The moment `day` is `minute` minutes old by the clock in `zone`.
fn minute_of(day: Date, minute: u16, zone: &TimeZone) -> Option<Timestamp> {
    zone.to_timestamp(time_of(day, minute)?).ok()
}

/// The time `minute` minutes after midnight on `day`.
pub(crate) fn time_of(day: Date, minute: u16) -> Option<DateTime> {
    let midnight = day.to_datetime(Time::midnight());
    midnight.checked_add(i64::from(minute).minutes()).ok()
}

/// The narrowest the message list column goes, in pixels.
pub const MIN_LIST_WIDTH: u32 = 308;
/// The width of the message list column until the user drags it, in pixels.
pub const DEFAULT_LIST_WIDTH: u32 = 392;
/// The widest the message list column goes, in pixels.
pub const MAX_LIST_WIDTH: u32 = 504;

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            appearance: Appearance::default(),
            density: Density::default(),
            accent: Accent::default(),
            auto_encrypt: true,
            find_keys: true,
            compose_plain: false,
            spell_check: SpellCheck::default(),
            max_body: DEFAULT_MAX_BODY,
            check_updates: true,
            update_channel: None,
            list_width: DEFAULT_LIST_WIDTH,
            show_keys: false,
            text_size: TextSize::default(),
            compose_place: ComposePlace::default(),
            compose_corner: ComposeCorner::default(),
            reply_place: ReplyPlace::default(),
            notify_shows: NotifyShows::default(),
            notify_accounts: NotifyAccounts::default(),
            notify_sound: NotifySound::default(),
            icon_number: IconNumber::default(),
            quiet_hours: false,
            quiet_from: 22 * 60,
            quiet_to: 8 * 60,
            quiet_weekends: false,
            load_pictures: false,
            sender_photos: SenderPhotos::default(),
            company_logos: false,
            junk: Junk::default(),
            categories: Categories::default(),
            agents: Agents::default(),
        }
    }
}

/// How junk mail is told from good, per account (#164).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Junk {
    /// Accounts whose new mail the filter that learns from the user doesn't judge.
    pub unfiltered_accounts: Vec<AccountId>,
    /// Accounts whose server's verdict, in the `X-Spam` headers it adds, is trusted.
    pub trusting_accounts: Vec<AccountId>,
}

impl Junk {
    pub fn filters(&self, account: AccountId) -> bool {
        !self.unfiltered_accounts.contains(&account)
    }

    pub fn set_filter(&mut self, account: AccountId, on: bool) {
        set_member(&mut self.unfiltered_accounts, account, !on);
    }

    pub fn trusts_server(&self, account: AccountId) -> bool {
        self.trusting_accounts.contains(&account)
    }

    pub fn trust_server(&mut self, account: AccountId, trusted: bool) {
        set_member(&mut self.trusting_accounts, account, trusted);
    }

    /// Drops what was set for `account`, as when it is removed.
    pub fn forget(&mut self, account: AccountId) {
        self.set_filter(account, true);
        self.trust_server(account, false);
    }
}

/// Which new mail is notified, per account: all of it until the user says otherwise.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotifyAccounts {
    pub primary_only: Vec<AccountId>,
    pub nothing: Vec<AccountId>,
}

impl NotifyAccounts {
    pub fn mail(&self, account: AccountId) -> NotifyMail {
        if self.nothing.contains(&account) {
            NotifyMail::Nothing
        } else if self.primary_only.contains(&account) {
            NotifyMail::Primary
        } else {
            NotifyMail::All
        }
    }

    pub fn set(&mut self, account: AccountId, mail: NotifyMail) {
        set_member(&mut self.primary_only, account, mail == NotifyMail::Primary);
        set_member(&mut self.nothing, account, mail == NotifyMail::Nothing);
    }
}

/// A tab over the Inbox, as the user has it. Its rules are the store's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    pub category: Category,
    pub name: String,
    /// Not shown: its mail is listed in Primary, which is never hidden.
    pub hidden: bool,
    /// The model learns from what the user moves here, and files the next ones like it.
    pub learn: bool,
}

/// How the user has the tabs of Inbox mail (#175, #692).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Categories {
    /// In order, Primary first. Which there are and their order change in the store, not by saving
    /// settings.
    pub tabs: Vec<Tab>,
    /// Write each category to the server too, as [`Category::keyword`].
    pub on_server: bool,
}

impl Default for Categories {
    fn default() -> Self {
        let tabs = Category::BUILT_IN.map(|category| Tab {
            category,
            name: category.label().to_owned(),
            hidden: false,
            learn: true,
        });
        Self {
            tabs: tabs.into(),
            on_server: false,
        }
    }
}

impl Categories {
    fn tab(&self, category: Category) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.category == category)
    }

    fn tab_mut(&mut self, category: Category) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.category == category)
    }

    pub fn is_on(&self, category: Category) -> bool {
        self.tab(category).is_some_and(|tab| !tab.hidden)
    }

    /// Shows `category`, or with `on` false lists its mail in Primary, which is always on.
    pub fn turn_on(&mut self, category: Category, on: bool) {
        if let Some(tab) = self.tab_mut(category) {
            tab.hidden = !on && category != Category::Primary;
        }
    }

    /// Has the model learn from what the user moves to `category`, or no longer.
    pub fn learn(&mut self, category: Category, on: bool) {
        if let Some(tab) = self.tab_mut(category) {
            tab.learn = on;
        }
    }

    pub fn name(&self, category: Category) -> &str {
        self.tab(category)
            .map_or(category.label(), |tab| tab.name.as_str())
    }

    /// `name` as the tab `category`, or with `None` a new one, may be called. The names compared are
    /// those in `tabs`, so a caller that shows them in another language gives them as shown.
    pub fn free_name(&self, category: Option<Category>, name: &str) -> Result<String, TabRefused> {
        let name = name.trim();
        if name.is_empty() {
            return Err(TabRefused::NoName);
        }
        let used =
            |tab: &&Tab| Some(tab.category) != category && tab.name.to_lowercase() == name.to_lowercase();
        match self.tabs.iter().find(used) {
            Some(tab) => Err(TabRefused::NameUsed(tab.name.clone())),
            None => Ok(name.to_owned()),
        }
    }

    /// Calls `category` `name`, or keeps its name when that is refused.
    pub fn rename(&mut self, category: Category, name: &str) -> Result<(), TabRefused> {
        let name = self.free_name(Some(category), name)?;
        self.tab_mut(category).ok_or(TabRefused::Deleted)?.name = name;
        Ok(())
    }

    /// The categories shown, in order.
    pub fn shown(&self) -> Vec<Category> {
        let shown = self.tabs.iter().filter(|tab| !tab.hidden);
        shown.map(|tab| tab.category).collect()
    }

    /// The categories whose mail the view of `category` lists: its own, and for Primary also those
    /// turned off.
    pub fn listed_in(&self, category: Category) -> Vec<Category> {
        let mut listed = vec![category];
        if category == Category::Primary {
            let hidden = self.tabs.iter().filter(|tab| tab.hidden);
            listed.extend(hidden.map(|tab| tab.category));
        }
        listed
    }
}

/// What agents may do over MCP. Off until the user turns it on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Agents {
    pub enabled: bool,
    /// Agents may attach programs and scripts.
    pub executable_attachments: bool,
    /// The accounts above [`AgentAccess::Nothing`], where every other one is.
    pub accounts: Vec<AccountAccess>,
    /// Accounts the user has given a level above Nothing, who are not asked about again.
    pub agreed_accounts: Vec<AccountId>,
    /// Accounts whose encrypted mail agents may read decrypted.
    pub decrypt_accounts: Vec<AccountId>,
    /// Mailboxes shown or hidden against their default.
    pub mailboxes: Vec<MailboxAccess>,
    /// The recipient allowlist (ADR-0008): the only addresses agents may draft or send to,
    /// lowercased. Empty, they may write to no one. Only the user adds to it, in the app.
    pub recipients: Vec<String>,
    /// The tools agents may change mail with, per account.
    pub tools: Vec<ToolAccess>,
}

/// How far agents may go with one account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountAccess {
    pub account: AccountId,
    pub access: AgentAccess,
}

/// A tool agents may use on an account's mail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolAccess {
    pub account: AccountId,
    pub tool: AgentTool,
}

/// A mailbox agents see, or don't, whatever its role would have them do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailboxAccess {
    pub account: AccountId,
    pub mailbox: String,
    pub visible: bool,
}

impl Agents {
    /// The level the user gave `account`, which counts only while agents are on.
    pub fn access(&self, account: AccountId) -> AgentAccess {
        self.accounts
            .iter()
            .find(|given| given.account == account)
            .map_or(AgentAccess::Nothing, |given| given.access)
    }

    /// Whether agents may go as far as `access` with `account` now.
    pub fn allows(&self, account: AccountId, access: AgentAccess) -> bool {
        self.enabled && self.access(account) >= access
    }

    /// The furthest agents may go with any account now.
    pub fn highest_access(&self) -> AgentAccess {
        let given = self.accounts.iter().filter(|_| self.enabled);
        given.map(|given| given.access).max().unwrap_or_default()
    }

    /// Gives `account` the level `access`. Below Draft its change tools go off, and to or from
    /// Nothing also its decryption and the mailboxes shown against their default, so that no later
    /// level brings them back. A mailbox the user hid stays hidden.
    pub fn set_access(&mut self, account: AccountId, access: AgentAccess) {
        let before = self.access(account);
        let closed = before == AgentAccess::Nothing || access == AgentAccess::Nothing;
        if closed || (access != before && access < AgentAccess::Draft) {
            self.tools.retain(|kept| kept.account != account);
        }
        if closed {
            self.allow_decryption(account, false);
            self.mailboxes
                .retain(|kept| kept.account != account || !kept.visible);
        }
        self.accounts.retain(|given| given.account != account);
        if access > AgentAccess::Nothing {
            self.accounts.push(AccountAccess { account, access });
            set_member(&mut self.agreed_accounts, account, true);
        }
    }

    pub fn sees_account(&self, account: AccountId) -> bool {
        self.allows(account, AgentAccess::Read)
    }

    pub fn sees_mailbox(&self, account: AccountId, mailbox: &str, role: Option<MailboxRole>) -> bool {
        self.sees_account(account) && self.shows_mailbox(account, mailbox, role)
    }

    /// Whether `mailbox` is among those agents see once they see its account. Junk and Trash are
    /// hidden unless the user shows them: junk is where injected instructions hide.
    pub fn shows_mailbox(&self, account: AccountId, mailbox: &str, role: Option<MailboxRole>) -> bool {
        self.mailboxes
            .iter()
            .find(|access| access.account == account && access.mailbox == mailbox)
            .map_or(
                role != Some(MailboxRole::Trash) && !holds_junk(mailbox, role),
                |access| access.visible,
            )
    }

    pub fn decrypts(&self, account: AccountId) -> bool {
        self.sees_account(account) && self.decrypt_accounts.contains(&account)
    }

    pub fn allow_decryption(&mut self, account: AccountId, allowed: bool) {
        set_member(&mut self.decrypt_accounts, account, allowed);
    }

    pub fn show_mailbox(&mut self, account: AccountId, mailbox: &str, visible: bool) {
        self.mailboxes
            .retain(|access| access.account != account || access.mailbox != mailbox);
        self.mailboxes.push(MailboxAccess {
            account,
            mailbox: mailbox.to_owned(),
            visible,
        });
    }

    pub fn allows_recipient(&self, email: &str) -> bool {
        let email = email.trim().to_lowercase();
        self.recipients.contains(&email)
    }

    pub fn allow_recipient(&mut self, email: &str, allowed: bool) {
        let email = email.trim().to_lowercase();
        self.recipients.retain(|kept| *kept != email);
        if allowed {
            self.recipients.push(email);
        }
    }

    pub fn allows_tool(&self, account: AccountId, tool: AgentTool) -> bool {
        self.sees_account(account) && self.tools.contains(&ToolAccess { account, tool })
    }

    pub fn allow_tool(&mut self, account: AccountId, tool: AgentTool, allowed: bool) {
        let access = ToolAccess { account, tool };
        self.tools.retain(|&kept| kept != access);
        if allowed {
            self.tools.push(access);
        }
    }

    /// Drops what was set for `account`, as when it is removed.
    pub fn forget(&mut self, account: AccountId) {
        self.accounts.retain(|given| given.account != account);
        self.agreed_accounts.retain(|&agreed| agreed != account);
        self.decrypt_accounts.retain(|&allowed| allowed != account);
        self.mailboxes.retain(|access| access.account != account);
        self.tools.retain(|access| access.account != account);
    }
}

fn set_member(set: &mut Vec<AccountId>, account: AccountId, member: bool) {
    set.retain(|&other| other != account);
    if member {
        set.push(account);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADA: AccountId = AccountId(1);

    #[test]
    fn turning_agents_on_shows_only_the_accounts_already_agreed_to() {
        let grace = AccountId(2);
        let mut agents = Agents::default();
        agents.set_access(ADA, AgentAccess::Read);
        agents.enabled = true;
        let on = (agents.sees_account(ADA), agents.sees_account(grace));
        agents.set_access(ADA, AgentAccess::Nothing);
        let kept = agents.agreed_accounts.clone();
        agents.forget(ADA);
        assert_eq!(
            (on, kept, agents.agreed_accounts),
            ((true, false), vec![ADA], vec![])
        );
    }

    /// Agents on, with Ada's account and account 2 open to read.
    fn enabled() -> Agents {
        let mut agents = Agents {
            enabled: true,
            ..Agents::default()
        };
        agents.set_access(ADA, AgentAccess::Read);
        agents.set_access(AccountId(2), AgentAccess::Read);
        agents
    }

    #[test]
    fn junk_is_filtered_and_the_server_not_trusted_until_changed_per_account() {
        let mut junk = Junk::default();
        let before = (junk.filters(ADA), junk.trusts_server(ADA));
        junk.set_filter(ADA, false);
        junk.trust_server(ADA, true);
        let after = (junk.filters(ADA), junk.trusts_server(ADA));
        let other = (junk.filters(AccountId(2)), junk.trusts_server(AccountId(2)));
        junk.forget(ADA);
        assert_eq!(
            (before, after, other, junk),
            ((true, false), (false, true), (true, false), Junk::default())
        );
    }

    #[test]
    fn a_category_turned_off_is_listed_in_primary_and_primary_stays_on() {
        let mut categories = Categories::default();
        categories.turn_on(Category::Social, false);
        categories.turn_on(Category::Primary, false);
        assert_eq!(
            (
                categories.shown(),
                categories.listed_in(Category::Primary),
                categories.listed_in(Category::Forums)
            ),
            (
                vec![
                    Category::Primary,
                    Category::Updates,
                    Category::Promotions,
                    Category::Forums
                ],
                vec![Category::Primary, Category::Social],
                vec![Category::Forums]
            )
        );
        categories.turn_on(Category::Social, true);
        assert_eq!(categories, Categories::default());
    }

    #[test]
    fn a_tab_keeps_its_name_when_the_new_one_is_empty_or_another_tabs() {
        let mut categories = Categories::default();
        categories.rename(Category::Forums, " Lists ").unwrap();
        assert_eq!(
            [
                categories.rename(Category::Forums, "  "),
                categories.rename(Category::Forums, "SOCIAL"),
                categories.rename(Category::Forums, "lists"),
                categories.rename(Category::Own(1), "Choir"),
            ],
            [
                Err(TabRefused::NoName),
                Err(TabRefused::NameUsed("Social".into())),
                Ok(()),
                Err(TabRefused::Deleted),
            ]
        );
        assert_eq!(categories.name(Category::Forums), "lists");
    }

    #[test]
    fn agents_see_nothing_until_enabled() {
        let mut agents = enabled();
        agents.enabled = false;
        assert_eq!(
            (
                agents.sees_mailbox(ADA, "INBOX", Some(MailboxRole::Inbox)),
                agents.highest_access()
            ),
            (false, AgentAccess::Nothing)
        );
    }

    #[test]
    fn junk_and_trash_are_hidden_by_default() {
        let agents = enabled();
        let seen = [
            (Some(MailboxRole::Inbox), "INBOX"),
            (None, "Projects"),
            (Some(MailboxRole::Junk), "Spam"),
            (Some(MailboxRole::Trash), "Trash"),
        ]
        .map(|(role, name)| agents.sees_mailbox(ADA, name, role));
        assert_eq!(seen, [true, true, false, false]);
    }

    #[test]
    fn a_junk_mailbox_without_a_role_is_hidden_until_shown() {
        let mut agents = enabled();
        let before = agents.sees_mailbox(ADA, "Junk", None);
        agents.show_mailbox(ADA, "Junk", true);
        assert_eq!((before, agents.sees_mailbox(ADA, "Junk", None)), (false, true));
    }

    #[test]
    fn a_mailbox_can_be_shown_or_hidden_against_its_default() {
        let mut agents = enabled();
        agents.show_mailbox(ADA, "Spam", true);
        agents.show_mailbox(ADA, "Projects", false);
        assert_eq!(
            (
                agents.sees_mailbox(ADA, "Spam", Some(MailboxRole::Junk)),
                agents.sees_mailbox(ADA, "Projects", None),
                agents.sees_mailbox(AccountId(2), "Projects", None)
            ),
            (true, false, true)
        );
    }

    #[test]
    fn showing_a_mailbox_again_replaces_the_earlier_choice() {
        let mut agents = enabled();
        agents.show_mailbox(ADA, "Projects", false);
        agents.show_mailbox(ADA, "Projects", true);
        assert_eq!(agents.mailboxes.len(), 1);
    }

    #[test]
    fn an_account_without_a_level_is_closed() {
        let agents = Agents {
            enabled: true,
            ..Agents::default()
        };
        assert_eq!(
            (agents.access(ADA), agents.sees_account(ADA)),
            (AgentAccess::Nothing, false)
        );
    }

    #[test]
    fn each_level_allows_what_those_below_it_do_on_its_own_account() {
        for &level in AgentAccess::ALL {
            let mut agents = enabled();
            agents.set_access(ADA, level);
            let allowed = [AgentAccess::Read, AgentAccess::Draft, AgentAccess::Send]
                .map(|asked| (agents.allows(ADA, asked), agents.allows(AccountId(2), asked)));
            assert_eq!(
                allowed,
                [
                    (level >= AgentAccess::Read, true),
                    (level >= AgentAccess::Draft, false),
                    (level >= AgentAccess::Send, false)
                ],
                "{level:?}"
            );
            assert_eq!(agents.highest_access(), level.max(AgentAccess::Read));
        }
    }

    #[test]
    fn a_level_below_draft_clears_the_change_tools_and_a_higher_one_brings_none_back() {
        let mut agents = enabled();
        agents.set_access(ADA, AgentAccess::Send);
        agents.allow_tool(ADA, AgentTool::Flag, true);
        agents.allow_tool(AccountId(2), AgentTool::Flag, true);
        agents.allow_decryption(ADA, true);
        agents.set_access(ADA, AgentAccess::Draft);
        let at_draft = agents.allows_tool(ADA, AgentTool::Flag);
        agents.set_access(ADA, AgentAccess::Read);
        agents.set_access(ADA, AgentAccess::Send);
        assert_eq!(
            (
                at_draft,
                agents.allows_tool(ADA, AgentTool::Flag),
                agents.allows_tool(AccountId(2), AgentTool::Flag),
                agents.decrypts(ADA)
            ),
            (true, false, true, true)
        );
    }

    #[test]
    fn giving_an_account_the_level_it_has_keeps_its_choices() {
        let mut agents = enabled();
        agents.allow_tool(ADA, AgentTool::Flag, true);
        agents.set_access(ADA, AgentAccess::Read);
        assert!(agents.allows_tool(ADA, AgentTool::Flag));
    }

    #[test]
    fn an_account_closed_and_opened_again_gets_nothing_back() {
        let mut agents = enabled();
        let allow_all = |agents: &mut Agents| {
            agents.allow_tool(ADA, AgentTool::Trash, true);
            agents.allow_decryption(ADA, true);
            agents.show_mailbox(ADA, "Junk", true);
            agents.show_mailbox(ADA, "Trash", true);
            agents.show_mailbox(ADA, "Private", false);
        };
        let allowed = |agents: &Agents| {
            (
                agents.allows_tool(ADA, AgentTool::Trash),
                agents.decrypts(ADA),
                [
                    ("INBOX", None),
                    ("Junk", None),
                    ("Trash", Some(MailboxRole::Trash)),
                    ("Private", None),
                ]
                .map(|(name, role)| agents.sees_mailbox(ADA, name, role)),
            )
        };
        allow_all(&mut agents);
        let open = allowed(&agents);
        agents.set_access(ADA, AgentAccess::Nothing);
        let closed = allowed(&agents);
        allow_all(&mut agents);
        agents.set_access(ADA, AgentAccess::Send);
        assert_eq!(
            [open, closed, allowed(&agents)],
            [
                (true, true, [true, true, true, false]),
                (false, false, [false; 4]),
                (false, false, [true, false, false, false])
            ]
        );
    }

    #[test]
    fn decryption_is_off_until_allowed_per_account() {
        let mut agents = enabled();
        agents.allow_decryption(ADA, true);
        assert_eq!(
            (agents.decrypts(ADA), agents.decrypts(AccountId(2))),
            (true, false)
        );
    }

    #[test]
    fn forgetting_an_account_drops_its_choices_and_its_agreement() {
        let mut agents = enabled();
        agents.allow_decryption(ADA, true);
        agents.show_mailbox(ADA, "Spam", true);
        agents.allow_tool(ADA, AgentTool::Trash, true);
        agents.forget(ADA);
        let mut others = Agents {
            enabled: true,
            ..Agents::default()
        };
        others.set_access(AccountId(2), AgentAccess::Read);
        assert_eq!(agents, others);
    }

    #[test]
    fn the_recipient_allowlist_is_empty_by_default() {
        assert!(!enabled().allows_recipient("bob@example.com"));
    }

    #[test]
    fn the_recipient_allowlist_ignores_case() {
        let mut agents = enabled();
        agents.allow_recipient(" Bob@Example.com ", true);
        assert_eq!(
            (
                agents.allows_recipient("bob@example.COM"),
                agents.allows_recipient("eve@example.com"),
                agents.recipients.clone()
            ),
            (true, false, vec!["bob@example.com".to_owned()])
        );
    }

    #[test]
    fn the_recipient_allowlist_keeps_an_address_once_and_drops_it() {
        let mut agents = enabled();
        agents.allow_recipient("bob@example.com", true);
        agents.allow_recipient("BOB@example.com", true);
        let kept = agents.recipients.len();
        agents.allow_recipient("Bob@example.com", false);
        assert_eq!((kept, agents.allows_recipient("bob@example.com")), (1, false));
    }

    #[test]
    fn agent_tools_are_off_until_switched_on_per_account() {
        let mut agents = enabled();
        let off = AgentTool::ALL.iter().any(|&tool| agents.allows_tool(ADA, tool));
        agents.allow_tool(ADA, AgentTool::MarkRead, true);
        agents.allow_tool(ADA, AgentTool::MarkRead, true);
        assert_eq!(
            (
                off,
                agents.allows_tool(ADA, AgentTool::MarkRead),
                agents.allows_tool(ADA, AgentTool::Trash),
                agents.allows_tool(AccountId(2), AgentTool::MarkRead),
                agents.tools.len()
            ),
            (false, true, false, false, 1)
        );
    }

    #[test]
    fn no_tool_is_allowed_while_agents_are_off() {
        let mut agents = enabled();
        agents.allow_tool(ADA, AgentTool::Flag, true);
        agents.enabled = false;
        assert!(!agents.allows_tool(ADA, AgentTool::Flag));
    }

    #[test]
    fn auto_encrypt_is_on_by_default() {
        assert!(Settings::default().auto_encrypt);
    }

    #[test]
    fn every_choice_reads_back_from_its_key() {
        assert!(
            Appearance::ALL
                .iter()
                .all(|&value| Appearance::from_key(value.key()) == Some(value))
                && Density::ALL
                    .iter()
                    .all(|&value| Density::from_key(value.key()) == Some(value))
                && Accent::ALL
                    .iter()
                    .all(|&value| Accent::from_key(value.key()) == Some(value))
                && AgentTool::ALL
                    .iter()
                    .all(|&value| AgentTool::from_key(value.key()) == Some(value))
        );
    }
}
