use engine::{Category, MailboxRole, TabRule};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{ClipboardItem, ElementId, TestAppContext};

use super::*;
use crate::inbox::tests::{Demo, click, menu_items, right_click, settings_area, sorted_demo, tabs, undo};
use crate::settings::Area;

fn message(from: &str, subject: &str) -> String {
    let id = subject.replace(' ', "-");
    format!(
        "From: {from}\r\nSubject: {subject}\r\nMessage-ID: <{id}@example.org>\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\n{subject}\r\n"
    )
}

/// The mail of a choir in an Inbox, and the tabs `named`, the first of them the highest.
async fn choir(cx: &mut TestAppContext, named: &[&str]) -> (Demo, Vec<Category>) {
    let mut made = Vec::new();
    let demo = Demo::open_on(cx, |store| {
        crate::demo::seed(store, 0).unwrap();
        for (from, subject) in [
            ("Mara Lindqvist <mara@choir.example>", "Harbour for Friday"),
            ("Mara Lindqvist <mara@choir.example>", "Sheet music"),
            ("Tom Reed <tom@reed.example>", "The rehearsal moved"),
            ("Jo Park <jo@park.example>", "Lunch"),
        ] {
            crate::demo::deliver(store, message(from, subject).as_bytes()).unwrap();
        }
        made.extend(named.iter().rev().map(|name| store.add_tab(name).unwrap()));
        made.reverse();
        crate::demo::file(store).unwrap();
    })
    .await;
    (demo, made)
}

/// The label of the element `id`, if it shows.
fn says(demo: &Demo, cx: &mut TestAppContext, id: impl Into<ElementId>) -> Option<String> {
    cx.update_window(demo.window, |_, window, cx| {
        window.render_frame(cx);
        let found = window.try_find(id)?;
        Some(found.label().unwrap_or_default().to_owned())
    })
    .unwrap()
}

fn type_in(demo: &Demo, cx: &mut TestAppContext, text: &str) {
    cx.update_window(demo.window, |_, window, cx| window.input(text, cx))
        .unwrap();
    cx.run_until_parked();
}

/// Lets the mail beside the rules follow what was typed.
fn pause(cx: &mut TestAppContext) {
    cx.executor().advance_clock(PAUSE);
    cx.run_until_parked();
}

fn editor(demo: &Demo, cx: &mut TestAppContext) -> Option<Entity<TabEditor>> {
    cx.update(|cx| demo.inbox.read(cx).tab_editor().cloned())
}

fn edit(demo: &Demo, cx: &mut TestAppContext, tab: Category) {
    demo.run(cx, &move |inbox, window, cx| {
        inbox
            .edit_tabs(window, cx)
            .update(cx, |editor, cx| editor.edit(tab, window, cx));
    });
}

/// The tabs as they are kept, in order, by name.
fn kept(demo: &Demo, cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| {
        let categories = &demo.mail.read(cx).settings().categories;
        let names = categories.tabs.iter().map(|tab| categories.name(tab.category));
        names.map(str::to_owned).collect()
    })
}

fn rules(demo: &Demo, cx: &mut TestAppContext, tab: Category) -> Vec<TabRule> {
    cx.update(|cx| demo.mail.read(cx).store().tab_rules(tab).unwrap())
}

fn keep_rules(demo: &Demo, cx: &mut TestAppContext, tab: Category, rules: &[TabRule]) {
    demo.mail.update(cx, |mail, cx| {
        mail.set_tab_rules(tab, rules, cx).unwrap();
        crate::demo::file(mail.store_mut()).unwrap();
        mail.reload(cx);
    });
    cx.run_until_parked();
}

