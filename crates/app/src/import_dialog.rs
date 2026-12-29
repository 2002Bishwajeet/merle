//! "Import mail" (#830): takes the files another mail app keeps, says what is in them, and imports that
//! into folders of its own, off the UI thread.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress as Bar;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, scroll::ScrollableElement as _, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyBinding, ListSizingBehavior, NoAction, ParentElement as _, PathPromptOptions, Render,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _,
    UniformListScrollHandle, Window, div, uniform_list,
};
use mail_store::{FoundFolder, FoundMail, ImportReport};

use crate::components::{DraggedIn, TakesFiles, error_line, muted_line, on_files, small_button};
use crate::format;
use crate::mail::{ImportProgress, Mail, SyncProgress};
use crate::theme::{self, StyledText as _, TextRole};

const KEY_CONTEXT: &str = "ImportDialog";
const WHAT_IT_READS: &str = "Merle reads mbox files, Maildir folders and .eml files.";
/// How often the count on screen follows the work.
const COUNTING: Duration = Duration::from_millis(100);

/// Has Enter press the focused button: a dialog takes it to mean yes, on Cancel too. Call once at
/// startup.
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("enter", NoAction {}, Some(KEY_CONTEXT))]);
}

/// Opens the dialog, at once on `paths` when files were dropped. Closing it gives the focus back to `opener`.
pub(crate) fn open(
    mail: Entity<Mail>,
    paths: Vec<PathBuf>,
    opener: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    opener.focus(window, cx);
    let view = cx.new(|cx| {
        let mut dialog = ImportDialog {
            mail,
            step: Step::Choosing { found_nothing: false },
            dragged_in: None,
            folders: UniformListScrollHandle::new(),
        };
        dialog.look(paths, cx);
        dialog
    });
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title("Import mail")
            .w(theme::accounts::photo_dialog_width())
            .p(cx.theme().spacing_tokens().xl)
            .centered()
            .close_button(false)
            .overlay_closable(!view.read(cx).works())
            .on_ok(|_, _, _| false)
            .on_cancel({
                let view = view.clone();
                move |_, _, cx| view.update(cx, ImportDialog::cancel)
            })
            .child(view.clone())
    });
}

enum Step {
    Choosing {
        /// What was picked last holds no mail.
        found_nothing: bool,
    },
    Looking(Work),
    Found(Arc<FoundMail>),
    Importing {
        all: usize,
        work: Work,
    },
    Done(Result<ImportReport, String>),
}

/// What runs off the UI thread, and how far it is.
struct Work {
    progress: Arc<ImportProgress>,
    _ends: Task<()>,
    _counts: Task<()>,
}

struct ImportDialog {
    mail: Entity<Mail>,
    step: Step,
    dragged_in: DraggedIn,
    folders: UniformListScrollHandle,
}

impl ImportDialog {
    fn works(&self) -> bool {
        matches!(self.step, Step::Looking(_) | Step::Importing { .. })
    }

