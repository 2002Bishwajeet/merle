//! `merle --check-spelling` asks the system's real spell checker, which only macOS and Windows have and no
//! test on Linux can reach: CI runs it on both. So it does with what draws text there, whether it joins the
//! letters of Hindi, for which Merle brings no font. Debug builds only.

use std::ops::Range;
use std::time::{Duration, Instant};

use engine::SpellCheck;
use gpui_kit::{App, BackgroundExecutor, FutureExt as _, GlyphId, Hsla, TextRun, WindowTextSystem, font, px};

use super::system::{self, Dictionary};
use super::{Languages, SUGGESTIONS};
use crate::theme::{REM_SIZE, TextRole};

const WAIT: Duration = Duration::from_secs(60);
/// How long a word just added may still be marked in a message opened next.
const ADDED: Duration = Duration::from_secs(10);
/// After the accent and the emoji, bytes and UTF-16 units no longer count alike.
const LINE: &str = "The café 😀 will recieve it today";
const RIGHT: &str = "The café 😀 will receive it today";
const MADE_UP: &str = "The zorvelqin will receive it today";

/// Runs the check on a background thread, as Merle does, while the main one runs its loop. Ends the program.
pub fn check_system_spelling() {
    mail_service::diagnostics::log_to_stderr();
    // Without a screen, Windows has nothing that lays out text.
    let app = match cfg!(windows) {
        true => gpui_kit::application(),
        false => gpui_kit::platform::headless(),
    };
    app.run(|cx| {
        let letters = check_letters(cx);
        let timers = cx.background_executor().clone();
        let checking = cx.background_executor().spawn(check(timers.clone()));
        cx.spawn(async move |_| {
            let checked = checking.with_timeout(WAIT, &timers).await;
            let failure = checked.map_or_else(|_| Some("it doesn't answer".to_owned()), Result::err);
            if let Some(failure) = &failure {
                log::error!("the system's spell checker: {failure}");
            }
            if let Err(failure) = &letters {
                log::error!("the letters of Hindi: {failure}");
            }
            #[allow(clippy::exit)] // guard: macOS ends the program itself when its loop does, always with 0
            std::process::exit(i32::from(failure.is_some() || letters.is_err()));
        })
        .detach();
    });
}

/// Lays out two syllables of Hindi in Merle's own font, which has none of their letters: "क्ष", whose three
/// characters are one letter, and "कि", whose second one is written before the first.
fn check_letters(cx: &App) -> Result<(), String> {
    crate::assets::load_fonts(cx).map_err(|error| error.to_string())?;
    let text_system = WindowTextSystem::new(cx.text_system().clone());
    let size = TextRole::Label.size().to_pixels(px(REM_SIZE));
    let lay_out = |text: &'static str| {
        let run = TextRun {
            len: text.len(),
            font: font("Inter"),
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = text_system.layout_line(text, size, &[run], None);
        let mut glyphs: Vec<_> = line
            .runs
            .iter()
            .flat_map(|run| run.glyphs.iter())
            .map(|glyph| (f32::from(glyph.position.x), glyph.id))
            .collect();
        glyphs.sort_by(|(left, _), (right, _)| left.total_cmp(right));
        glyphs.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
    };
    let [joined, letter, syllable] = ["क्ष", "क", "कि"].map(lay_out);
    log::info!("Hindi is laid out as {joined:?}, {letter:?} and {syllable:?}");
    let missing = [&joined, &letter, &syllable]
        .iter()
        .any(|glyphs| glyphs.contains(&GlyphId(0)));
    if missing || letter.len() != 1 {
        return Err(format!("no font has them: {joined:?}, {letter:?}, {syllable:?}"));
    }
    if joined.len() != 1 {
        return Err(format!("क्ष isn't joined: {joined:?}"));
    }
    if syllable.len() != 2 || syllable.last() != letter.last() {
        return Err(format!(
            "the sign of कि isn't before its letter: {syllable:?}, {letter:?}"
        ));
    }
    Ok(())
}

async fn check(timers: BackgroundExecutor) -> Result<(), String> {
    let languages = Languages::load().await;
    let english = languages
        .nearest("en_US")
        .ok_or_else(|| format!("no English among {languages:?}"))?;
    let system = languages
        .checked_in(&SpellCheck::System)
        .ok_or_else(|| format!("no dictionary for the system's language: {languages:?}"))?;
    let mut asked = vec![Some(english), system];
    asked.dedup();
    for language in asked {
        check_in(language, &timers)
            .await
            .map_err(|failure| format!("{failure}, in {language:?} of {languages:?}"))?;
    }
    Ok(())
}

async fn check_in(language: Option<&str>, timers: &BackgroundExecutor) -> Result<(), String> {
    let dictionary = open(language).await?;
    expect(&dictionary, LINE, &["recieve"]).await?;
    expect(&dictionary, RIGHT, &[]).await?;
    let word = word_in(LINE, "recieve");
    let suggestions = dictionary.suggestions(LINE, word).await;
    if suggestions.len() > SUGGESTIONS || !suggestions.iter().any(|word| word == "receive") {
        return Err(format!("suggested {suggestions:?}"));
    }
    if system::KEEPS_WORDS {
        expect(&dictionary, MADE_UP, &["zorvelqin"]).await?;
        dictionary.learn("zorvelqin").await;
        let added = expect_added(language, timers).await;
        dictionary.forget("zorvelqin").await;
        added?;
    }
    Ok(())
}

async fn open(language: Option<&str>) -> Result<Dictionary, String> {
    let dictionary = Dictionary::open(language).await;
    dictionary.ok_or_else(|| "can't open the dictionary".to_owned())
}

/// Waits until a dictionary opened anew, as the next message does, has the word added.
async fn expect_added(language: Option<&str>, timers: &BackgroundExecutor) -> Result<(), String> {
    let added = Instant::now();
    loop {
        let known = expect(&open(language).await?, MADE_UP, &[]).await;
        let passed = added.elapsed();
        match known {
            Ok(()) => {
                log::info!("the system knew the word added after {passed:?}");
                return Ok(());
            }
            Err(failure) if passed > ADDED => return Err(format!("{failure} {passed:?} after it was added")),
            Err(_) => timers.timer(Duration::from_millis(100)).await,
        }
    }
}

fn word_in(line: &str, word: &str) -> Range<usize> {
    let start = line.find(word).unwrap_or_default();
    start..start + word.len()
}

async fn expect(dictionary: &Dictionary, line: &str, words: &[&str]) -> Result<(), String> {
    let found = dictionary.misspelt(line).await;
    let expected: Vec<_> = words.iter().map(|word| word_in(line, word)).collect();
    if found == expected {
        return Ok(());
    }
    let found: Vec<_> = found.into_iter().map(|range| &line[range]).collect();
    Err(format!("found {found:?} in {line:?}, not {words:?}"))
}