/// What the rows beside the editor say, as drawn.
fn beside(demo: &Demo, cx: &mut TestAppContext) -> Vec<String> {
    let Some(editor) = editor(demo, cx) else {
        return Vec::new();
    };
    let shown = cx.update(|cx| {
        let list = editor.read(cx).list.clone();
        list.update(cx, |list, cx| {
            let rows = list.delegate_mut();
            (0..rows.len())
                .filter_map(|at| rows.row(at, cx).map(|row| row.message.0))
                .collect::<Vec<_>>()
        })
    });
    shown
        .into_iter()
        .filter_map(|message| says(demo, cx, ("previewed", message)))
        .collect()
}

fn chips(demo: &Demo, cx: &mut TestAppContext, field: &str) -> Vec<String> {
    (0..10)
        .map_while(|at| says(demo, cx, SharedString::from(format!("{field}-chip-{at}"))))
        .collect()
}

fn from(sender: &str) -> TabRule {
    TabRule::From(sender.into())
}

fn subject(words: &str) -> TabRule {
    TabRule::Subject(words.into())
}

#[gpui_kit::test]
async fn plus_adds_a_tab_under_primary_with_the_focus_in_its_name(cx: &mut TestAppContext) {
    let demo = sorted_demo(cx, 1).await;
    click(&demo, cx, "new-tab");
    let opened = editor(&demo, cx)
        .expect("the editor shows")
        .read_with(cx, |editor, _| editor.opened());
    type_in(&demo, cx, "Choir");
    demo.press(cx, "enter");
    let tabs = kept(&demo, cx);
    assert_eq!(tabs[..3], ["Primary", "Choir", "Updates"]);
    let choir = cx.update(|cx| demo.mail.read(cx).settings().categories.tabs[1].category);
    assert_eq!(opened, Some(choir));

    demo.press(cx, "escape");
    click(&demo, cx, "new-tab");
    demo.press(cx, "escape");
    assert_eq!(kept(&demo, cx), tabs, "one with a name stays");
}

#[gpui_kit::test]
async fn a_new_tab_left_without_a_name_and_rules_is_gone_again(cx: &mut TestAppContext) {
    let demo = sorted_demo(cx, 1).await;
    let before = kept(&demo, cx);
    click(&demo, cx, "new-tab");
    let made = kept(&demo, cx).len();
    demo.press(cx, "escape");
    assert_eq!((made, kept(&demo, cx)), (before.len() + 1, before.clone()), "Esc");

    click(&demo, cx, "new-tab");
    click(&demo, cx, "category-row-updates");
    assert_eq!(kept(&demo, cx), before, "another row opened");
    demo.press(cx, "escape");

    click(&demo, cx, "new-tab");
    demo.run(cx, &|inbox, window, cx| {
        inbox.show_category(Category::Primary, window, cx);
    });
    assert_eq!(kept(&demo, cx), before, "the list of a tab opened");

    click(&demo, cx, "new-tab");
    click(&demo, cx, "rule-subject");
    type_in(&demo, cx, "rehearsal");
    demo.press(cx, "escape");
    let tab = cx.update(|cx| demo.mail.read(cx).settings().categories.tabs[1].category);
    assert_eq!(
        (kept(&demo, cx)[1].as_str(), rules(&demo, cx, tab)),
        ("New tab", vec![subject("rehearsal")]),
        "one with a rule stays"
    );
}

#[gpui_kit::test]
async fn asking_again_for_a_new_tab_goes_back_to_the_empty_one(cx: &mut TestAppContext) {
    let demo = sorted_demo(cx, 1).await;
    let before = kept(&demo, cx);
    let ask = |cx: &mut TestAppContext, button: &'static str| {
        click(&demo, cx, button);
        let editor = editor(&demo, cx).unwrap();
        cx.update(|cx| editor.read(cx).opened())
    };
    let made = ask(cx, "new-tab");
    click(&demo, cx, "rule-subject");
    assert_eq!(
        (ask(cx, "add-tab"), kept(&demo, cx).len()),
        (made, before.len() + 1)
    );
    type_in(&demo, cx, "Choir");
    demo.press(cx, "enter");
    demo.press(cx, "escape");
    let mut named = before;
    named.insert(1, "Choir".to_owned());
    assert_eq!(kept(&demo, cx), named);
}

