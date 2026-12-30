//! A field for one kind of rule of a tab: the rules as chips and the one being typed after them. It
//! becomes a chip at a comma, on Return and when the field loses focus, and Backspace in the empty field
//! removes the last one. `From` offers the contacts that start with what is typed.

use engine::{Address, TabRefused, TabRule};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Backspace, Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, div,
};

use crate::components::{Avatar, Hint, Hinted as _};
use crate::mail::Mail;
use crate::reasons::said;
use crate::recipients::{suggestions, under_field};
use crate::settings::controls::failed_line;
use crate::theme::{self, StyledText as _, TextRole};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    From,
    Subject,
    List,
}

impl Kind {
    pub(super) const ALL: [Kind; 3] = [Self::From, Self::Subject, Self::List];

    fn id(self) -> &'static str {
        match self {
            Self::From => "rule-from",
            Self::Subject => "rule-subject",
            Self::List => "rule-list",
        }
    }

    fn label(self) -> SharedString {
        match self {
            Self::From => text!("tab_editor.from"),
            Self::Subject => text!("tab_editor.subject"),
            Self::List => text!("tab_editor.mailing_list"),
        }
    }

    fn of(rule: &TabRule) -> (Kind, &str) {
        match rule {
            TabRule::From(value) => (Self::From, value),
            TabRule::Subject(value) => (Self::Subject, value),
            TabRule::List(value) => (Self::List, value),
        }
    }

    /// The rule `typed` says. A name is no rule: only an address or a domain finds a sender.
    fn rule(self, typed: &str) -> Result<TabRule, TabRefused> {
        let typed = typed.trim().to_owned();
        match self {
            Self::From if !typed.contains(['@', '.']) => Err(TabRefused::BadRule(typed)),
            Self::From => TabRule::From(typed).tidied(),
            Self::Subject => TabRule::Subject(typed).tidied(),
            Self::List => TabRule::List(typed).tidied(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RuleFieldEvent {
    /// A rule was added or removed.
    Changed,
    Typed,
}

struct Chip {
    rule: TabRule,
    /// Who the address is, if it is a contact's.
    name: Option<String>,
}

pub(super) struct RuleField {
    kind: Kind,
    mail: Entity<Mail>,
    chips: Vec<Chip>,
    input: Entity<InputState>,
    suggestions: Vec<Address>,
    /// What was typed when `suggestions` were looked up.
    offered_for: String,
    /// The suggestion Return takes in place of what is typed.
    selected: Option<usize>,
    /// What was typed when it was no rule or the last change wasn't saved, and why. It stands until
    /// something else is typed.
    refused: Option<(SharedString, SharedString)>,
    _typing: Subscription,
}

impl EventEmitter<RuleFieldEvent> for RuleField {}

impl RuleField {
    pub(super) fn new(
        kind: Kind,
        rules: &[TabRule],
        mail: Entity<Mail>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(text!("tab_editor.add_rule")));
        let typing = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => this.typed(window, cx),
                InputEvent::PressEnter { .. } => this.finish(window, cx),
                InputEvent::Blur => {
                    this.selected = None;
                    this.finish(window, cx);
                    this.suggestions.clear();
                }
                InputEvent::Focus => {}
            }
            cx.notify();
        });
        let mut field = Self {
            kind,
            mail,
            chips: Vec::new(),
            input,
            suggestions: Vec::new(),
            offered_for: String::new(),
            selected: None,
            refused: None,
            _typing: typing,
        };
        field.show(rules, None, cx);
        field
    }

    /// Shows those of `rules` that are of the field's kind, and why others weren't saved.
    pub(super) fn show(&mut self, rules: &[TabRule], refused: Option<SharedString>, cx: &mut Context<Self>) {
        let of_kind = rules.iter().filter(|rule| self.takes(rule));
        self.chips = of_kind.map(|rule| self.chip(rule.clone(), cx)).collect();
        self.refused = refused.map(|why| (self.input.read(cx).value(), why));
        cx.notify();
    }

    pub(super) fn rules(&self) -> impl Iterator<Item = &TabRule> {
        self.chips.iter().map(|chip| &chip.rule)
    }

    /// The rule being typed, once it is one.
    pub(super) fn typed_rule(&self, cx: &App) -> Option<TabRule> {
        self.kind.rule(&self.input.read(cx).value()).ok()
    }

    /// Whether the field is where `rule` stands.
    pub(super) fn takes(&self, rule: &TabRule) -> bool {
        Kind::of(rule).0 == self.kind
    }

    fn chip(&self, rule: TabRule, cx: &App) -> Chip {
        let name = match &rule {
            TabRule::From(from) if from.contains('@') => {
                let contact = self.mail.read(cx).store().contact(from);
                contact.ok().flatten().and_then(|contact| contact.name)
            }
            _ => None,
        };
        Chip { rule, name }
    }

    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value();
        if let Some((before, _)) = typed.split_once([',', '\n']) {
            if before.trim() != self.offered_for {
                self.selected = None;
            }
            self.finish(window, cx);
            return;
        }
        self.offer(typed.trim(), cx);
        cx.emit(RuleFieldEvent::Typed);
    }

    fn offer(&mut self, typed: &str, cx: &App) {
        if self.kind != Kind::From || typed.is_empty() {
            self.suggestions.clear();
            self.selected = None;
            return;
        }
        let mut suggestions = self.mail.read(cx).suggest(typed);
        suggestions.retain(|address| !self.has(&TabRule::From(address.email.to_lowercase())));
        self.suggestions = suggestions;
        typed.clone_into(&mut self.offered_for);
        // A whole address or a domain is taken as it is typed.
        let names = !self.suggestions.is_empty() && !typed.contains(['@', '.']);
        self.selected = names.then_some(0);
    }

    fn has(&self, rule: &TabRule) -> bool {
        self.chips.iter().any(|chip| chip.rule == *rule)
    }

    /// Makes chips of what is typed, but for what is no rule, which stays with the reason.
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(selected) = self.selected {
            return self.accept(selected, window, cx);
        }
        let typed = self.input.read(cx).value();
        let pieces = typed.split([',', '\n']).map(str::trim);
        let mut left = Vec::new();
        let (mut added, mut refused) = (false, None);
        for piece in pieces.filter(|piece| !piece.is_empty()) {
            match self.kind.rule(piece) {
                Ok(rule) if self.has(&rule) => {}
                Ok(rule) => {
                    self.chips.push(self.chip(rule, cx));
                    added = true;
                }
                Err(why) => {
                    refused = Some(said(why).into());
                    left.push(piece);
                }
            }
        }
        let left = SharedString::from(left.join(" "));
        self.refused = refused.map(|why| (left.clone(), why));
        if left != typed {
            self.input
                .update(cx, |input, cx| input.set_value(left, window, cx));
        }
        self.suggestions.clear();
        if added {
            cx.emit(RuleFieldEvent::Changed);
        }
        cx.notify();
    }

    /// Takes the suggestion at `index` in place of what is typed, up to the first comma.
    fn accept(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = None;
        let Some(address) = self.suggestions.get(index) else {
            return;
        };
        let typed = self.input.read(cx).value();
        let rest = typed.find([',', '\n']).map_or("", |at| &typed[at..]);
        let accepted = format!("{}{rest}", address.email);
        self.input
            .update(cx, |input, cx| input.set_value(accepted, window, cx));
        self.finish(window, cx);
    }

    fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.chips.len() {
            self.chips.remove(index);
            cx.emit(RuleFieldEvent::Changed);
            cx.notify();
        }
    }

    fn remove_last(&mut self, cx: &mut Context<Self>) {
        if self.input.read(cx).value().is_empty() && !self.chips.is_empty() {
            cx.stop_propagation();
            self.remove(self.chips.len() - 1, cx);
        }
    }

    fn move_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.suggestions.len();
        if count == 0 {
            return;
        }
        cx.stop_propagation();
        self.selected = Some(match (self.selected, down) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
        });
        cx.notify();
    }

    fn render_chip(&self, index: usize, chip: &Chip, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (_, value) = Kind::of(&chip.rule);
        let shown = SharedString::from(chip.name.clone().unwrap_or_else(|| value.to_owned()));
        let (height, avatar) = theme::rule_chip();
        let person = value.contains('@') && self.kind == Kind::From;
        let remove = text!("tab_editor.remove_rule", rule = value);
        let id = self.kind.id();
        h_flex()
            .id(SharedString::from(format!("{id}-chip-{index}")))
            .test_support()
            .aria_label(shown.clone())
            .max_w_full()
            .h(height)
            .pl(if person { space.xs } else { space.sm })
            .pr(space.xxs)
            .gap(space.xs)
            .rounded(theme.radius_full())
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_role(TextRole::List)
            .children(person.then(|| Avatar::new(&shown, value).diameter(avatar)))
            .child(div().min_w_0().truncate().child(shown))
            .child(
                Button::new(SharedString::from(format!("{id}-remove-{index}")))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Close))
                    .accessibility_label(remove.clone())
                    .hint(Hint::new(remove), cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.remove(index, cx))),
            )
    }
}

