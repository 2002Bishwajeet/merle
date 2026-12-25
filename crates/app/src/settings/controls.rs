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

impl SettingsScreen {
    /// A segmented control choosing one of `options` (value, label, element id) for a setting
    /// read by `current` and written by `set`.
    pub(super) fn segmented<T: Copy + PartialEq + 'static>(
        &self,
        group: &'static str,
        current: impl Fn(&Settings) -> T,
        options: impl IntoIterator<Item = (T, &'static str, String)>,
        set: fn(&mut Settings, T),
        cx: &Context<Self>,
    ) -> ButtonGroup {
        let chosen = current(self.mail.read(cx).settings());
        ButtonGroup::new(group)
            .outline()
            .children(options.into_iter().map(|(value, label, id)| {
                segment(id, label, value == chosen, cx).on_click(
                    cx.listener(move |this, _, _, cx| this.save(|settings| set(settings, value), cx)),
                )
            }))
    }

    /// A 28×16 switch for a setting, `cta` when on, that saves itself.
    pub(super) fn toggle(
        &self,
        id: impl Into<SharedString>,
        on: bool,
        enabled: bool,
        set: impl Fn(&mut Settings, bool) + 'static,
        cx: &Context<Self>,
    ) -> Switch {
        Switch::new(id.into())
            .small()
            .checked(on)
            .disabled(!enabled)
            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                this.save(|settings| set(settings, on), cx);
            }))
    }
}

/// A row of a settings view: a label column (16/500 title, 14 px `mute` description) beside a
/// panel of controls on `field` (docs/DESIGN.md, "Settings").
#[derive(IntoElement)]
pub(crate) struct Section {
    title: SharedString,
    description: Option<SharedString>,
    children: Vec<AnyElement>,
}

impl Section {
    pub(crate) fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            description: None,
            children: Vec::new(),
        }
    }

    pub(crate) fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub(crate) fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }
}

impl RenderOnce for Section {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let stacked = theme::one_pane(window);
        let section = if stacked {
            v_flex().gap(space.md)
        } else {
            h_flex().items_start().gap(space.xl)
        };
        section
            .w_full()
            .child(
                v_flex()
                    .id(SharedString::from(format!("label/{}", self.title)))
                    .test_support()
                    .when(!stacked, |label| {
                        label.w(theme::settings_label_width()).flex_shrink_0()
                    })
                    .gap(space.xs)
                    .child(div().text_role(TextRole::SectionTitle).child(self.title.clone()))
                    .children(self.description.map(|description| {
                        div()
                            .text_role(TextRole::List)
                            .text_color(theme.muted_foreground)
                            .child(description)
                    })),
            )
            .child(
                v_flex()
                    .id(SharedString::from(format!("panel/{}", self.title)))
                    .test_support()
                    .map(|panel| if stacked { panel.w_full() } else { panel.flex_1() })
                    .min_w_0()
                    .max_w(theme::settings_panel_width())
                    .gap(space.lg)
                    .p(space.lg)
                    .rounded(theme::sheet_radius())
                    .bg(theme.group_box)
                    .children(self.children),
            )
    }
}

/// A control beside its title and description, inside a section's panel. A switch sits centred
/// on the title line, at the panel's padding from its edge.
#[derive(IntoElement)]
pub(crate) struct Field {
    title: SharedString,
    description: Option<AnyElement>,
    control: Option<AnyElement>,
}

impl Field {
    pub(crate) fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            description: None,
            control: None,
        }
    }

    pub(crate) fn description(mut self, description: impl IntoElement) -> Self {
        self.description = Some(description.into_any_element());
        self
    }

    pub(crate) fn control(mut self, control: impl IntoElement) -> Self {
        self.control = Some(control.into_any_element());
        self
    }
}

impl RenderOnce for Field {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        h_flex()
            .w_full()
            .items_start()
            .justify_between()
            .gap(space.lg)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_role(TextRole::Label).child(self.title))
                    .children(self.description.map(|description| {
                        div()
                            .text_role(TextRole::Chrome)
                            .text_color(theme.muted_foreground)
                            .child(description)
                    })),
            )
            .children(self.control.map(|control| {
                h_flex()
                    .flex_none()
                    .min_h(TextRole::Label.line_height())
                    .items_center()
                    .child(control)
            }))
    }
}

/// One option of a segmented control: the chosen one on `selected` in `ink`, the others on
/// `sheet` in `mute`, so the choice reads on a panel's `field` in light and dark.
pub(crate) fn segment(id: impl Into<SharedString>, label: &'static str, chosen: bool, cx: &App) -> Button {
    let theme = cx.theme();
    let (fill, text) = if chosen {
        (theme::selected_fill(theme), theme.foreground)
    } else {
        (theme.background, theme.muted_foreground)
    };
    Button::new(id.into())
        .label(label)
        .selected(chosen)
        .bg(fill)
        .text_color(text)
}

/// A menu item's click handler that runs `action` on the settings view while it is open, with the
/// focus back in the view first, so a dialog `action` opens returns it there and Esc still leaves.
pub(super) fn on_screen(
    this: &WeakEntity<SettingsScreen>,
    action: impl Fn(&mut SettingsScreen, &mut Window, &mut Context<SettingsScreen>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let this = this.clone();
    move |_, window, cx| {
        this.update(cx, |this, cx| {
            this.focus.focus(window, cx);
            action(this, window, cx);
        })
        .ok();
    }
}

/// `control` under its 14/500 label, 8 px above it.
pub(super) fn labelled(label: impl Into<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .w_full()
        .gap(cx.theme().spacing_tokens().sm)
        .child(div().text_role(TextRole::Label).child(label.into()))
        .child(control)
}

/// The Cancel and confirm buttons that end an inline form.
pub(super) fn form_buttons(
    (id, confirm): (&'static str, &'static str),
    busy: Option<&'static str>,
    on_cancel: impl Fn(&mut SettingsScreen, &mut Window, &mut Context<SettingsScreen>) + 'static,
    on_confirm: impl Fn(&mut SettingsScreen, &mut Window, &mut Context<SettingsScreen>) + 'static,
    cx: &Context<SettingsScreen>,
) -> Div {
    h_flex()
        .justify_end()
        .gap(cx.theme().spacing_tokens().sm)
        .child(
            Button::new(SharedString::from(format!("cancel-{id}")))
                .ghost()
                .label("Cancel")
                .disabled(busy.is_some())
                .on_click(cx.listener(move |this, _, window, cx| on_cancel(this, window, cx))),
        )
        .child(
            Button::new(SharedString::from(format!("finish-{id}")))
                .primary()
                .label(busy.unwrap_or(confirm))
                .disabled(busy.is_some())
                .on_click(cx.listener(move |this, _, window, cx| on_confirm(this, window, cx))),
        )
}

/// `text`, a fingerprint or key, in monospace.
pub(super) fn mono(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .child(text.into())
}

/// A fingerprint in monospace, grouped in fours, five groups to a line as OpenPGP tools show one.
pub(crate) fn fingerprint(fingerprint: &str, cx: &App) -> Div {
    let spaced = spaced(fingerprint);
    let groups: Vec<&str> = spaced.split(' ').collect();
    v_flex().children(groups.chunks(5).map(|line| mono(line.join(" "), cx)))
}

/// A fingerprint in groups of four, as people read them out.
pub(super) fn spaced(fingerprint: &str) -> String {
    fingerprint
        .as_bytes()
        .chunks(4)
        .map(|chunk| String::from_utf8_lossy(chunk))
        .collect::<Vec<_>>()
        .join(" ")
}