#[gpui_kit::test]
async fn a_new_tab_is_discarded_off_the_ui_thread_and_only_once(cx: &mut TestAppContext) {
    let demo = sorted_demo(cx, 1).await;
    let before = kept(&demo, cx);
    click(&demo, cx, "new-tab");
    let toasts = |cx: &mut TestAppContext| {
        cx.update_window(demo.window, |_, window, cx| window.notifications(cx).len())
            .unwrap()
    };
    let said = toasts(cx);
    let editor = editor(&demo, cx).unwrap();
    cx.update_window(demo.window, |_, window, cx| {
        editor.update(cx, |editor, cx| {
            editor.focus.focus(window, cx);
            let tab = editor.opened().unwrap();
            editor.delete(tab, "New tab".into(), cx);
        });
    })
    .unwrap();
    let under_way = kept(&demo, cx).len();
    cx.run_until_parked();
    assert_eq!(under_way, before.len() + 1);
    assert_eq!((kept(&demo, cx), toasts(cx)), (before, said));
}

/// Quits with a new tab open, its window closed first or not, and has the store without that tab.
async fn quit_with_a_new_tab(cx: &mut TestAppContext, close_first: bool) {
    let demo = sorted_demo(cx, 1).await;
    click(&demo, cx, "new-tab");
    let stored = |cx: &mut TestAppContext| {
        let settings = cx.update(|cx| demo.mail.read(cx).store().settings());
        settings.unwrap().categories.tabs.len()
    };
    let made = stored(cx);
    drop(demo.inbox);
    if close_first {
        cx.update_window(demo.window, |_, window, _| window.remove_window())
            .unwrap();
    }
    cx.quit();
    assert_eq!(stored(cx), made - 1);
}

#[gpui_kit::test]
async fn quitting_with_a_new_tab_open_leaves_none_behind(cx: &mut TestAppContext) {
    quit_with_a_new_tab(cx, false).await;
}

#[gpui_kit::test]
async fn closing_the_last_window_with_a_new_tab_open_leaves_none_behind(cx: &mut TestAppContext) {
    quit_with_a_new_tab(cx, true).await;
}

#[gpui_kit::test]
async fn return_and_comma_add_a_rule_and_backspace_removes_the_last(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Choir"]).await;
    edit(&demo, cx, made[0]);
    click(&demo, cx, "rule-subject");
    type_in(&demo, cx, "rehearsal,");
    type_in(&demo, cx, "score");
    demo.press(cx, "enter");
    let added = (chips(&demo, cx, "rule-subject"), rules(&demo, cx, made[0]));
    demo.press(cx, "backspace");
    let left = (chips(&demo, cx, "rule-subject"), rules(&demo, cx, made[0]));
    click(&demo, cx, "rule-list");
    type_in(&demo, cx, "singers.choir.example");
    demo.press(cx, "enter");
    assert_eq!(
        (added, left),
        (
            (
                vec!["rehearsal".into(), "score".into()],
                vec![subject("rehearsal"), subject("score")]
            ),
            (vec!["rehearsal".into()], vec![subject("rehearsal")])
        )
    );
    let list = TabRule::List("singers.choir.example".into());
    assert!(rules(&demo, cx, made[0]).contains(&list));
    assert_eq!(chips(&demo, cx, "rule-list"), ["singers.choir.example"]);
}

#[gpui_kit::test]
async fn from_offers_contacts_and_takes_a_bare_domain(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Choir"]).await;
    edit(&demo, cx, made[0]);
    click(&demo, cx, "rule-from");
    type_in(&demo, cx, "Mar");
    let offered = says(&demo, cx, "rule-from-suggestion-0").is_some();
    demo.press(cx, "enter");
    let contact = chips(&demo, cx, "rule-from");
    type_in(&demo, cx, "reed.example,");
    let both = rules(&demo, cx, made[0]);
    type_in(&demo, cx, "nobody");
    demo.press(cx, "enter");
    assert!(offered, "a contact is offered");
    assert_eq!(contact, ["Mara Lindqvist"]);
    assert_eq!(both, [from("mara@choir.example"), from("reed.example")]);
    assert_eq!(rules(&demo, cx, made[0]), both, "a name is no sender");
    assert!(says(&demo, cx, "failed/rule-from").is_some());
}

