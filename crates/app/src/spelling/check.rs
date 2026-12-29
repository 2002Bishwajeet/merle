//! `merle --check-spelling` asks the system's real spell checker, which only macOS and Windows have and no
//! test on Linux can reach: CI runs it on both. Debug builds only.

use std::ops::Range;
use std::time::Duration;

use engine::SpellCheck;
use gpui_kit::FutureExt as _;

use super::system::{self, Dictionary};
use super::{Languages, SUGGESTIONS};

const WAIT: Duration = Duration::from_secs(60);
/// After the accent and the emoji, bytes and UTF-16 units no longer count alike.
const LINE: &str = "The café 😀 will recieve it today";
const RIGHT: &str = "The café 😀 will receive it today";
const MADE_UP: &str = "The zorvelqin will receive it today";

/// Runs the check on a background thread, as Merle does, while the main one runs its loop. Ends the program.
pub fn check_system_spelling() {
    gpui_kit::platform::headless().run(|cx| {
        let timers = cx.background_executor().clone();
        let checking = cx.background_executor().spawn(check());
        cx.spawn(async move |_| {
            let checked = checking.with_timeout(WAIT, &timers).await;
            let failure = checked.map_or_else(|_| Some("it doesn't answer".to_owned()), Result::err);
            #[allow(clippy::print_stderr)] // guard: a check run from a terminal says what it found
            if let Some(failure) = &failure {
                eprintln!("the system's spell checker: {failure}");
            }
            #[allow(clippy::exit)] // guard: macOS ends the program itself when its loop does, always with 0
            std::process::exit(i32::from(failure.is_some()));
        })
        .detach();
    });
}

async fn check() -> Result<(), String> {
    let languages = Languages::load().await;
    let english = languages
        .nearest("en_US")
        .ok_or_else(|| format!("no English among {languages:?}"))?;
    let system = languages
        .checked_in(&SpellCheck::System)
        .ok_or_else(|| format!("no dictionary for the system's language: {languages:?}"))?;
    for language in [Some(english), system] {
        let open = Dictionary::open(language).await;
        let dictionary = open.ok_or_else(|| format!("can't open {language:?}"))?;
        check_in(&dictionary)
            .await
            .map_err(|failure| format!("{failure}, in {language:?} of {languages:?}"))?;
    }
    Ok(())
}

async fn check_in(dictionary: &Dictionary) -> Result<(), String> {
    expect("misspelt", dictionary, LINE, &["recieve"]).await?;
    expect("misspelt", dictionary, RIGHT, &[]).await?;
    let word = word_in(LINE, "recieve");
    let suggestions = dictionary.suggestions(LINE, word).await;
    if suggestions.len() > SUGGESTIONS || !suggestions.iter().any(|word| word == "receive") {
        return Err(format!("suggested {suggestions:?}"));
    }
    if system::KEEPS_WORDS {
        expect("before it is added", dictionary, MADE_UP, &["zorvelqin"]).await?;
        dictionary.learn("zorvelqin").await;
        let added = expect("once it is added", dictionary, MADE_UP, &[]).await;
        dictionary.forget("zorvelqin").await;
        added?;
    }
    Ok(())
}

fn word_in(line: &str, word: &str) -> Range<usize> {
    let start = line.find(word).unwrap_or_default();
    start..start + word.len()
}

async fn expect(when: &str, dictionary: &Dictionary, line: &str, words: &[&str]) -> Result<(), String> {
    let found = dictionary.misspelt(line).await;
    let expected: Vec<_> = words.iter().map(|word| word_in(line, word)).collect();
    if found == expected {
        return Ok(());
    }
    let found: Vec<_> = found.into_iter().map(|range| &line[range]).collect();
    Err(format!("found {found:?} in {line:?} {when}, not {words:?}"))
}
