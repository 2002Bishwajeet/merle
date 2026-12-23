#!/usr/bin/env bash
set -euo pipefail

# "Draft and send take `format`: `text` (default) or `markdown`; an optional `html` field accepts
# an allowlist subset (headings, paragraphs, lists, tables, links, bold/italic, code, blockquote,
# inline images by cid)."
cargo nextest run -p mail-mcp --test formats -E 'test(a_markdown_draft_goes_out_as_html_with_a_plain_text_part) | test(an_html_draft_keeps_the_allowed_subset) | test(send_email_takes_format_and_html) | test(revise_draft_changes_the_format) | test(body_and_html_together_are_refused) | test(a_text_draft_stays_plain)'

# "Output is sanitised with an allowlist sanitiser (ammonia or equivalent): no script, style
# attributes beyond a fixed set, forms, iframes, event handlers, remote images or tracking pixels;
# links keep their visible URL (tests with an XSS corpus)."
cargo nextest run -p mail-mime --lib -E 'test(agent_html)'
cargo nextest run -p mail-mcp --test formats -E 'test(an_html_draft_drops_the_xss_corpus) | test(a_markdown_link_shows_its_address)'

# "The message is multipart/alternative with a plain-text part generated from the same source,
# and replies quote the original below in both parts."
cargo nextest run -p mail-mcp --test formats -E 'test(a_markdown_draft_goes_out_as_html_with_a_plain_text_part) | test(an_html_draft_has_a_plain_text_part_from_the_same_html) | test(a_reply_quotes_the_original_in_both_parts)'
cargo nextest run -p mail-mime --lib -E 'test(written_html)'

# "The approval card renders the HTML exactly as sent, with the same renderer as the reader
# (Blitz), and the plain-text part is one tab away."
cargo nextest run -p app --lib -E 'test(the_approval_card_renders_the_html_as_sent) | test(the_approval_card_shows_the_plain_text_part_one_tab_away)'

# "Inline images reuse the attachments path (cid references) and count toward its limits."
cargo nextest run -p mail-mcp --test formats -E 'test(an_inline_image_goes_by_cid) | test(inline_images_count_toward_the_attachment_limits) | test(an_inline_file_that_is_not_an_image_is_refused)'