#[gpui_kit::test]
async fn a_list_pasted_over_a_name_adds_its_rules_and_not_the_contact_offered_for_the_name(
    cx: &mut TestAppContext,
) {
    let (demo, made) = choir(cx, &["Choir"]).await;
    edit(&demo, cx, made[0]);
    click(&demo, cx, "rule-from");
    let paste = |cx: &mut TestAppContext, text: &str| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        demo.press(cx, "ctrl-v");
    };
    type_in(&demo, cx, "Mar");
    demo.press(cx, "ctrl-a");
    paste(cx, "reed.example, park.example");
    let domains = [from("reed.example"), from("park.example")];
    assert_eq!(rules(&demo, cx, made[0]), domains);

    type_in(&demo, cx, "Mar");
    paste(cx, ", lindqvist.example");
    let [reed, park] = domains;
    assert_eq!(
        rules(&demo, cx, made[0]),
        [reed, park, from("mara@choir.example"), from("lindqvist.example")],
        "the contact offered for the name before the comma, and what follows it"
    );
}

#[gpui_kit::test]
async fn the_list_beside_follows_the_typing_and_names_the_rule(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Choir"]).await;
    edit(&demo, cx, made[0]);
    assert_eq!(beside(&demo, cx), Vec::<String>::new());
    click(&demo, cx, "rule-subject");
    type_in(&demo, cx, "rehearsal");
    let too_soon = beside(&demo, cx).len();
    pause(cx);
    let typed = beside(&demo, cx);
    let saved = rules(&demo, cx, made[0]);
    demo.press(cx, "enter");
    click(&demo, cx, "rule-from");
    type_in(&demo, cx, "mara@choir.example,");
    pause(cx);
    let both = beside(&demo, cx);
    assert_eq!((too_soon, typed.len(), saved), (0, 1, Vec::new()), "{typed:?}");
    assert!(typed[0].contains("The rehearsal moved") && typed[0].ends_with(", rehearsal"));
    assert_eq!(both.len(), 3, "{both:?}");
    let marked = both.iter().filter(|row| row.ends_with(", Mara")).count();
    assert_eq!(marked, 2, "{both:?}");
    assert_eq!(
        says(&demo, cx, "tab-summary").as_deref(),
        Some("3 messages in your Inbox belong here")
    );
}

#[gpui_kit::test]
async fn what_an_upper_tab_takes_is_listed_under_the_upper_tabs_rule(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Bus", "Choir"]).await;
    keep_rules(&demo, cx, made[0], &[subject("rehearsal")]);
    keep_rules(
        &demo,
        cx,
        made[1],
        &[from("mara@choir.example"), from("tom@reed.example")],
    );
    edit(&demo, cx, made[1]);
    let rows = beside(&demo, cx);
    assert_eq!(rows.len(), 3, "{rows:?}");
    let above: Vec<_> = rows
        .iter()
        .filter(|row| row.contains("rehearsal moved"))
        .collect();
    assert!(above[0].ends_with(", Bus \u{b7} rehearsal"), "{above:?}");
    assert_eq!(
        says(&demo, cx, "tab-summary").as_deref(),
        Some("2 messages belong here, 1 to a tab above")
    );
}

