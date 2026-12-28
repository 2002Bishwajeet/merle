//! Settings › About: Merle's name on the sky of Le Pont-au-Change, what Merle is and where it keeps
//! things, the details a bug report needs, and updates, whose state `update` keeps.

use std::env::consts::{ARCH, OS};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use engine::UpdateChannel;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Div, Entity, GpuSpecs, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement, RenderImage, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Subscription, Task, TestSupportExt as _, Window, div, img,
};
use image::ImageFormat;
use jiff::tz::TimeZone;

use super::controls::{Choice, Choose, done, mono, radios, saved_stamp};
use super::{SAVED_FOR, SettingsScreen, checks_updates};
use crate::assets::Print;
use crate::components::{error_line, mark, muted_line, small_button, wordmark};
use crate::quiet::Art;
use crate::theme::{self, StyledText as _, TextRole};
use crate::update::{self, Offer, Updates, channel, channel_switched, check_now, restart};

const CHANNEL: &str = "update-channel";
const SOURCE: &str = "https://github.com/2002Bishwajeet/merle";

/// What the page keeps while it shows.
pub(super) struct About {
    pub(super) print: Entity<Art<Plate>>,
    /// Takes "Copied" away again.
    copied: Option<Task<()>>,
    _print: Subscription,
}

impl About {
    pub(super) fn new(cx: &mut Context<SettingsScreen>) -> Self {
        let print = cx.new(Art::new);
        Self {
            _print: cx.observe(&print, |_, _, cx| cx.notify()),
            print,
            copied: None,
        }
    }

    pub(super) fn loading(&self, cx: &App) -> bool {
        self.print.read(cx).loading()
    }
}

/// Le Pont-au-Change as the page draws it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Plate {
    night: bool,
    /// At half its size: the renderer skips lines when it shrinks a picture further.
    halved: bool,
}

/// `plate` without the top tenth, so that its middle is right over a band as wide as the sheet: the
/// bridge at the bottom and the calm sky at the top.
fn decode(plate: Plate) -> Option<Arc<RenderImage>> {
    let jpeg = Print::PontAuChange.jpeg(plate.night);
    let print = image::load_from_memory_with_format(jpeg, ImageFormat::Jpeg).ok()?;
    let (width, top) = (print.width(), print.height() / 10);
    let height = print.height() - top;
    let print = print.crop_imm(0, top, width, height);
    let print = match plate.halved {
        true => print.thumbnail_exact(width / 2, height / 2),
        false => print,
    };
    Some(crate::attachments::render_image(print.into_rgba8()))
}

impl SettingsScreen {
    /// The page in `view`, which scrolls it. The print reaches the sheet's edges.
    pub(super) fn about(
        &self,
        view: impl ParentElement + IntoElement,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let print = self.print(window, cx);
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (side, top) = theme::settings_inset(theme::one_pane(window));
        let [columns, least, most, right] = theme::about_columns();
        let body = v_flex()
            .id("settings-column")
            .test_support()
            .w_full()
            .max_w(columns)
            .gap(space.xxl + space.sm)
            .child(
                h_flex()
                    .flex_wrap()
                    .items_start()
                    .justify_between()
                    .gap_x(space.xxl + space.lg)
                    .gap_y(space.xxl + space.sm)
                    .child(
                        div()
                            .flex_1()
                            .min_w(least)
                            .max_w(most)
                            .child(self.about_merle(cx)),
                    )
                    .child(div().flex_none().w(right).child(self.versions(cx))),
            )
            .child(
                div()
                    .pt(space.lg)
                    .border_t_1()
                    .border_color(theme.border)
                    .child(muted_line(text!("about.credit"), cx)),
            );
        div()
            .relative()
            .size_full()
            .child(
                view.child(print)
                    .child(div().flex_none().w_full().px(side).pt(top).pb(side).child(body)),
            )
            .child(sheet_corners(cx))
    }

