# Medusa Bench brand kit (draft v1)

Name: **Medusa Bench**. Program `mbench` (CLI alias and binary, later), packages `medusa-bench` / `medusabench`.
Keep the word "medusa" out of the exe file name and version info (see research name check). Tagline: "Automated GTA VI PC benchmark".

## 1. Logo

Files: `mark-simple-v1.svg` (full colour), `mark-simple-v1-mono.svg` (one colour, cream on dark).
The simplified mark is three bent legs (trinacria) around a small centre over a striped sunset disc. No face, no head.
The older illustrated logo (`logo-trinacria-v1.jpg`) is for large hero use only.

- **Clear space:** at least 1/4 of the mark width on every side.
- **Minimum size:** 24 px (screen) for the mark alone, 16 px for the mono variant as a favicon. Below 32 px use the mono variant if the stripes blur.
- **Backgrounds:** dark only (`bg` #0B0C14 or `surface`). The legs carry a dark outline, so the mark also survives on a photo or video frame.
- **Do:** use the files as supplied; scale proportionally; use mono for watermarks, stamps and single-colour print.
- **Do not:** recolour the sun, rotate, stretch, add drop shadows or glows, put it on a light background, add a face or a Greek-key border, use a round frontal gold head (that is another brand's device), or combine it with Rockstar or GTA marks or the Pricedown font.

## 2. Colour tokens

| Token | Hex | Use |
|---|---|---|
| `bg` | #0B0C14 | Page, window background |
| `bg-sunken` | #080910 | Sidebar, overlay |
| `surface` | #161624 | Cards, panels |
| `surface-hi` | #241B38 | Hover, selected |
| `line` | #3A2850 | Borders, gridlines (decorative) |
| `fg` / cream | #F4EFE6 | Primary text, legs of the mark |
| `fg-dim` | #A39AA6 | Secondary text, axis labels |
| `accent` orange | #FF7A45 | Links, key numbers, primary action |
| `accent-2` pink | #FF3D7F | Highlight, hover |
| `magenta` | #C2307D | Button fill (cream text), gradient |
| `purple` | #6B2A9A | Gradient, fills (never text) |
| `deep` | #3F1670 | Gradient end, fills (never text) |
| `gold` | #E8B84A | Rare accent: badges, "verified" and award marks. Not for text on dark below 14 px unless checked (contrast is above 9:1 on `bg`) |
| `ok` | #54CC86 | Valid, improvement |
| `warn` | #FFBC58 | Warning, partial |
| `bad` | #FF6E6E | Invalid, regression |
| `sun` | gradient orange, pink, magenta, purple | Score number, progress bars, header rule |

Status colours never borrow brand accents and always come with a word or icon ("Valid", "Partial", "Invalid").
Gradient text needs a solid `#FF7A45` fallback for forced-colours.

## 3. Type

System font only for now: **Segoe UI** (fallback `system-ui, sans-serif`); mono `Cascadia Mono`, `Consolas`. We do not ship Microsoft fonts.
A bundled open font (Space Grotesk for display, an OFL body font) would need a download, so it waits for an explicit OK.

| Step | Size / line | Weight | Use |
|---|---|---|---|
| display | 48 / 52 | 700 | Score number, hero |
| h1 | 32 / 38 | 600 | Page title |
| h2 | 24 / 30 | 600 | Section |
| h3 | 18 / 24 | 600 | Card title |
| body | 16 / 24 | 400 | Text |
| small | 13 / 18 | 400 | Captions, axis labels |
| mono | 14 / 20 | 400 | Hashes, paths, numbers in tables |

## 4. Spacing

4 px base grid. Scale: 4, 8, 12, 16, 24, 32, 48, 64. Card padding 16, card gap 16, page gutter 24, section gap 48. Corner radius 8 (cards), 4 (inputs, buttons). Max text width 60 rem.

## 5. Chart rules

- Dark background `bg` or `surface`; gridlines `line`; labels `fg-dim` at 13 px minimum.
- Orange is the series that matters; pink second; then cream; dim for the rest. Never more than 4 series.
- Every chart has a title, units on the axis, and the data source (run id).
- Lines at 2 px minimum; label lines directly where possible instead of a legend.
- Frame-time charts: show the percentile (1% / 0.1% low) next to average FPS, never FPS alone.
- Do not use `purple` or `deep` for lines or text (low contrast). Status colours only for status.
- Meaningful graphics need 3:1 contrast against the background.

## 6. Copy tone

Plain, calm, specific. Say what was measured and how. No hype, no "revolutionary". Short sentences. Numbers with units. State limits honestly ("partial run", "not comparable"). Privacy first: say what stays on the PC. No spoilers (no story, mission or map detail) anywhere, ever.

## 7. Trailer rules

- Length target 45 to 60 s; 16:9, 1080p, 60 fps.
- **Intro card:** 0.0 to 2.0 s. Mark centred at 25% height, wordmark below, 0.4 s fade in from `bg`, no music sting longer than 1 s.
- **Outro card:** last 4.0 s. Mark, "Medusa Bench", download/site text, the privacy line, 0.5 s fade in, hold 3 s, 0.5 s fade out.
- Lower-third captions: `fg` on 60% `bg`, 13 to 18 px equivalent at 1080p, 2.5 s minimum on screen.
- Gameplay footage only from the benchmark's own runs, no spoilers, no HUD story text; no Rockstar logos or music.
- Colour grade untouched; overlays use the tokens above.

## 8. UI rules

- Dark theme only. One primary action per screen (magenta button, cream text). Secondary actions are outline buttons with `line` border.
- Focus ring: 2 px `accent`, always visible for keyboard use.
- Every run shows its state in words and a progress bar (stage and percent). Never a bare spinner.
- Errors say what happened, what it affects, and what to do next. Never blame the user.
- Tables: right-align numbers, mono digits, sticky header, 8 px row padding.
- Nothing leaves the PC unless the user chooses; any share or upload action is explicit and previews the data first.
- Minimum click target 32 px; text contrast 4.5:1, large text 3:1.
