//! Settings › Appearance: the theme, accent and rows as pictures, the text size, the language and
//! keys on buttons.

use engine::{Accent, Appearance, Density, TextSize};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme as _, ThemeStyled as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Axis, Context, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, base, div, prelude::FluentBuilder as _,
};

use super::SettingsScreen;
use super::controls::{Choice, Choose, Group, Row, link_out, rows, tiles};
use crate::components::muted_line;
use crate::texts::{LANGUAGES, Language, in_beta};
use crate::theme::{self, StyledText as _, TextRole, pictures};

const HOW_TO_TRANSLATE: &str = "https://github.com/2002Bishwajeet/merle/blob/main/docs/TRANSLATING.md";

/// Where `size` stands on the slider.
fn step_of(size: TextSize) -> f32 {
    let step = TextSize::ALL.iter().zip(0_u8..).find(|(at, _)| **at == size);
    step.map_or(1., |(_, step)| f32::from(step))
}

/// The text size at the slider's `step`.
fn size_at(step: f32) -> TextSize {
    let at = TextSize::ALL
        .iter()
        .zip(0_u8..)
        .find(|(_, at)| (step - f32::from(*at)).abs() < 0.5);
    at.map_or_default(|(size, _)| *size)
}

fn size_name(size: TextSize) -> SharedString {
    match size {
        TextSize::Smaller => text!("appearance.size_smaller"),
        TextSize::Default => text!("appearance.size_default"),
        TextSize::Larger => text!("appearance.size_larger"),
        TextSize::Large => text!("appearance.size_large"),
        TextSize::Largest => text!("appearance.size_largest"),
    }
}