    /// The print, day or night as the theme, with the name and the tagline on its sky.
    fn print(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let plate = Plate {
            night: cx.theme().mode.is_dark(),
            halved: window.viewport_size().width * window.scale_factor() <= theme::about_halved_below(),
        };
        let image = self.about.as_ref().and_then(|about| {
            about.print.update(cx, |print, cx| {
                print.draw(plate, decode, cx);
                print.image()
            })
        });
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let narrow = theme::one_pane(window);
        let (side, _) = theme::settings_inset(narrow);
        // The tagline takes two lines in a narrow window, and both stay on the sky.
        let (top, gap) = match narrow {
            true => (space.xl, space.md),
            false => (space.xxl, space.lg),
        };
        let (mark_side, mark_radius) = theme::welcome_mark_size();
        div()
            .id("about-print")
            .test_support()
            .relative()
            .flex_none()
            .w_full()
            .h(theme::about_print_height())
            .overflow_hidden()
            .bg(theme.muted)
            .children(image.map(|image| {
                img(image)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover)
            }))
            .child(
                v_flex()
                    .absolute()
                    .top(top)
                    .left(side)
                    .right(theme::about_towers())
                    .items_start()
                    .gap(gap)
                    .child(
                        h_flex()
                            .gap(space.md)
                            .child(mark(mark_side, mark_radius, cx))
                            .child(
                                div()
                                    .id("about-wordmark")
                                    .test_support()
                                    .aria_label("merle")
                                    .child(wordmark(theme::about_wordmark_height(), cx)),
                            ),
                    )
                    .child(
                        div()
                            .id("about-tagline")
                            .test_support()
                            .max_w_full()
                            .text_role(TextRole::SectionTitle)
                            .child(text!("about.tagline")),
                    ),
            )
    }

    fn about_merle(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let database = self.mail.read(cx).database();
        let profile = database.parent().unwrap_or(database);
        let home = dirs::home_dir();
        let kept = |id: &'static str, words: SharedString, path: &Path| {
            kept_in(id, &words, with_tilde(path, home.as_deref()), cx)
        };
        let source = Button::new("about-source")
            .link()
            .h(TextRole::Chrome.line_height())
            .text_color(theme.foreground)
            .accessibility_label(text!("about.source_on_github"))
            .child(
                h_flex()
                    .gap(space.xs)
                    .text_role(TextRole::Chrome)
                    .child(div().underline().child(text!("about.source")))
                    .child(Icon::new(IconName::ExternalLink).size(TextRole::Meta.size())),
            )
            .on_click(|_, _, cx| crate::launch::url(SOURCE, cx));
        // Word by word, so that the text wraps around the link.
        let licence = around(&text!("about.licence"), "%{source}");
        let words = |part: &str| -> Vec<Div> {
            let words = part.split_whitespace();
            words.map(|word| muted_line(word.to_owned(), cx)).collect()
        };
        let [before, after] = licence.map(|part| words(&part));
        let copied = self.about.as_ref().is_some_and(|about| about.copied.is_some());
        v_flex()
            .gap(space.sm)
            .child(
                v_flex()
                    .gap(space.xs)
                    .child(
                        div()
                            .text_role(TextRole::SectionTitle)
                            .child(text!("about.merle")),
                    )
                    .child(
                        h_flex()
                            .id("about-licence")
                            .aria_label(text!("about.licence", source = text!("about.source")))
                            .flex_wrap()
                            .gap_x(space.xs)
                            .children(before)
                            .child(source)
                            .children(after),
                    ),
            )
            .child(
                v_flex()
                    .gap(space.xs)
                    .child(kept("about-mail", text!("about.mail_in"), database))
                    .child(kept("about-logs", text!("about.log_in"), &profile.join("logs")))
                    .child(kept(
                        "about-crashes",
                        text!("about.crashes_in"),
                        &profile.join("crashes"),
                    )),
            )
            .child(
                h_flex()
                    .pt(space.sm)
                    .gap(space.md)
                    .child(
                        small_button("copy-details", text!("about.copy_details"), cx)
                            .icon(Icon::new(IconName::Copy))
                            .on_click(cx.listener(|this, _, window, cx| this.copy_details(window, cx))),
                    )
                    .children(copied.then(|| done("about-copied", text!("about.copied"), cx))),
            )
    }

    fn copy_details(&mut self, window: &Window, cx: &mut Context<Self>) {
        let details = details(channel(cx), window.gpu_specs().as_ref());
        cx.write_to_clipboard(ClipboardItem::new_string(details));
        let Some(about) = &mut self.about else {
            return;
        };
        about.copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVED_FOR).await;
            this.update(cx, |this, cx| {
                if let Some(about) = &mut this.about {
                    about.copied = None;
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// The version and what is known of updates, which versions to get, and the daily check.
    fn versions(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        v_flex()
            .gap(space.xl)
            .child(
                v_flex()
                    .gap(space.xs)
                    .child(
                        h_flex()
                            .items_baseline()
                            .gap(space.md)
                            .child(
                                div()
                                    .id("about-version")
                                    .test_support()
                                    .text_role(TextRole::SectionTitle)
                                    .child(concat!("Merle ", env!("CARGO_PKG_VERSION"))),
                            )
                            .children(self.saved.is_some().then(|| saved_stamp(cx))),
                    )
                    .child(updates(cx)),
            )
            .child(
                v_flex()
                    .gap(space.md)
                    .child(div().text_role(TextRole::Label).child(text!("about.versions")))
                    .child(self.channels(cx))
                    .children(self.failed(CHANNEL, cx)),
            )
            .child(
                div().border_t_1().border_color(theme.border).child(
                    self.switch_row(
                        "check-updates",
                        text!("about.update_by_itself"),
                        checks_updates(cx),
                        true,
                        |settings, on| settings.check_updates = on,
                        cx,
                    )
                    .note(match cx.has_global::<Updates>() {
                        true => text!("about.checks_daily"),
                        false => text!("about.installed_checks_daily"),
                    }),
                ),
            )
    }

    fn channels(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let followed = channel(cx);
        let channels = [
            (
                UpdateChannel::Stable,
                text!("about.stable"),
                text!("about.stable_line"),
            ),
            (UpdateChannel::Beta, text!("about.beta"), text!("about.beta_line")),
            (
                UpdateChannel::Alpha,
                text!("about.alpha"),
                text!("about.alpha_line"),
            ),
        ];
        let values = channels.each_ref().map(|(value, ..)| *value);
        let chosen = values.iter().position(|&value| value == followed);
        let choices =
            channels.map(|(value, name, line)| Choice::new(format!("{CHANNEL}-{}", value.key()), name, line));
        let this = cx.weak_entity();
        let choose: Choose = Rc::new(move |at, _, cx| {
            let value = values[at];
            this.update(cx, |this, cx| {
                let saved = this.save(CHANNEL, |settings| settings.update_channel = Some(value), cx);
                if saved && value != followed {
                    channel_switched(cx);
                }
            })
            .ok();
        });
        radios(CHANNEL, choices, chosen, choose, cx)
    }
}

/// Where the updater is, and its one button.
fn updates(cx: &App) -> Div {
    let space = cx.theme().spacing_tokens();
    let state = cx.try_global::<Updates>().map(|updates| &updates.state);
    let report = update::report(state, SystemTime::now(), &TimeZone::system());
    let words = report.words;
    let line = match report.offer {
        Some(Offer::TryAgain) => error_line(words.clone(), cx),
        _ => muted_line(words.clone(), cx),
    };
    let button = report.offer.map(|offer| {
        let button = match offer {
            Offer::Restart => Button::new("restart-to-update")
                .primary()
                .label(offer.label())
                .on_click(|_, _, cx| restart(cx)),
            Offer::CheckNow | Offer::TryAgain => small_button("check-now", offer.label(), cx)
                .icon(Icon::new(IconName::RefreshCw))
                .on_click(|_, _, cx| check_now(cx)),
        };
        button.loading(report.busy).disabled(report.busy)
    });
    v_flex()
        .gap(space.md)
        .items_start()
        .child(
            line.w_full()
                .id("update-status")
                .test_support()
                .role(Role::Status)
                .aria_label(words),
        )
        .children(button)
}

/// The words of `text` before and after its placeholder `gap`.
fn around(text: &str, gap: &str) -> [String; 2] {
    let (before, after) = text.split_once(gap).unwrap_or((text, ""));
    [before, after].map(|part| part.trim().to_owned())
}

/// `words` with `path` in the place of their `%{path}`, on the next line where it doesn't fit.
fn kept_in(id: &'static str, words: &str, path: String, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let [before, after] = around(words, "%{path}");
    let line = |part: String| (!part.is_empty()).then(|| muted_line(part, cx));
    h_flex()
        .id(id)
        .test_support()
        .aria_label(words.replace("%{path}", &path))
        .flex_wrap()
        .items_baseline()
        .gap_x(theme.spacing_tokens().xs)
        .children(line(before))
        .child(
            mono(path, cx)
                .max_w_full()
                .text_role(TextRole::Meta)
                .text_color(theme.muted_foreground),
        )
        .children(line(after))
}

/// `path` with the user's `home` as `~`.
fn with_tilde(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) => Path::new("~").join(rest),
        None => path.to_owned(),
    }
    .display()
    .to_string()
}