impl Render for RuleField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = SharedString::from(self.kind.id());
        let focused = self.input.focus_handle(cx).is_focused(window);
        let offered = (focused && !self.suggestions.is_empty())
            .then(|| suggestions(&id, &self.suggestions, self.selected, Self::accept, cx));
        let chips: Vec<_> = self
            .chips
            .iter()
            .enumerate()
            .map(|(index, chip)| self.render_chip(index, chip, cx))
            .collect();
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let typed = self.input.read(cx).value();
        let refused = self.refused.as_ref().filter(|(text, _)| *text == typed);
        let refused = refused.map(|(_, why)| why.clone());
        let edge = match (refused.is_some(), focused) {
            (true, _) => theme.danger,
            (false, true) => theme.primary,
            (false, false) => theme.muted,
        };
        let label = self.kind.label();
        let label_width = theme::rule_label_width()
            .to_pixels(window.rem_size())
            .max(theme::widest_label(Kind::ALL.map(Kind::label), window));
        let ring = theme::accounts::field_ring();
        let field = h_flex()
            .id(id.clone())
            .test_support()
            .relative()
            .w_full()
            .min_h(theme::form_control_height())
            .flex_wrap()
            .gap(space.xs)
            .p(space.xs - ring)
            .rounded(theme::accounts::control_radius())
            .border(ring)
            .border_color(edge)
            .bg(theme.muted)
            .capture_action(cx.listener(|this, _: &Backspace, _, cx| this.remove_last(cx)))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_selection(false, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_selection(true, cx)))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                if this.selected.is_some() {
                    cx.stop_propagation();
                    this.finish(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                if !this.suggestions.is_empty() {
                    cx.stop_propagation();
                    this.suggestions.clear();
                    this.selected = None;
                    cx.notify();
                }
            }))
            .children(chips)
            .child(
                div().flex_1().min_w(theme::rule_input_width()).child(
                    Input::new(&self.input)
                        .appearance(false)
                        .aria_label(label.clone()),
                ),
            )
            .children(offered.map(|list| under_field(list, space.xs)));
        h_flex()
            .w_full()
            .items_start()
            .gap(space.md)
            .child(
                h_flex()
                    .flex_none()
                    .w(label_width)
                    .h(theme::form_control_height())
                    .text_role(TextRole::List)
                    .child(label),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space.xs)
                    .child(field)
                    .children(refused.map(|refused| failed_line(&id, &refused, cx))),
            )
    }
}