    /// Runs `work`, showing how far it is, and shows the step it ends in.
    fn run<T: 'static>(
        work: impl FnOnce(&Mail, Arc<ImportProgress>, &App) -> Task<T>,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        mail: &Entity<Mail>,
        cx: &mut Context<Self>,
    ) -> Work {
        let progress = Arc::<ImportProgress>::default();
        let working = work(mail.read(cx), progress.clone(), cx);
        Work {
            progress,
            _ends: cx.spawn(async move |this, cx| {
                let ended = working.await;
                this.update(cx, |this, cx| {
                    then(this, ended, cx);
                    cx.notify();
                })
                .ok();
            }),
            _counts: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(COUNTING).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }),
        }
    }

    /// Counts the mail in `paths`, if there are any.
    fn look(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() || self.works() {
            return;
        }
        let looking = Self::run(
            |mail, progress, cx| mail.find_mail(paths, progress, cx),
            |this, found, _| {
                this.step = match found {
                    Some(found) if found.messages() > 0 => Step::Found(Arc::new(found)),
                    found => Step::Choosing {
                        found_nothing: found.is_some(),
                    },
                };
            },
            &self.mail,
            cx,
        );
        self.step = Step::Looking(looking);
        cx.notify();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let Step::Found(found) = &self.step else {
            return;
        };
        let (all, found) = (found.messages(), found.clone());
        let work = Self::run(
            |mail, progress, cx| mail.import_mail(found, progress, cx),
            |this, report, cx| {
                this.step = Step::Done(report);
                this.mail.update(cx, Mail::imported);
            },
            &self.mail,
            cx,
        );
        self.step = Step::Importing { all, work };
        cx.notify();
    }

    /// Stops what runs, and answers whether the dialog may close.
    fn cancel(&mut self, cx: &mut Context<Self>) -> bool {
        match &self.step {
            Step::Looking(work) => {
                work.progress.cancel();
                true
            }
            Step::Importing { work, .. } => {
                work.progress.cancel();
                cx.notify();
                false
            }
            _ => true,
        }
    }

    fn choose(&mut self, directories: bool, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !directories,
            directories,
            multiple: true,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update(cx, |this, cx| this.look(paths, cx)).ok();
            }
        })
        .detach();
    }

    fn render_choosing(&self, found_nothing: bool, cx: &Context<Self>) -> Div {
        let space = cx.theme().spacing_tokens();
        let nothing = found_nothing.then(|| {
            let text = format!("There is no mail in that. {WHAT_IT_READS}");
            error_line(text.clone(), cx)
                .id("import-nothing")
                .test_support()
                .role(Role::Alert)
                .aria_label(SharedString::from(text))
        });
        let files = small_button("import-files", "Choose files\u{2026}", cx)
            .on_click(cx.listener(|this, _, window, cx| this.choose(false, window, cx)));
        let folder = small_button("import-folder", "Choose a folder\u{2026}", cx)
            .on_click(cx.listener(|this, _, window, cx| this.choose(true, window, cx)));
        v_flex()
            .gap(space.lg)
            .child(muted_line(
                format!("Bring in the mail another app keeps on this computer. {WHAT_IT_READS} Drop them here or choose them."),
                cx,
            ))
            .children(nothing)
            .child(h_flex().gap(space.sm).child(files).child(folder))
    }

    fn render_found(&self, found: &Arc<FoundMail>, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let title = SharedString::from(format!(
            "{} in {}",
            messages(found.messages()),
            match found.folders.len() {
                1 => "1 folder".to_owned(),
                count => format!("{} folders", format::number(count)),
            }
        ));
        let rows = found.clone();
        let folders = uniform_list("import-folders", found.folders.len(), move |range, _, cx| {
            range
                .map(|index| folder_row(&rows.folders[index], cx))
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.folders)
        .with_sizing_behavior(ListSizingBehavior::Infer)
        .max_h(theme::import_list_height());
        v_flex()
            .gap(space.lg)
            .child(
                div()
                    .id("import-found")
                    .test_support()
                    .aria_label(title.clone())
                    .text_role(TextRole::Label)
                    .child(title),
            )
            .child(
                div()
                    .relative()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme::accounts::note_radius())
                    .overflow_hidden()
                    .child(folders)
                    .vertical_scrollbar(&self.folders),
            )
            .child(muted_line(
                "They go into folders under Imported and stay on this computer. Nothing is sent to a mail server.",
                cx,
            ))
    }

    fn render_importing(all: usize, work: &Work, cx: &Context<Self>) -> Div {
        let progress = SyncProgress {
            mailbox: String::new(),
            done: work.progress.messages(),
            total: all,
        };
        let line = match work.progress.cancelled() {
            true => "Stopping\u{2026}".into(),
            false => format!(
                "Importing {} of {}",
                format::number(progress.done),
                format::number(progress.total)
            ),
        };
        v_flex()
            .gap(cx.theme().spacing_tokens().sm)
            .child(
                Bar::new("import-progress")
                    .accessibility_label("Importing")
                    .value(progress.percent()),
            )
            .child(status("import-status", line, cx))
    }

    fn render_done(done: &Result<ImportReport, String>, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let lines = v_flex().gap(space.sm);
        let report = match done {
            Ok(report) => report,
            Err(error) => {
                return lines.child(error_line(
                    format!(
                        "The import stopped: {error}. What came in is kept. Import the same files again to go on."
                    ),
                    cx,
                ));
            }
        };
        let added = match (report.cancelled, report.added) {
            (true, added) => format!(
                "Stopped after {}. Import the same files again to go on.",
                messages(added)
            ),
            (false, 0) => "Nothing new to import".to_owned(),
            (false, added) => format!("Imported {}", messages(added)),
        };
        let there = (report.there > 0).then(|| {
            let were = if report.there == 1 { "was" } else { "were" };
            let line = format!("{} {were} imported before", messages(report.there));
            status("import-there", line, cx)
        });
        let skipped = (report.skipped > 0).then(|| {
            let title = format!("{} couldn\u{2019}t be imported", messages(report.skipped));
            let more = report.skipped - report.named.len();
            let named = report.named.iter().map(ToString::to_string);
            let more = (more > 0).then(|| format!("and {} more", format::number(more)));
            v_flex()
                .gap(space.xs)
                .child(
                    error_line(title.clone(), cx)
                        .id("import-skipped")
                        .test_support()
                        .aria_label(SharedString::from(title)),
                )
                .child(
                    v_flex()
                        .id("import-skipped-list")
                        .max_h(theme::import_list_height())
                        .overflow_y_scrollbar()
                        .children(named.chain(more).enumerate().map(|(index, line)| {
                            let line = SharedString::from(line);
                            muted_line(line.clone(), cx)
                                .id(("import-skipped", index))
                                .test_support()
                                .aria_label(line)
                        })),
                )
        });
        lines
            .child(
                div()
                    .id("import-done")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(SharedString::from(added.clone()))
                    .text_role(TextRole::Label)
                    .child(added),
            )
            .children(there)
            .children(skipped)
    }

    /// The buttons at the bottom: the way out, and what goes on.
    fn render_buttons(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let sized = |id: &'static str, label: SharedString| {
            Button::new(id)
                .h(theme::control_height())
                .px(space.md)
                .rounded(theme::accounts::small_radius())
                .label(label)
        };
        let (out, on) = match &self.step {
            Step::Done(_) => (None, Some(("import-close", "Done".into()))),
            Step::Found(found) => (
                Some("Cancel"),
                Some(("import-start", format!("Import {}", messages(found.messages())))),
            ),
            _ => (Some("Cancel"), None),
        };
        h_flex()
            .mt(space.sm)
            .gap(space.sm)
            .justify_end()
            .children(out.map(|label| {
                sized("import-cancel", label.into())
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.cancel(cx) {
                            window.close_dialog(cx);
                        }
                    }))
            }))
            .children(on.map(|(id, label)| {
                sized(id, label.into()).primary().on_click(cx.listener(
                    |this, _, window, cx| match this.step {
                        Step::Found(_) => this.import(cx),
                        _ => window.close_dialog(cx),
                    },
                ))
            }))
    }
}