#[gpui_kit::test]
async fn a_tab_that_would_take_nothing_says_what_to_do(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Choir"]).await;
    edit(&demo, cx, made[0]);
    let empty = says(&demo, cx, "tab-summary");
    click(&demo, cx, "rule-subject");
    type_in(&demo, cx, "nothing like it");
    pause(cx);
    let unmatched = says(&demo, cx, "tab-summary");
    assert_eq!(
        (empty.as_deref(), unmatched.as_deref()),
        (
            Some("Add a rule, or drag a message onto the tab."),
            Some("Nothing in your Inbox matches yet.")
        )
    );
}

#[gpui_kit::test]
async fn the_order_changes_by_the_grip_and_by_alt_and_the_arrows(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Bus", "Choir"]).await;
    demo.run(cx, &|inbox, window, cx| {
        inbox.edit_tabs(window, cx);
    });
    let drag = |cx: &mut TestAppContext, grip: Category, onto: Category| {
        let grip = SharedString::from(format!("grip-{}", grip.key()));
        let line = SharedString::from(format!("tab-line-{}", onto.key()));
        cx.update_window(demo.window, |_, window, cx| window.drag_to(grip, line, cx))
            .unwrap();
        cx.run_until_parked();
        kept(&demo, cx)[..4].join(" ")
    };
    let mut orders = vec![drag(cx, made[0], made[1])];
    orders.push(drag(cx, Category::Updates, Category::Primary));

    let focused = made[0];
    demo.run(cx, &move |inbox, window, cx| {
        inbox.edit_tabs(window, cx).update(cx, |editor, cx| {
            editor.focus_of(focused, cx).focus(window, cx);
        });
    });
    for key in ["alt-up", "alt-up", "alt-up", "alt-down"] {
        demo.press(cx, key);
        orders.push(kept(&demo, cx)[..4].join(" "));
    }
    assert_eq!(
        orders,
        [
            "Primary Choir Bus Updates",
            "Primary Updates Choir Bus",
            "Primary Updates Bus Choir",
            "Primary Bus Updates Choir",
            "Primary Bus Updates Choir",
            "Primary Updates Bus Choir",
        ]
    );
    let grip = says(&demo, cx, "grip-primary");
    assert_eq!(grip, None, "Primary stays first");
}

#[gpui_kit::test]
async fn deleting_a_tab_asks_first_and_undo_brings_it_back(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Choir"]).await;
    let taken = [from("mara@choir.example")];
    keep_rules(&demo, cx, made[0], &taken);
    let inbox = demo.mailbox(cx, MailboxRole::Inbox);
    let held = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let store = demo.mail.read(cx).store();
            store.threads_filed(&[inbox], &made).unwrap().len()
        })
    };
    let (before, order) = (held(cx), kept(&demo, cx));
    edit(&demo, cx, made[0]);
    click(&demo, cx, "delete-tab");
    let asked = cx
        .update_window(demo.window, |_, window, cx| window.has_active_dialog(cx))
        .unwrap();
    demo.press(cx, "escape");
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    let cancelled = kept(&demo, cx);
    click(&demo, cx, "delete-tab");
    demo.press(cx, "enter");
    let deleted = kept(&demo, cx);
    assert_eq!((before, asked, &cancelled), (2, true, &order));
    assert!(!deleted.contains(&"Choir".to_owned()), "{deleted:?}");

    undo(&demo, cx);
    assert_eq!(
        (kept(&demo, cx), rules(&demo, cx, made[0]), held(cx)),
        (order, taken.to_vec(), before)
    );
}

#[gpui_kit::test]
async fn leaving_while_a_tab_is_deleted_still_offers_undo(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Choir"]).await;
    let order = kept(&demo, cx);
    edit(&demo, cx, made[0]);
    let editor = editor(&demo, cx).unwrap();
    cx.update_window(demo.window, |_, window, cx| {
        editor.update(cx, |editor, cx| {
            editor.focus.focus(window, cx);
            editor.delete(made[0], "Choir".into(), cx);
        });
    })
    .unwrap();
    let under_way = kept(&demo, cx);
    demo.press(cx, "escape");
    let left = cx.update(|cx| demo.inbox.read(cx).tab_editor().is_none());
    let deleted = kept(&demo, cx);
    assert_eq!((under_way, left), (order.clone(), true));
    assert!(!deleted.contains(&"Choir".to_owned()), "{deleted:?}");
    assert!(says(&demo, cx, "undo").is_some(), "Undo is offered");

    undo(&demo, cx);
    assert_eq!(kept(&demo, cx), order);
}

