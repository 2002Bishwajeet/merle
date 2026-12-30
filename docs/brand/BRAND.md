# Merle brand

## Name and mark

A merle is a blackbird in French: a small, plain bird that is up before anyone else. The mark is the Phoenician letter mem, the ancestor of our M. Mem began as the Egyptian sign for water, so the letter is drawn as one white wave over a smaller wave, on an Aegean-blue tile. It is a letter for mail, and the water stands for a calm inbox.

## Files

| File | Use |
|---|---|
| `merle-mark.svg` | The master mark. Use it at 48 px and above, on light and dark grounds. |
| `mark-small.svg`, `favicon.svg` | The small mark for 16 to 47 px. It drops the lower wave, enlarges the glyph and deepens its notches. |
| `mark-mono.svg`, `mark-mono-dark.svg` | One-colour mark, with the waves cut out of the tile. Use it for print, stamps, embossing and system tray icons. |
| `wordmark.svg`, `wordmark-dark.svg` | The name alone, as outlines. |
| `lockup.svg`, `lockup-dark.svg` | Mark and name side by side. This is the default. |
| `lockup-stacked.svg`, `lockup-stacked-dark.svg` | Mark above the name, for square spaces. |
| `icons/merle-*.png`, `merle.ico` | App and web icons. The 16 and 32 px files use the small mark. |
| `banner-light.png`, `banner-dark.png` | README banner, shown by colour scheme at 880 px. |
| `social-preview.png` | Link preview (1280×640), set in the repo's Settings → Social preview. |

The master tile works on both grounds, so there is no separate dark mark. It carries its own white strokes, and on the dark ground `#0f1318` the blue tile stands apart at about 2.8:1.

## Palette

| Name | Hex | Role |
|---|---|---|
| Aegean | `#1f5fa6` | The only accent: the mark tile, primary buttons, links, focus and selection. White on it is 6.4:1. |
| Aegean on dark | `#8db8e8` | The accent on dark grounds, for text, links and focus. 8.9:1 on dark ground. |
| Wrought-iron ink | `#19202a` | Text and the wordmark on light grounds. |
| Zinc | `#57616e` | Secondary text, icons and borders. |
| Off-white | `#f5f7fa` | The light app ground. |
| White | `#ffffff` | Raised surfaces (the message sheet) and strokes on the tile. |
| Dark ground | `#0f1318` | The dark app ground. |
| Dark ink | `#eff2f6` | Text and the wordmark on dark grounds. |
| Métro green | `#2e5e4e` | Success and verified signatures. |
| Burgundy | `#7a1f2b` | Danger and destructive actions. |
| Olive | `#6b7240` | Warnings, used where yellow would be. |

The neutrals are tinted, never flat grey. Status colours always come with words, and none of them competes with Aegean.

## Type

- **Wordmark:** Fraunces at weight 600, optical size 72, `SOFT` 0, `WONK` 0, letter-spacing −0.02em, lowercase. It is outlined in the files. Never retype it.
- **UI:** Inter, at regular, medium and semibold. Turn on the slashed zero (`zero`) in code, key fingerprints and message IDs.
- Fraunces is used for the wordmark only, and never in the UI.

## Clear space and minimum size

- **Mark:** keep a quarter of the tile's width clear on every side (16 units on the 64 grid).
- **Lockups:** keep clear space equal to the wordmark's x-height on every side. That is also the height of the M in the tile.
- **Minimum sizes:** master mark 48 px; small mark 16 px; horizontal lockup 32 px tall; wordmark 16 px tall. Below 32 px, use the small mark alone.
- **Lockup alignment:** the wordmark's x-height spans exactly the M stroke in the tile, and its baseline sits on the M's feet. That gives two shared lines and no others. Keep that relationship when you rebuild the lockup at any size.

## Do and don't

Do:
- Use the files as they are, scaled proportionally.
- Use the dark files on dark grounds and the mono mark where only one colour is possible.
- Put the mark on off-white, white or dark ground.

Don't:
- Recolour the tile, or use the mark in Métro green, burgundy or olive.
- Use yellow, violet or indigo anywhere in the brand.
- Add gradients, glows, outlines or drop shadows to the mark or the wordmark.
- Retype the wordmark, capitalise it, stretch it or change its spacing.
- Put the mark on a photo or a busy pattern, or rotate it. The one exception is the calm sky of *Le Pont-au-Change*, where Settings › About and the banner set it.
- Use emoji alongside the mark or in product copy.

## Tone of voice

- Plain: say what happened and what to do next, in short sentences. "Draft by your agent. Review before sending."
- Calm: no exclamation marks, no urgency we didn't need. "No mail waiting."
- No hype: no "magic", no "supercharge", no "AI-powered". Say what the agent did, and stop there.

## Polish rules

These rules apply to the UI. For the full method, see the `charles-design-principles`, `charles-design-tips` and `charles-polish` skills.