impl TakesFiles for ImportDialog {
    fn dragged_in(&mut self) -> &mut DraggedIn {
        &mut self.dragged_in
    }

    fn dropped(&mut self, paths: Vec<PathBuf>, _: &mut Window, cx: &mut Context<Self>) {
        self.look(paths, cx);
    }
}

impl Render for ImportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let step = match &self.step {
            Step::Choosing { found_nothing } => self.render_choosing(*found_nothing, cx),
            Step::Looking(work) => {
                let line = match work.progress.messages() {
                    0 => "Looking for mail\u{2026}".to_owned(),
                    count => format!("Looking for mail\u{2026} {} so far", messages(count)),
                };
                status("import-status", line, cx)
            }
            Step::Found(found) => self.render_found(found, cx),
            Step::Importing { all, work } => Self::render_importing(*all, work, cx),
            Step::Done(done) => Self::render_done(done, cx),
        };
        let space = cx.theme().spacing_tokens();
        on_files(v_flex().id("import-dialog").test_support(), cx)
            .key_context(KEY_CONTEXT)
            .w_full()
            .pt(space.sm)
            .gap(space.lg)
            .child(step)
            .child(self.render_buttons(cx))
    }
}

fn messages(count: usize) -> SharedString {
    plural!("messages", count)
}

/// A line that says how things stand, read out as it changes.
fn status(id: &'static str, line: String, cx: &App) -> Div {
    let line = SharedString::from(line);
    div().child(
        muted_line(line.clone(), cx)
            .id(id)
            .test_support()
            .role(Role::Status)
            .aria_label(line),
    )
}

