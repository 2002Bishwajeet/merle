//! Render time and memory for one corpus message, for `docs/spikes/html-rendering.md` (#12).
//! Run it once per message so each gets a fresh process:
//!
//! ```text
//! cargo run --release -p mail-render --example measure -- 01-newsletter-tables.eml [width] [scale]
//! ```

use std::time::{Duration, Instant};

use mail_mime::{SanitizedHtml, parse, sanitize_html};
use mail_render::{Page, Paper, Remote, Session, Tile, open, to_markdown};

const CORPUS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../mime/tests/corpus");
const RUNS: usize = 5;

#[allow(clippy::print_stdout)] // guard: the example prints a results table
fn main() {
    let mut args = std::env::args().skip(1);
    let name = args.next().expect("a corpus file name");
    let width: f32 = args.next().map_or(640., |arg| arg.parse().expect("a width"));
    let scale: f32 = args.next().map_or(1., |arg| arg.parse().expect("a scale"));
    let raw = std::fs::read(format!("{CORPUS}/{name}")).expect("the corpus file");
    let message = parse(&raw);
    let html = sanitize_html(message.html.as_deref().unwrap_or_default(), &message.attachments);

    let started = Instant::now();
    let tiny = SanitizedHtml {
        html: "<p>warm-up</p>".to_owned(),
        ..SanitizedHtml::default()
    };
    render(&tiny, width, scale);
    let warm_up = started.elapsed();

    std::fs::write("/proc/self/clear_refs", "5").expect("reset VmHWM");
    let base = kib("VmRSS");
    let started = Instant::now();
    let (page, tiles) = render(&html, width, scale);
    let first = started.elapsed();
    let held = kib("VmRSS").saturating_sub(base);
    let peak = kib("VmHWM").saturating_sub(base);
    let pixels: usize = tiles.iter().map(|tile| tile.rgba.len()).sum();
    let size = format!("{}×{}", page.width, page.height.ceil());
    drop(tiles);

    let mut warm: Vec<Duration> = (0..RUNS)
        .map(|_| {
            let started = Instant::now();
            render(&html, width, scale);
            started.elapsed()
        })
        .collect();
    warm.sort();
    let started = Instant::now();
    let markdown = to_markdown(&html.html);
    let markdown_time = started.elapsed();

    println!(
        "| {name} | {size} | {first:.0?} | {median:.0?} | {pixels} | {held} | {peak} | {markdown_time:.1?} | {} | {warm_up:.0?} |",
        markdown.len(),
        median = warm[RUNS / 2],
        pixels = pixels / 1024,
    );
}

/// `html` laid out and every tile of it painted, as the reader painted it before #55.
fn render(html: &SanitizedHtml, width: f32, scale: f32) -> (Page, Vec<Tile>) {
    let (page, document) = open(
        html,
        &[],
        width,
        scale,
        Remote::Blocked,
        Paper::White,
        &Session::default(),
    )
    .expect("renders")
    .expect("not cancelled");
    let tiles = (0..page.tiles())
        .filter_map(|index| document.paint(index).expect("paints"))
        .collect();
    (page, tiles)
}

fn kib(field: &str) -> usize {
    let status = std::fs::read_to_string("/proc/self/status").expect("Linux /proc");
    status
        .lines()
        .find_map(|line| line.strip_prefix(field)?.strip_prefix(':'))
        .and_then(|value| value.split_whitespace().next()?.parse().ok())
        .expect("the field")
}
