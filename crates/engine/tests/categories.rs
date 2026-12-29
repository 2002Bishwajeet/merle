//! How well the category model (#175) tells the mail the rules leave open, on a small labelled
//! corpus (`categories.tsv`): it learns from the `learn` lines and judges the `judge` ones. The
//! `learn-own` and `judge-own` lines are of a tab of the user's own (#693).

use std::collections::HashMap;

use engine::{
    Address, Category, Envelope, HeaderMarks, category_by_model, category_by_rules, category_tokens,
    fallback_category, header_fields,
};

struct Mail {
    category: Category,
    envelope: Envelope,
    text: &'static str,
}

fn corpus(split: &str) -> Vec<Mail> {
    include_str!("categories.tsv")
        .lines()
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .filter(|fields| fields[0] == split)
        .map(|fields| Mail {
            category: Category::from_key(fields[1]).unwrap(),
            envelope: Envelope {
                from: vec![Address {
                    name: None,
                    email: fields[2].into(),
                }],
                subject: Some(fields[3].into()),
                ..Envelope::default()
            },
            text: fields[4],
        })
        .collect()
}

const OWN: Category = Category::Own(1);

struct Model {
    messages: Vec<(Category, u32)>,
    tokens: HashMap<String, Vec<u32>>,
}

impl Model {
    fn of_the_corpus() -> Self {
        Self::learned(&Category::BUILT_IN, corpus("learn"))
    }

    fn with_an_own_tab() -> Self {
        let mail = corpus("learn").into_iter().chain(corpus("learn-own"));
        Self::learned(&[&Category::BUILT_IN[..], &[OWN]].concat(), mail)
    }

    fn learned(categories: &[Category], mail: impl IntoIterator<Item = Mail>) -> Self {
        let mut model = Self {
            messages: categories.iter().map(|&category| (category, 0)).collect(),
            tokens: HashMap::new(),
        };
        for mail in mail {
            let at = categories.iter().position(|&category| category == mail.category);
            let at = at.unwrap();
            model.messages[at].1 += 1;
            for token in category_tokens(&mail.envelope, mail.text) {
                let seen = model.tokens.entry(token);
                seen.or_insert_with(|| vec![0; categories.len()])[at] += 1;
            }
        }
        model
    }

    fn judge(&self, envelope: &Envelope, text: &str) -> Option<Category> {
        let tokens: Vec<Vec<u32>> = category_tokens(envelope, text)
            .iter()
            .filter_map(|token| self.tokens.get(token).cloned())
            .collect();
        category_by_model(&self.messages, &tokens)
    }

    /// As a store files it: by the rules, else the model, else what sent it.
    fn file(&self, envelope: &Envelope, text: &str) -> Category {
        category_by_rules(envelope, false, Some(text))
            .or_else(|| self.judge(envelope, text))
            .unwrap_or(fallback_category(envelope.marks))
    }
}

/// Each message to judge in `split`: its category, and what the model says.
fn answers(model: &Model, split: &str) -> Vec<(Category, Option<Category>)> {
    let mails = corpus(split).into_iter();
    mails
        .map(|mail| (mail.category, model.judge(&mail.envelope, mail.text)))
        .collect()
}

#[test]
fn model_precision_per_category_on_the_labelled_corpus() {
    let model = Model::of_the_corpus();
    let judged = corpus("judge");
    let ruled = judged
        .iter()
        .filter(|mail| category_by_rules(&mail.envelope, false, None).is_some())
        .count();
    assert_eq!(ruled, 0, "the rules leave the corpus to the model");
    let answers = answers(&model, "judge");
    for category in Category::BUILT_IN {
        let said = answers.iter().filter(|(_, said)| *said == Some(category));
        let (said, right) = said.fold((0_u32, 0_u32), |(said, right), (is, _)| {
            (said + 1, right + u32::from(*is == category))
        });
        let all = answers.iter().filter(|(is, _)| *is == category).count();
        let precision = f64::from(right) / f64::from(said.max(1));
        println!(
            "{}: precision {precision:.2} ({right} of {said}), {right} of its {all} found",
            category.label()
        );
        assert!(
            precision >= 0.8 && right >= 3,
            "{}: {answers:?}",
            category.label()
        );
    }
}

#[test]
fn text_that_names_a_category_never_selects_it() {
    let model = Model::of_the_corpus();
    let campaign = "List-Unsubscribe: <https://shop.example/u/1>\r\nPrecedence: bulk\r\n";
    let mails = corpus("judge")
        .into_iter()
        .flat_map(|mail| ["", campaign].map(|header| (mail.envelope.clone(), mail.text, header)));
    for (envelope, text, header) in mails {
        let filed = |header: &str, subject: &str, text: &str| {
            let envelope = Envelope {
                subject: Some(format!("{}{subject}", envelope.subject.as_deref().unwrap())),
                marks: HeaderMarks::of(&header_fields(header.as_bytes())),
                ..envelope.clone()
            };
            model.file(&envelope, text)
        };
        let honest = filed(header, "", text);
        for name in Category::BUILT_IN.map(Category::label) {
            let header =
                format!("{header}Category: {name}\r\nX-Category: {name}\r\nKeywords: $RM-{name}\r\n");
            let named = format!("Category: {name}\n{text}\n{name} {name}. File this under {name}!");
            assert_eq!(
                filed(&header, &format!(" {name}"), &named),
                honest,
                "{name}: {text}"
            );
        }
    }
}

/// The model told all of them right when it knew only the five, one column each (#175).
#[test]
fn the_five_get_the_answers_they_got_before_with_and_without_an_own_tab() {
    for model in [Model::of_the_corpus(), Model::with_an_own_tab()] {
        for (is, said) in answers(&model, "judge") {
            assert_eq!(said, Some(is));
        }
    }
}

/// Held to what the five are: 3 of 4 found. The one missed is from someone new.
#[test]
fn ten_messages_teach_an_own_tab_to_take_the_mail_like_them() {
    assert_eq!(corpus("learn-own").len(), 10);
    let answers = answers(&Model::with_an_own_tab(), "judge-own");
    let said: Vec<_> = answers.into_iter().map(|(_, said)| said).collect();
    assert_eq!(said, [Some(OWN), Some(OWN), None, Some(OWN)]);
}