fn folder_row(folder: &FoundFolder, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    let count = format::number(folder.messages);
    h_flex()
        .id(SharedString::from(format!("import-folder/{}", folder.name)))
        .test_support()
        .aria_label(format!("{}, {}", folder.name, messages(folder.messages)))
        .w_full()
        .h(theme::control_height())
        .px(space.md)
        .gap(space.md)
        .text_role(TextRole::Chrome)
        .child(div().flex_1().min_w_0().truncate().child(folder.name.clone()))
        .child(div().text_color(theme.muted_foreground).child(count))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use engine::{AccountId, MailboxId};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, ElementId, ExternalPaths, FileDropEvent, InputEvent as _, TestAppContext,
        WindowOptions,
    };
    use mail_store::{IMPORTED, Store};

    use super::*;
    use crate::inbox::{ImportMail, Inbox, Place};
    use crate::{Profile, Remote};

    /// A window on a demo account, and beside it the mail another app keeps.
    struct Demo {
        _profile: tempfile::TempDir,
        other_app: tempfile::TempDir,
        inbox: Entity<Inbox>,
        window: AnyWindowHandle,
    }

    impl Demo {
        async fn open(cx: &mut TestAppContext) -> Self {
            Self::open_with(cx, |_, _| {}).await
        }

        /// After `prepare` has changed the store, which has the demo account.
        async fn open_with(cx: &mut TestAppContext, prepare: impl FnOnce(&mut Store, AccountId)) -> Self {
            cx.update(|cx| {
                gpui_kit::init(cx);
                crate::init(cx);
            });
            let directory = tempfile::tempdir().unwrap();
            let other_app = tempfile::tempdir().unwrap();
            crate::demo::write_thunderbird(other_app.path()).unwrap();
            let profile = Profile::scratch(directory.path());
            let mut store = Store::open(&profile.database, &profile.key).unwrap();
            let account = crate::demo::seed(&mut store, 0).unwrap();
            prepare(&mut store, account);
            let settings = engine::Settings {
                load_pictures: true,
                ..store.settings().unwrap()
            };
            store.save_settings(&settings).unwrap();
            drop(store);
            let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
            let opening = cx.update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Inbox::new(mail, window, cx))
                })
            });
            let (window, inbox) = opening.await.expect("open the inbox window");
            let demo = Self {
                _profile: directory,
                other_app,
                inbox,
                window,
            };
            demo.settle(cx);
            demo
        }

        fn run<R>(&self, cx: &mut TestAppContext, step: impl FnOnce(&mut Window, &mut App) -> R) -> R {
            let result = cx
                .update_window(self.window, |_, window, cx| {
                    window.render_frame(cx);
                    step(window, cx)
                })
                .unwrap();
            self.settle(cx);
            result
        }

        fn settle(&self, cx: &mut TestAppContext) {
            for _ in 0..2 {
                cx.run_until_parked();
                cx.executor().advance_clock(Duration::from_millis(500));
                cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
                    .unwrap();
            }
        }

        /// Drops the other app's folder on the window.
        fn drop_mail(&self, cx: &mut TestAppContext) {
            self.drop_mail_on(cx, "sheet");
        }

        fn drop_mail_on(&self, cx: &mut TestAppContext, target: &'static str) {
            let paths = ExternalPaths(vec![self.other_app.path().to_owned()].into());
            self.run(cx, |window, cx| {
                let position = window.find(target).bounds().center();
                window.dispatch_event(FileDropEvent::Entered { position, paths }.to_platform_input(), cx);
                window.render_frame(cx);
                window.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
            });
        }

        fn click(&self, cx: &mut TestAppContext, id: &'static str) {
            self.run(cx, |window, cx| window.click(id, cx));
        }

        fn import(&self, cx: &mut TestAppContext) {
            self.drop_mail(cx);
            self.click(cx, "import-start");
        }

        fn label(&self, cx: &mut TestAppContext, id: &'static str) -> Option<String> {
            self.run(cx, |window, _| Some(window.try_find(id)?.label()?.to_owned()))
        }

        /// The imported folders in the store, by name.
        fn folders(&self, cx: &mut TestAppContext) -> Vec<String> {
            let folders = cx.update(|cx| {
                let mail = self.inbox.read(cx).mail().read(cx);
                mail.store().mailboxes(IMPORTED).unwrap()
            });
            let mut names: Vec<_> = folders.into_iter().map(|(_, folder)| folder.name).collect();
            names.sort_unstable();
            names
        }

        fn folder(&self, cx: &mut TestAppContext, name: &str) -> MailboxId {
            cx.update(|cx| {
                let mail = self.inbox.read(cx).mail().read(cx);
                let mut folders = mail.store().mailboxes(IMPORTED).unwrap().into_iter();
                folders.find(|(_, folder)| folder.name == name).unwrap().0
            })
        }

        /// Shows the imported folder `name`, which opens its newest message.
        fn read_newest_in(&self, cx: &mut TestAppContext, name: &str) {
            let folder = self.folder(cx, name);
            let inbox = self.inbox.clone();
            self.run(cx, |window, cx| {
                inbox.update(cx, |inbox, cx| inbox.select(Place::Mailbox(folder), window, cx));
            });
        }
    }

    #[gpui_kit::test]
    async fn what_was_found_shows_before_anything_is_imported(cx: &mut TestAppContext) {
        let demo = Demo::open(cx).await;
        demo.drop_mail(cx);
        let found = demo.label(cx, "import-found");
        assert_eq!(found.as_deref(), Some("10 messages in 4 folders"));
        let invoices = demo.label(cx, "import-folder/Sailing club/Invoices");
        assert_eq!(invoices.as_deref(), Some("Sailing club/Invoices, 1 message"));
        assert!(demo.folders(cx).is_empty());
        demo.click(cx, "import-cancel");
        assert_eq!(demo.label(cx, "import-found"), None);
        assert!(demo.folders(cx).is_empty());
    }

    #[gpui_kit::test]
    async fn files_dropped_on_the_window_open_the_import(cx: &mut TestAppContext) {
        let demo = Demo::open(cx).await;
        demo.drop_mail(cx);
        assert!(demo.label(cx, "import-found").is_some());
        demo.click(cx, "import-start");
        let done = demo.label(cx, "import-done");
        assert_eq!(done.as_deref(), Some("Imported 9 messages"));
        demo.click(cx, "import-close");
        demo.import(cx);
        let done = demo.label(cx, "import-done");
        assert_eq!(done.as_deref(), Some("Nothing new to import"));
        let there = demo.label(cx, "import-there");
        assert_eq!(there.as_deref(), Some("9 messages were imported before"));
    }

    #[gpui_kit::test]
    async fn files_dropped_on_the_open_dialog_are_looked_through(cx: &mut TestAppContext) {
        let demo = Demo::open(cx).await;
        demo.run(cx, |window, cx| window.dispatch_action(Box::new(ImportMail), cx));
        assert!(demo.label(cx, "import-files").is_some());
        demo.drop_mail_on(cx, "import-dialog");
        let found = demo.label(cx, "import-found");
        assert_eq!(found.as_deref(), Some("10 messages in 4 folders"));
    }

    #[gpui_kit::test]
    async fn imported_folders_stand_under_imported_in_the_sidebar(cx: &mut TestAppContext) {
        let demo = Demo::open(cx).await;
        demo.import(cx);
        demo.click(cx, "import-close");
        let items = demo.run(cx, |window, _| window.find_all("sidebar-item"));
        let mut rows: Vec<_> = items
            .iter()
            .flat_map(|item| item.path().iter())
            .filter_map(|part| match part {
                ElementId::NamedChild(row, _) => row.to_string().strip_prefix("imported/").map(str::to_owned),
                _ => None,
            })
            .collect();
        rows.dedup();
        assert_eq!(rows, ["Inbox", "Sailing club", "Sailing club/Invoices", "Sent"]);
    }

    #[gpui_kit::test]
    async fn the_palette_tells_imported_folders_from_the_accounts(cx: &mut TestAppContext) {
        let demo = Demo::open(cx).await;
        demo.import(cx);
        demo.click(cx, "import-close");
        let entries = |cx: &mut TestAppContext| -> Vec<String> {
            let entries = cx.update(|cx| demo.inbox.read(cx).mailbox_entries(cx));
            entries.iter().map(|entry| entry.label.to_string()).collect()
        };
        let imported = |entries: &[String]| -> Vec<String> {
            let imported = entries.iter().filter(|entry| entry.ends_with("– Imported"));
            imported.cloned().collect()
        };
        let before = entries(cx);
        assert_eq!(before.iter().filter(|entry| *entry == "Go to Inbox").count(), 1);
        assert_eq!(
            imported(&before),
            [
                "Go to Inbox – Imported",
                "Go to Sailing club – Imported",
                "Go to Sailing club/Invoices – Imported",
                "Go to Sent – Imported",
            ]
        );
        demo.read_newest_in(cx, "Inbox");
        demo.run(cx, |window, cx| window.press("#", cx));
        let after = imported(&entries(cx));
        assert!(after.contains(&"Go to Trash – Imported".to_owned()), "{after:?}");
    }

    #[gpui_kit::test]
    async fn a_damaged_message_is_named_at_the_end(cx: &mut TestAppContext) {
        let demo = Demo::open(cx).await;
        demo.import(cx);
        let skipped = demo.label(cx, "import-skipped");
        assert_eq!(skipped.as_deref(), Some("1 message couldn\u{2019}t be imported"));
        let named = demo.run(cx, |window, _| {
            let named = window.find(("import-skipped", 0_usize));
            named.label().map(str::to_owned)
        });
        assert_eq!(
            named.as_deref(),
            Some("Inbox, message 5: damaged, it has no mail header")
        );
    }

    #[gpui_kit::test]
    async fn imported_mail_loads_no_remote_content_by_itself(cx: &mut TestAppContext) {
        let demo = Demo::open(cx).await;
        demo.import(cx);
        demo.click(cx, "import-close");
        demo.read_newest_in(cx, "Inbox");
        let (account, remote) = cx.update(|cx| {
            let reader = demo.inbox.read(cx).reader().read(cx);
            (reader.shown().map(|(key, _)| key.account), reader.remote())
        });
        assert_eq!((account, remote), (Some(IMPORTED), Remote::Blocked));
        assert!(demo.label(cx, "toggle-remote-content").is_some());
        assert_eq!(demo.label(cx, "always-load-remote-content"), None);
    }

    #[gpui_kit::test]
    async fn imported_mail_is_never_offered_an_inbox(cx: &mut TestAppContext) {
        let demo = Demo::open(cx).await;
        demo.import(cx);
        demo.click(cx, "import-close");
        for (key, folder) in [("!", "Junk"), ("e", "Archive"), ("#", "Trash")] {
            demo.read_newest_in(cx, "Inbox");
            demo.run(cx, |window, cx| window.press(key, cx));
            demo.read_newest_in(cx, folder);
            let shown = cx.update(|cx| demo.inbox.read(cx).reader().read(cx).shown());
            let row = ("message", shown.expect(folder).1.0);
            demo.run(cx, |window, cx| {
                window.hover(row, cx);
                let row = window.within(row);
                assert!(row.try_find("row-delete").is_some(), "{folder}");
                assert!(row.try_find("row-inbox").is_none(), "{folder}");
            });
        }
        demo.read_newest_in(cx, "Junk");
        demo.run(cx, |window, _| {
            assert!(window.try_find("junk-bar").is_some());
            assert!(window.try_find("not-junk-banner").is_none());
            assert_eq!(window.find("not-junk").disabled(), Some(true));
        });
    }

    #[gpui_kit::test]
    async fn imported_mail_moved_out_of_junk_can_be_marked_not_junk(cx: &mut TestAppContext) {
        let demo = Demo::open(cx).await;
        demo.import(cx);
        demo.click(cx, "import-close");
        demo.read_newest_in(cx, "Inbox");
        demo.run(cx, |window, cx| window.press("!", cx));
        demo.read_newest_in(cx, "Junk");
        let sent = demo.folder(cx, "Sent");
        let inbox = demo.inbox.clone();
        demo.run(cx, |window, cx| {
            inbox.update(cx, |inbox, cx| inbox.move_selection_to(sent, window, cx));
        });
        demo.read_newest_in(cx, "Sent");
        demo.click(cx, "not-junk-banner");
        assert!(demo.run(cx, |window, _| window.try_find("junk-bar").is_none()));
    }

    #[gpui_kit::test]
    async fn an_import_opens_nothing_by_itself(cx: &mut TestAppContext) {
        let demo = Demo::open(cx).await;
        let shown = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let inbox = demo.inbox.read(cx);
                let shown = inbox.reader().read(cx).shown().map(|(_, message)| message);
                (inbox.current_mailbox(), shown)
            })
        };
        let before = shown(cx);
        demo.import(cx);
        demo.click(cx, "import-close");
        assert_eq!(shown(cx), before);
    }

    #[gpui_kit::test]
    async fn an_import_before_the_account_has_folders_opens_nothing(cx: &mut TestAppContext) {
        let demo = Demo::open_with(cx, |store, account| {
            for (mailbox, _) in store.mailboxes(account).unwrap() {
                store.remove_mailbox(mailbox).unwrap();
            }
        })
        .await;
        demo.import(cx);
        demo.click(cx, "import-close");
        assert!(demo.folders(cx).contains(&"Inbox".to_owned()));
        assert_eq!(cx.update(|cx| demo.inbox.read(cx).current_mailbox()), None);
    }

    #[gpui_kit::test]
    async fn imported_mail_is_answered_from_an_account(cx: &mut TestAppContext) {
        let demo = Demo::open(cx).await;
        demo.import(cx);
        demo.click(cx, "import-close");
        demo.read_newest_in(cx, "Sailing club");
        demo.run(cx, |window, cx| window.press("r", cx));
        assert!(cx.update(|cx| demo.inbox.read(cx).compose().is_some()));
    }
}