/// What a bug report needs to say about this Merle, and nothing about its user.
fn details(channel: UpdateChannel, renderer: Option<&GpuSpecs>) -> String {
    let renderer = renderer.map_or_else(
        || "unknown".to_owned(),
        |gpu| {
            let software = if gpu.is_software_emulated {
                ", software"
            } else {
                ""
            };
            format!(
                "{} ({} {}){software}",
                gpu.device_name, gpu.driver_name, gpu.driver_info
            )
        },
    );
    format!(
        "Merle {}\nSystem: {OS} {ARCH}\nChannel: {}\nRenderer: {renderer}",
        env!("CARGO_PKG_VERSION"),
        channel.key()
    )
}

/// GPUI clips to a rectangle, so a ring in the frame's colour rounds the print off at the sheet's
/// corners, also where it is scrolled, and draws the sheet's edge there again.
fn sheet_corners(cx: &App) -> Div {
    let theme = cx.theme();
    let (ring, radius) = (theme::sheet_corner_ring(), theme::sheet_radius());
    div()
        .absolute()
        .inset(-(ring + theme::hairline()))
        .rounded(radius + ring)
        .border(ring)
        .border_color(theme.sidebar)
        .child(
            div()
                .size_full()
                .rounded(radius)
                .border_1()
                .border_color(theme.border),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_in_the_home_folder_starts_with_a_tilde() {
        let home = Path::new("/home/ada");
        let shown = |path: &str, home| with_tilde(Path::new(path), home);
        assert_eq!(
            [
                shown("/home/ada/.local/share/rust-mail/mail.db", Some(home)),
                shown("/home/adam/mail.db", Some(home)),
                shown("/srv/mail.db", Some(home)),
                shown("/home/ada/mail.db", None),
            ],
            [
                Path::new("~")
                    .join(".local/share/rust-mail/mail.db")
                    .display()
                    .to_string(),
                "/home/adam/mail.db".to_owned(),
                "/srv/mail.db".to_owned(),
                "/home/ada/mail.db".to_owned(),
            ]
        );
    }

    #[test]
    fn a_report_names_the_renderer_and_says_when_it_is_software() {
        let gpu = GpuSpecs {
            is_software_emulated: true,
            device_name: "llvmpipe".to_owned(),
            driver_name: "Mesa".to_owned(),
            driver_info: "26.1".to_owned(),
        };
        assert!(
            details(UpdateChannel::Beta, Some(&gpu))
                .ends_with("\nChannel: beta\nRenderer: llvmpipe (Mesa 26.1), software")
        );
    }
}