#[gpui_kit::test]
async fn an_action_of_the_palette_runs_beside_an_open_row(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Choir"]).await;
    edit(&demo, cx, made[0]);
    demo.press(cx, crate::keys::PALETTE);
    type_in(&demo, cx, "Settings");
    demo.press(cx, "enter");
    assert!(settings_area(&demo, cx).is_some());
}

#[gpui_kit::test]
async fn a_used_name_is_refused_under_the_field_and_the_old_one_stays(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Choir"]).await;
    edit(&demo, cx, made[0]);
    let field = SharedString::from(format!("failed/category-name-{}", made[0].key()));
    type_in(&demo, cx, "updates");
    let typed = says(&demo, cx, field.clone());
    demo.press(cx, "enter");
    let kept_name = kept(&demo, cx)[1].clone();
    let shown = cx.update(|cx| {
        let editor = demo.inbox.read(cx).tab_editor().unwrap().read(cx);
        let open = editor.open.as_ref().unwrap();
        open.name.read(cx).value().to_string()
    });
    assert!(typed.is_some_and(|why| why.contains("There is a tab called Updates already.")));
    assert!(says(&demo, cx, field).is_some(), "the reason stays");
    assert_eq!((kept_name.as_str(), shown.as_str()), ("Choir", "Choir"));
}

/// Through the settings, since saving one puts their language back in use.
fn choose_the_test_language(demo: &Demo, cx: &mut TestAppContext) {
    let choose = |settings: &mut Settings| settings.language = Some("en-XA".to_owned());
    demo.mail
        .update(cx, |mail, cx| mail.change_settings(choose, cx).unwrap());
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn a_name_another_tab_shows_is_refused_in_the_test_language(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Choir"]).await;
    choose_the_test_language(&demo, cx);
    let shown = category_label(Category::Updates);
    edit(&demo, cx, made[0]);
    let field = SharedString::from(format!("failed/category-name-{}", made[0].key()));
    type_in(&demo, cx, &shown.to_lowercase());
    let typed = says(&demo, cx, field.clone());
    demo.press(cx, "enter");
    assert!(typed.is_some_and(|why| why.contains(&*shown)));
    assert!(says(&demo, cx, field).is_some_and(|why| why.contains(&*shown)));
    assert_eq!(kept(&demo, cx)[1], "Choir");
}

#[gpui_kit::test]
async fn an_english_name_no_tab_shows_is_accepted_in_the_test_language(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Choir"]).await;
    choose_the_test_language(&demo, cx);
    let shown = |cx: &mut TestAppContext, tab| {
        cx.update(|cx| category_name(&demo.mail.read(cx).settings().categories, tab))
    };
    edit(&demo, cx, made[0]);
    type_in(&demo, cx, "Updates");
    demo.press(cx, "enter");
    let field = SharedString::from(format!("failed/category-name-{}", made[0].key()));
    assert_eq!(says(&demo, cx, field), None);
    assert_eq!(shown(cx, made[0]), "Updates");
    assert_eq!(shown(cx, Category::Updates), category_label(Category::Updates));

    edit(&demo, cx, Category::Updates);
    type_in(&demo, cx, "News");
    demo.press(cx, "enter");
    assert_eq!(shown(cx, Category::Updates), "News");
    edit(&demo, cx, Category::Updates);
    type_in(&demo, cx, &category_label(Category::Updates));
    demo.press(cx, "enter");
    assert_eq!(shown(cx, Category::Updates), category_label(Category::Updates));
}

#[gpui_kit::test]
async fn esc_and_done_go_back_to_the_message_that_was_open(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Choir"]).await;
    let shown = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let reader = demo.inbox.read(cx).reader().read(cx);
            reader.shown().map(|(_, message)| message)
        })
    };
    demo.press(cx, "j");
    demo.press(cx, "j");
    demo.press(cx, "enter");
    let before = shown(cx);
    assert!(before.is_some());
    edit(&demo, cx, made[0]);
    demo.press(cx, "escape");
    assert_eq!((editor(&demo, cx).is_none(), shown(cx)), (true, before), "Esc");

    // Its rules take the message to the tab meanwhile.
    edit(&demo, cx, made[0]);
    click(&demo, cx, "rule-from");
    type_in(&demo, cx, "choir.example,reed.example,park.example,example.com,");
    demo.mail.update(cx, |mail, cx| {
        crate::demo::file(mail.store_mut()).unwrap();
        mail.reload(cx);
    });
    let left = demo.run(cx, &|_, _, _| ());
    assert_eq!(left, 0, "Primary is empty behind the editor");
    click(&demo, cx, "tabs-done");
    assert_eq!((editor(&demo, cx).is_none(), shown(cx)), (true, before), "Done");
}