- Neutrals are tinted with the brand's hues, never flat grey.
- No thin or small text: nothing under 12 px, and no light weights on small text.
- Keep the focus ring visible on every control.
- Nothing scrolls sideways.
- Button labels fit on one line.
- Use the slashed zero in code and key fingerprints.
- The selection highlight must stand out clearly from hover and from the ground.
- Overlapping elements fade as a group, never one by one.
- Motion runs at 24 fps or more and always eases.
- Urgency is said in words, never only in red.
- Shadows appear only on menus and dialogs, and are tinted with the ink colour, never black. The brand assets have none.
- Quote marks hang outside the text block.

## Banner and link preview

The tagline is **Open code. Sealed letters. Agents by invitation.** The banner and link preview set it over Charles Meryon's etching *Le Pont-au-Change, Paris* (1854; The Metropolitan Museum of Art, CC0, https://www.metmuseum.org/art/collection/search/371937), printed in Aegean ink on light grounds. The dark banner renders the same etching as a night scene: deep blue sky and river, with warm lights only in real windows and lamps of the print and their reflections. The warm amber exists only in the dark banner and the onboarding's night prints, only in real windows, lamps and their reflections, and is never a UI colour.

## Onboarding prints

The first launch shows five etchings by Charles Meryon, one per step, each prepared as a night print (for Dark and Dusk) and an Aegean-ink print (for Light), like the banner. They ship as JPEGs in `crates/app/assets/onboarding/`. All are in the public domain.

| Step | Print | Source |
|---|---|---|
| Welcome | *Le Pont-au-Change, Paris*, 1854 | The Metropolitan Museum of Art, 371937, CC0 |
| Address | *Le Petit Pont, Paris*, 1850 | Rijksmuseum, RP-P-1944-2828, via Wikimedia Commons, public domain |
| Sign in | *La Galerie Notre-Dame, Paris*, 1853 | Art Institute of Chicago, 28761, CC0 |
| Seal your letters | *Le Stryge*, 1853 | Rijksmuseum, RP-P-1973-219, via Wikimedia Commons, public domain |
| Getting your mail | *Saint-Étienne-du-Mont, Paris*, 1852 | Rijksmuseum, RP-P-1985-497, via Wikimedia Commons, public domain |

Every night print has warm lights. Each lights only what Meryon drew, in the shape he drew it, and the nearest light is the brightest. In *La Galerie Notre-Dame* the lights are in the small city behind the columns, with the church tower's lantern as the main one. The empty-folder etchings and the bridge have none: they are marks in one ink, not scenes.

The pages that add another account show one more, small and without a caption: the arches of *Le Petit Pont*, from the same print, kept as its ink alone (`crates/app/assets/accounts/bridge.webp`) and drawn in the theme's `cta`.

None of the licences asks for a credit, so the pictures carry no caption; Settings › About names the artist and the museums.

## Empty folder etchings

An empty folder shows a single object cut out of one of the same prints. Each ships once, as a grey WebP of its ink in `crates/app/assets/quiet/`, and the app tints it with `cta` for the theme. All are in the public domain, from the sources above.

| Folder | Object | Print |
|---|---|---|
| Inbox | Birds | *Le Pont-au-Change* |
| Snoozed, Scheduled | The bell tower | *Saint-Étienne-du-Mont* |
| Sent | An arch of the bridge | *Le Pont-au-Change* |
| Drafts | Tracery, half drawn | *La Galerie Notre-Dame* |
| Archive | Two towers of the Conciergerie | *Le Pont-au-Change* |
| Junk | The chimera | *Le Stryge* |
| Trash | A plume of smoke | *Le Pont-au-Change* |

## Sample photos

Settings › Inbox shows three made-up people with photos, and the UI checks put mail from them in the list. Their faces are details of paintings by Édouard Manet in The Metropolitan Museum of Art, public domain (CC0), 96 px a side in `crates/app/assets/people/`.

| Person | Met object number |
|---|---|
| Inès Laurent | [436958](https://www.metmuseum.org/art/collection/search/436958) |
| Nora Lindqvist | [436959](https://www.metmuseum.org/art/collection/search/436959) |
| Hugo Brandt | [436953](https://www.metmuseum.org/art/collection/search/436953) |

## Reference pictures

The pictures in `docs/design/` are mock-ups with demo people, not screenshots of the app. Their faces are details of paintings in The Metropolitan Museum of Art, public domain (CC0). Nobody shown is a user, and none of these pictures ships in the app.

| Painter | Met object numbers |
|---|---|
| Édouard Manet | 436953, 436955, 436958, 436959 |
| Edgar Degas | 436124, 436158 |
| Auguste Renoir | 437424 |

Bea Moreau's photo is drawn for the mock-ups, and the company logos in them are invented. The print is *Le Pont-au-Change*, credited above.