impl SettingsScreen {
    /// The slider of the five text sizes. It saves once let go, so the layout doesn't change under
    /// the pointer.
    pub(super) fn text_size_slider(
        size: TextSize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SliderState> {
        let slider = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(step_of(TextSize::Largest))
                .step(1.)
                .default_value(step_of(size))
        });
        cx.subscribe_in(
            &slider,
            window,
            |this, slider, event: &SliderEvent, window, cx| {
                let SliderEvent::Release(value) = event else {
                    cx.notify();
                    return;
                };
                let size = size_at(value.end());
                if !this.save("text-size", |settings| settings.text_size = size, cx) {
                    let kept = this.mail.read(cx).settings().text_size;
                    slider.update(cx, |slider, cx| slider.set_value(step_of(kept), window, cx));
                }
            },
        )
        .detach();
        slider
    }

    /// Puts the slider where the settings have the text size, after they changed elsewhere.
    pub(super) fn show_text_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.mail.read(cx).settings().text_size;
        if self.text_size_shown != size {
            self.text_size_shown = size;
            self.text_size
                .update(cx, |slider, cx| slider.set_value(step_of(size), window, cx));
        }
    }

    pub(super) fn appearance(&self, window: &Window, cx: &Context<Self>) -> Vec<Group> {
        let settings = self.mail.read(cx).settings();
        let columns = if theme::one_pane(window) { 4 } else { 2 };
        let themes = [
            (Appearance::System, text!("appearance.system")),
            (Appearance::Light, text!("appearance.light")),
            (Appearance::Dark, text!("appearance.dark")),
            (Appearance::Dusk, text!("appearance.dusk")),
        ];
        let theme_tiles = themes
            .iter()
            .map(|(value, name)| {
                (
                    Choice::new(format!("appearance-{}", value.key()), name.clone(), ""),
                    pictures::theme_picture(*value, settings.accent, cx),
                )
            })
            .collect();
        let densities = [
            (Density::Comfortable, text!("appearance.comfortable")),
            (Density::Compact, text!("appearance.compact")),
        ];
        let row_tiles = densities
            .iter()
            .map(|(value, name)| {
                (
                    Choice::new(format!("density-{}", value.key()), name.clone(), ""),
                    pictures::rows_picture(*value, cx),
                )
            })
            .collect();
        let choose_theme = self.choose(
            "appearance",
            themes.iter().map(|(value, _)| *value).collect(),
            |settings, value| settings.appearance = value,
            cx,
        );
        let choose_density = self.choose(
            "density",
            densities.iter().map(|(value, _)| *value).collect(),
            |settings, value| settings.density = value,
            cx,
        );
        vec![
            Group::default()
                .child(
                    tiles(
                        "appearance",
                        theme_tiles,
                        themes.iter().position(|(value, _)| *value == settings.appearance),
                        theme::theme_tile_height(),
                        &choose_theme,
                        cx,
                    )
                    .grid()
                    .grid_cols(columns),
                )
                .children(self.failed("appearance", cx)),
            self.colour(cx),
            Group::new(text!("appearance.rows"))
                .child(tiles(
                    "density",
                    row_tiles,
                    densities.iter().position(|(value, _)| *value == settings.density),
                    theme::row_tile_height(),
                    &choose_density,
                    cx,
                ))
                .children(self.failed("density", cx)),
            self.text_size(cx),
            self.language_and_keys(cx),
        ]
    }

    /// The accent, as three discs with their names.
    fn colour(&self, cx: &Context<Self>) -> Group {
        let settings = self.mail.read(cx).settings();
        let accents = [
            (Accent::Blue, text!("appearance.blue")),
            (Accent::Green, text!("appearance.green")),
            (Accent::Orange, text!("appearance.orange")),
        ];
        let choose = self.choose(
            "accent",
            accents.iter().map(|(value, _)| *value).collect(),
            |settings, value| settings.accent = value,
            cx,
        );
        let count = accents.len();
        let discs = accents.into_iter().enumerate().map(|(at, (value, name))| Disc {
            id: format!("accent-{}", value.key()).into(),
            name,
            accent: value,
            appearance: settings.appearance,
            chosen: value == settings.accent,
            place: (at, count),
            choose: choose.clone(),
        });
        Group::new(text!("appearance.colour"))
            .child(
                base::RadioGroup::new("accent")
                    .axis(Axis::Horizontal)
                    .flex()
                    .flex_wrap()
                    .gap(cx.theme().spacing_tokens().xl)
                    .children(discs),
            )
            .children(self.failed("accent", cx))
    }

    fn text_size(&self, cx: &Context<Self>) -> Group {
        let space = cx.theme().spacing_tokens();
        let size = size_at(self.text_size.read(cx).value().end());
        let name = size_name(size);
        let label = text!("appearance.text_size_at", size = name);
        let letter = |role| div().flex_none().text_role(role).child("A");
        Group::new(text!("appearance.text_size"))
            .child(
                h_flex()
                    .w_full()
                    // Room for the thumb, which stands half past either end.
                    .gap(space.lg)
                    .child(letter(TextRole::Meta))
                    .child(
                        h_flex()
                            .id("text-size")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child(Slider::new(&self.text_size).accessibility_label(label)),
                    )
                    .child(letter(TextRole::Subject))
                    .child(muted_line(name, cx).flex_none()),
            )
            .children(self.failed("text-size", cx))
    }

    fn language_and_keys(&self, cx: &Context<Self>) -> Group {
        let settings = self.mail.read(cx).settings();
        let keys = self
            .switch_row(
                "show-keys",
                text!("appearance.show_keys"),
                settings.show_keys,
                true,
                |settings, on| settings.show_keys = on,
                cx,
            )
            .note(text!("appearance.show_keys_note"));
        Group::default().child(
            v_flex()
                .w_full()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(rows([self.language(cx), keys], cx)),
        )
    }

    /// The language Merle's own texts are in: the system's, or one the user picks by its own name. While
    /// nobody who speaks it has read them, the row says so and how to correct one.
    fn language(&self, cx: &Context<Self>) -> Row {
        let chosen = self.mail.read(cx).settings().language.as_deref();
        let chosen = LANGUAGES.iter().find(|language| Some(language.tag) == chosen);
        let system = || text!("language.system");
        let name = |language: &Language| match language.beta {
            true => text!("language.beta", language = language.name),
            false => language.name.into(),
        };
        let named = LANGUAGES
            .iter()
            .map(|language| (Some(language.tag), language.tag.to_owned(), name(language)));
        let options: Vec<_> = [(None, "system".to_owned(), system())]
            .into_iter()
            .chain(named)
            .collect();
        let row = self.menu_setting(
            ("language", text!("language.title")),
            (
                chosen.map(|language| language.tag),
                chosen.map_or_else(system, name),
            ),
            &options,
            |settings, tag| settings.language = tag.map(str::to_owned),
            cx,
        );
        match in_beta() {
            true => row.note(
                v_flex()
                    .id("language-beta")
                    .aria_label(text!("language.beta_note"))
                    .test_support()
                    .items_start()
                    .gap(cx.theme().spacing_tokens().xs)
                    .child(text!("language.beta_note"))
                    .child(link_out(
                        "correct-language",
                        text!("language.correct"),
                        HOW_TO_TRANSLATE,
                        cx,
                    )),
            ),
            false => row,
        }
    }
}

/// One accent: its disc and its name.
#[derive(IntoElement)]
struct Disc {
    id: SharedString,
    name: SharedString,
    accent: Accent,
    appearance: Appearance,
    chosen: bool,
    /// Its place among all of them, counted from 0.
    place: (usize, usize),
    choose: Choose,
}

impl RenderOnce for Disc {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Disc {
            id,
            name,
            accent,
            appearance,
            chosen,
            place: (at, count),
            choose,
        } = self;
        let id = ElementId::from(id);
        let focus = window
            .use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let keyboard = focus.is_focused(window) && window.last_input_was_keyboard();
        let theme = cx.theme();
        let colour = pictures::accent_colour(appearance, accent, cx);
        base::Radio::new(id)
            .checked(chosen)
            .track_focus(&focus)
            .set_position(at + 1, count)
            .accessibility_label(name.clone())
            .on_change(move |_, _, window, cx| choose(at, window, cx))
            .flex()
            .items_center()
            .gap(theme.spacing_tokens().sm)
            .rounded(theme.radius)
            .when(keyboard, |radio| radio.focus_ring_style(window, cx))
            .child(pictures::disc(colour, chosen, cx))
            .child(div().text_role(TextRole::List).child(name))
    }
}