#[gpui_kit::test]
async fn an_open_compose_panel_stays_while_the_tabs_are_edited(cx: &mut TestAppContext) {
    let demo = sorted_demo(cx, 1).await;
    demo.press(cx, "c");
    let writing = cx.update(|cx| demo.inbox.read(cx).compose().map(Entity::entity_id));
    assert!(writing.is_some());
    right_click(&demo, cx, "category-updates");
    menu_items(&demo, cx);
    demo.press(cx, "down");
    demo.press(cx, "enter");
    let opened = editor(&demo, cx)
        .expect("Rename and rules")
        .read_with(cx, |editor, _| editor.opened());
    assert_eq!(opened, Some(Category::Updates));
    click(&demo, cx, "tabs-done");
    let after = cx.update(|cx| demo.inbox.read(cx).compose().map(Entity::entity_id));
    assert_eq!((editor(&demo, cx).is_none(), after), (true, writing));
}

#[gpui_kit::test]
async fn below_1000_px_the_editor_fills_the_pane_and_counts_its_mail(cx: &mut TestAppContext) {
    let (demo, made) = choir(cx, &["Choir"]).await;
    keep_rules(&demo, cx, made[0], &[from("mara@choir.example")]);
    edit(&demo, cx, made[0]);
    let shown = |cx: &mut TestAppContext| {
        ["tab-editor", "list-column", "tab-preview"].map(|id| says(&demo, cx, id).is_some())
    };
    let wide = shown(cx);
    cx.simulate_window_resize(demo.window, theme::narrow_window_size());
    cx.run_until_parked();
    assert_eq!((wide, shown(cx)), ([true; 3], [true, false, false]));
    assert_eq!(
        says(&demo, cx, "tab-summary").as_deref(),
        Some("2 messages in your Inbox belong here")
    );
    demo.press(cx, "escape");
    assert_eq!(shown(cx), [false, true, false], "back to the list");
}

#[gpui_kit::test]
async fn a_row_in_settings_opens_in_the_editor(cx: &mut TestAppContext) {
    let demo = sorted_demo(cx, 1).await;
    demo.press(cx, "ctrl-,");
    demo.run(cx, &|inbox, window, cx| {
        let settings = inbox.settings().expect("Settings show").clone();
        settings.update(cx, |settings, cx| settings.show(Area::Inbox, window, cx));
    });
    click(&demo, cx, "category-row-social");
    let opened = editor(&demo, cx).map(|editor| editor.read_with(cx, |editor, _| editor.opened()));
    assert_eq!(
        (settings_area(&demo, cx), opened),
        (None, Some(Some(Category::Social)))
    );
    demo.press(cx, "escape");
    assert_eq!(tabs(&demo, cx)[0], "[Primary]");
}
