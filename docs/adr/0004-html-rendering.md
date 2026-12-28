# ADR-0004: HTML email rendering

Status: accepted (2026-12-10), decided by the spike in #12 (`docs/spikes/html-rendering.md`).

## Decision
1. **Blitz is the reader's renderer.** `crates/render` (`mail-render`) lays out the sanitised HTML with Blitz (`blitz-dom`/`blitz-html`/`blitz-paint` 0.3.0-beta.7: Stylo, Taffy, Parley) at the reader's width and scale factor, paints it with `vello_cpu` into bands of at most 2,048 rows, and the reader shows the bands as GPUI images with a hotspot over each line of each link (http, https and mailto open in the system browser). Rendering runs on a background thread. The approach is Aviary's (Apache-2.0), copied with attribution in `THIRD_PARTY_NOTICES.md`; no Blitz patches were needed, so Blitz comes from crates.io.
2. **Markdown is the fallback.** The sanitised HTML is converted with `htmd` (Apache-2.0) and shown with GPUI Kit's `TextView::markdown`. The reader uses it when the user picks "Simplified" (`shift-v`) and whenever Blitz fails or panics. Previews and search text should come from the same conversion, not from Blitz.
3. **No webview.** wry or a Chromium child process stays rejected: 100 MB+ per process defeats the memory goal.

## Evidence
Five corpus newsletters were rendered with both renderers in the reader, and the screenshots were compared (`scripts/ui/reader.txt`). The five are a tables digest, an essay, a receipt with nested tables, release notes with a code block, and a promo with columns and a dark hero. Blitz kept the senders' layouts, colours, tables, buttons and typography. The Markdown fallback kept the text, headings, links and code blocks, and lost the layout.

At 593 px a render takes 6–13 ms in release, up to ~20 ms at scale factor 2, after one font scan of 30–55 ms per process. A message holds 1.5–3.5 MB while open, or 4.5–11 MB at scale factor 2, which is mostly its pixels. Idle RSS of the real window with a newsletter open went from 214–217 MB to 240–247 MB, mostly Blitz and Stylo code pages. Details and limits: `docs/spikes/html-rendering.md`.

## Rules regardless of option
Sanitise first. Remote content (images, CSS, fonts, tracking pixels) blocked by default; "load remote content" per message (`i`), reset when another message is opened, or always for a sender the user chose (#55), or for every sender once the user has turned that on in Settings (owner, 25 Dec 2026). Never by itself in Junk, and never at all in a message that was encrypted (OpenPGP or S/MIME): not per message, not for a chosen sender and not with that setting, because a remote address could carry the decrypted text out (EFAIL) (owner, 29 Dec 2026). Tracking pixels are dropped in every case. No JavaScript, ever.

## Consequences
- The page is pixels, but its document stays alive on its own thread while the message is open (#55): a press and drag on the page select text through Blitz, Ctrl/Cmd-C copies it, and Ctrl/Cmd-F finds and highlights text. Screen readers don't get the page's text yet; links are exposed as `Role::Link` hotspots with their text as the label, and the body's description offers Simplified view (`shift-v`), the accessible path until Blitz's AccessKit tree is bridged.
- The mime sanitiser strips `<style>`, `class` and body attributes, so senders' stylesheets never reach Blitz. Inline styles and table attributes carry most newsletters; loosening the sanitiser to keep scoped `<style>` is a follow-up.
- Pages are painted in tiles of 256 physical rows (#55), only those the viewport shows plus one above and one below; five seconds after the last scroll only the visible ones are kept, and closing the window to the tray drops the reader with its tiles and document. A reader 720 logical pixels wide and 860 tall at scale 2 holds at most ten tiles, 14 MiB, however long the message. GPUI images are BGRA, so tiles keep their (opaque) alpha byte. Pages longer than 2^18 rows are cut off, and the reader says so under the page.
- Remote content stays blocked by default; the bar loads it once (`i`) or always for the sender, a choice kept in the store (#55), except in a decrypted message, where it never loads. Remote fetches connect only to public addresses: the resolver drops loopback, private, link-local, CGNAT, documentation and multicast addresses, so DNS rebinding can't reach the LAN, and the environment's proxy is ignored, since a proxy would resolve the name itself.
