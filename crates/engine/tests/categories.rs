//! How well the category model (#175) tells the mail the rules leave open, on a small labelled
//! corpus (`categories.tsv`): it learns from the `learn` lines and judges the `judge` ones.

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

#[derive(Default)]
struct Model {
    messages: [u32; 5],
    tokens: HashMap<String, [u32; 5]>,
}

impl Model {
    fn of_the_corpus() -> Self {
        let mut model = Self::default();
        for mail in corpus("learn") {
            let at = place(mail.category);
            model.messages[at] += 1;
            for token in category_tokens(&mail.envelope, mail.text) {
                model.tokens.entry(token).or_default()[at] += 1;
            }
        }
        model
    }

    fn judge(&self, envelope: &Envelope, text: &str) -> Option<Category> {
        let tokens: Vec<Vec<u32>> = category_tokens(envelope, text)
            .iter()
            .map(|token| self.tokens.get(token).copied().unwrap_or_default().into())
            .collect();
        let messages = Category::BUILT_IN.map(|category| (category, self.messages[place(category)]));
        category_by_model(&messages, &tokens)
    }

    /// As a store files it: by the rules, else the model, else what sent it.
    fn file(&self, envelope: &Envelope, text: &str) -> Category {
        category_by_rules(envelope, false, Some(text))
            .or_else(|| self.judge(envelope, text))
            .unwrap_or(fallback_category(envelope.marks))
    }
}

fn place(category: Category) -> usize {
    Category::BUILT_IN
        .iter()
        .position(|&other| other == category)
        .unwrap()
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
    let answers: Vec<_> = judged
        .iter()
        .map(|mail| (mail.category, model.judge(&mail.envelope, mail.text)))
        .collect();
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
