# Medusa Bench UI design rules

These rules define the look of the results site (`site/public/style.css`). They are written so that
someone else, human or AI, can apply the same look to another surface, mainly the Win32 desktop
launcher. The site is the reference implementation: when this document and `style.css` disagree,
`style.css` wins. Fix the document in that case.

The look is a calm, premium product dashboard that takes its warmth from the logo. The background is a
warm near black. Surfaces are warm greys with hairline borders. There is one coral accent taken from the
logo's sunset; pink is a rare second tone and purple is not used. Semantic colours are used only for
state. Copy is short: a label, a number, at most one line of explanation. No gradient text, glows or
neon, and no em dashes anywhere (use a period, comma, colon or parentheses).

## 1. Palette (dark theme, the only theme)

All colours are CSS custom properties at the top of `style.css`.

| Token | Hex | Use |
| --- | --- | --- |
| `--bg` | `#0D0C0B` | Page background |
| `--bg-sunken` | `#080707` | Wells: inputs, code, drop zone, segmented-control track, expanded-row panel |
| `--surface` | `#151312` | Cards, table containers, placeholders |
| `--surface-2` | `#1D1A18` | Raised controls (buttons), hovered rows, selected segment, current nav item |
| `--surface-3` | `#28241F` | Pressed controls, placeholder bars, meter tracks |
| `--line` | `#25211E` | Hairline borders and row dividers |
| `--line-strong` | `#36312C` | Control borders and anything that must clearly read as an edge |
| `--grid` | `#221F1C` | Chart gridlines |
| `--fg-title` | `#FAF6F1` | Headings, key numbers, active nav item |
| `--fg` | `#E7E1DA` | Body text |
| `--dim` | `#ABA39A` | Secondary text, labels, inactive nav |
| `--faint` | `#8D857C` | Captions, table headers, axis labels, rank numbers |
| `--accent` | `#FF7A4D` | Coral from the logo. Links, focus ring, primary button, chart marks |
| `--accent-hi` | `#FF9A76` | Accent hover, accent text on a tinted background |
| `--accent-ink` | `#1E0C05` | Text on a solid accent fill |
| `--accent-soft` | `rgba(255,122,77,.13)` | Tinted accent badge and banner backgrounds |
| `--accent-band` | `rgba(255,122,77,.22)` | Chart range bands (P10 to P90) |
| `--sand` | `#CDBFAE` | Second chart series (1% low, p99). Passes the CVD check against the accent |
| `--pink` | `#F2638C` | Logo pink. Rare; never next to the accent in a chart (too close in hue) |
| `--ok` | `#52C08A` | Valid, validated, passed checks |
| `--warn` | `#E9B14C` | Flagged, partial, needs attention |
| `--bad` | `#F0665F` | Invalid, rejected, destructive actions |
| `--gold` | `#D9BC66` | Staff-reviewed tier only |

Tinted backgrounds (`--ok-soft`, `--warn-soft`, `--bad-soft`, `--gold-soft`, `--accent-soft`) are the
same hue at 12 to 13% alpha. Use them behind badges and banners of that colour.

Vendor dots (and the runs-by-vendor bar) use toned brand colours: NVIDIA `#7FB33A`, AMD
`#E0484D`, Intel `#4C9BD6`. They are 8 px and always sit next to the vendor or GPU name. CPUs use the
same dots (AMD red, Intel blue). A CPU is shown as its short name ("Ryzen 7 9800X3D", raw Windows
name in the tooltip) with the thread count as a muted "16T"; RAM as "32 GB". On narrow screens the CPU
and RAM table columns fold into one muted line under the GPU name or score.

### Contrast (WCAG 2.1, measured)

| Text | on `--bg` | on `--surface` | on `--surface-2` |
| --- | --- | --- | --- |
| `--fg-title` | 18.2 | 17.2 | 16.1 |
| `--fg` | 15.1 | 14.3 | 13.3 |
| `--dim` | 7.9 | 7.4 | 7.0 |
| `--faint` | 5.4 | 5.1 | 4.8 |
| `--accent` | 7.6 | 7.2 | 6.7 |
| `--ok` / `--warn` / `--bad` | 8.6 / 10.1 / 6.3 | 8.2 / 9.6 / 6.0 | 7.6 / 8.9 / 5.6 |

`--accent-ink` on `--accent` is 7.3:1. Every text pairing is at least 4.5:1. Do not put `--faint` text
on `--surface-3` or anything lighter (4.2:1).

## 2. Typography

- **UI font: Inter**, self-hosted as one variable woff2 (`site/public/fonts/InterVariable.woff2`, Inter 4.1,
  SIL Open Font License 1.1, licence in `site/public/fonts/OFL.txt`). `@font-face` uses
  `font-display: swap`, and every page head preloads the file
  (`<link rel="preload" as="font" type="font/woff2" crossorigin>`), so text shows at once with no flash.
  Stack: `"Inter", "Segoe UI Variable Text", "Segoe UI", system-ui, -apple-system, Roboto, "Helvetica Neue", Arial, sans-serif`.
  CSP `font-src 'self'` covers it. Body features: `cv11` (single-storey a) and `ss01` (open digits).
  Body is 14 px / 1.55.
- **Numbers:** Inter with tabular figures (`font-feature-settings: "tnum"`, plus
  `font-variant-numeric: tabular-nums`) for every numeric cell, score, stat, version and chart axis, so
  columns line up. Use `.num` / `.tnum`. Not monospace.
- **Ids / hashes / codes only:** `ui-monospace, "Cascadia Mono", "Cascadia Code", Consolas, "SF Mono", Menlo, monospace`
  (`.mono`): result ids, pack hashes, exe hashes, validity codes, unlisted launcher ids.

| Token | Size | Use |
| --- | --- | --- |
| `--fs-xs` | 12 px | Badges, table headers (uppercase, +0.04em tracking), eyebrows (+0.08em tracking), filter captions |
| `--fs-sm` | 13 px | Captions, notes, chart notes, secondary controls, footer, `--label` |
| `--fs-base` | 14 px | Body, tables, buttons, inputs (the default) |
| `--fs-md` | 15 px | Lead paragraphs, card titles |
| `--fs-lg` | 18 px | Section headings (h2), stat row values |
| `--fs-xl` | 22 px | Large section headings, h1 on phones |
| `--fs-2xl` | 30 px | Page title (h1), default `.fig` |
| `--fs-3xl` | 44 px | Largest heading step (available as a token) |
| `--fs-hero` | 56 px (2.6 rem on phones) | Hero title (`.hero h1`), large figures (`.fig.xl`) |

- Core weights: 400 body; 500 labels, buttons, badges and nav; 600 card titles and headings; 650 page
  headings and figures. Never use 700 or above.
- Tracking: h1 -0.028em; h2 and h3 -0.022em; card titles -0.01em; hero title -0.04em; big figures
  (`.fig.xl`) -0.045em. Small uppercase labels get +0.04em (eyebrows +0.08em).
- Line height is 1.55 for text, 1.2 for headings and 1.05 for big figures.
- Uppercase is only for 12 px table headers, filter labels and eyebrows. Never use it for sentences.

## 3. Spacing, radius, elevation

- **Spacing:** a 4 px grid. Tokens are `--s1` to `--s16` = 4, 8, 12, 16, 20, 24, 32, 40, 48, 64 px.
  - Cards use 24 px inner padding (16 px on phones). KPI tiles use 20 px (16 px on phones). Gaps between
    cards are 16 px. Section heads sit 48 to 64 px apart (`h2` top 48 px, `.sectionhead.stack` top 64 px).
  - Table cells use 0.7 rem (11.2 px) vertical and 0.9 rem (14.4 px) horizontal padding.
  - Content is at most 76 rem (1216 px) wide and centred, with a 16 px side gutter. Main padding is
    40 px top and 64 px bottom (24 px top on phones).
- **Radius:** `--r-sm` 6 px (segments, small marks), `--r-ui` 8 px (buttons, inputs, nav items, banners),
  `--r-card` 14 px (cards, tables, placeholders, drop zone), `--r-pill` 999 px (badges and pills), 50%
  for dots. The outer radius is the inner radius plus the padding: a segmented track is 10 px around
  6 px segments.
- **Elevation:** keep it subtle. On a dark background, a shadow only separates; it never glows.
  - Card: 1 px `--line` border, `--shadow-card` = `0 1px 2px rgba(0,0,0,.4), 0 8px 24px -12px rgba(0,0,0,.5)`,
    plus `--inset-hi` = `inset 0 1px 0 rgba(255,255,255,.03)`.
  - Button: `--shadow-btn` = `0 1px 2px rgba(0,0,0,.3)` and the same inner highlight.
  - Layering goes `--bg` to `--surface` (cards) to `--surface-2` (controls inside cards) to
    `--surface-3` (pressed). Each step is a few percent lighter. Inputs and drop zones are wells on
    `--bg-sunken` with a `--line-strong` border.
  - The sticky header is `--bg` at 82% opacity with a 12 px backdrop blur (saturate 140%) and a hairline
    bottom border.

## 4. Components

**Header / nav.** The header is 60 px tall (3.75 rem). The brand mark is the real raster logo
(`/img/logo-64.png`, a rounded-square crop made by `site/scripts/logo-assets.py`) at 30 px with an 8 px
radius, then the name. A small "Sample data" pill (24 px high, pill radius, accent tint and accent text,
with a 6 px accent dot) follows when `/api/v1/config` says `demo: true`; it appears on every page,
whether or not the page has data regions. Nav links sit right, 14 px `--dim` in 36 px high hit areas
with 8 px radius; hover and the current page (`aria-current="page"`) use a `--surface-2` fill and
`--fg-title` text. `app.js` appends the external links block (`header.site .hdr-links`: Fluxer,
Support/Ko-fi, GitHub) after the nav; those are 36 px high icon and label links, icon-only squares on
phones, and disabled links are dimmed with a "coming soon" tooltip and `aria-disabled`. Below 52 rem
the header wraps: brand and external links on the first row, the nav as a single scrollable row beneath
with a fade mask at the right edge. There is no hamburger.

**Footer.** Hairline top border, 13 px `--faint` text, max width 76 rem with the same side gutters,
laid out as two side-by-side lines on wide screens and stacked on narrow ones. Keep the disclaimer
("Self-reported results. Not affiliated with Rockstar Games or Take-Two.") on every page.

**Page head.** The h1 (30 px, 650, -0.028em) is followed by a 15 px `--dim` lead of at most 40 rem. The
home page adds a 12 px uppercase accent eyebrow above a 56 px hero title (41.6 px on phones) with
-0.04em tracking. `.sectionhead` is a flex row (baseline, space between); `.sectionhead.stack` adds a
faint sub-line and a 64 px top margin.

**Cards.** These are `--surface`, with a 14 px radius, hairline border, `--shadow-card` plus
`--inset-hi`, and 24 px padding (16 px on phones). `.card.flush` has no padding and clips children
(table containers, ranking lists). Card titles are 15 px/600 with -0.01em tracking. Do not nest cards;
inside a card, use dividers (`--line`) or a `--bg-sunken` / `--surface-2` block. `.grid` is
`repeat(auto-fit, minmax(15rem, 1fr))` with 16 px gaps; `.split` is `2fr / 1fr` (one column below
60 rem). `.kv` is the two-column key/value table inside cards (th 42%, `--dim`, 400 weight).

**KPI cards.** Four or fewer in a row (`.kpis`: 4 columns, 2 below 60 rem, 12 px gaps on phones). Each
tile is a `.card.kpi` with a light grid: `.kh` label row (`.label` 13 px `--dim` 500 on the left,
optional `.aside` 12 px `--faint` on the right), a big `.fig` (2.125 rem, 650, tabular, `--fg-title`;
30 px on phones), a fixed 2 rem `.viz` slot for a micro chart (sparkline, share bar or P10 to P90
range bar), and one `.kf` supporting line (13 px `--dim`, tabular; wraps on phones). `.kf b` /
`.strong` is `--fg-title` 600; `.kf .up` is `--ok` 600. When a view has only one tile, add `.one` to
`.kpis` so it spans the row. `gpu.js` and `index.js` both use this component.

**Stat row.** `.statrow` is a 3-column grid (or overridden 2-column inside the leaderboard board card)
with a hairline top divider: `.v` is 18 px/600 `--fg-title` tabular, `.k` is 12 px `--faint`. Used on
the result score card, the launcher version card and the leaderboard board summary.

**Figures.** `.fig` is 30 px/650 `--fg-title` -0.03em; `.fig.xl` is 56 px (2.6 rem on phones) with
-0.045em tracking. `.fig .unit` is a muted 45% size label after the number. Use the same scale on the
home hero, result score and launcher card.

**Buttons.** Buttons and `.btn` links are 36 px tall with 14 px/500 text, 8 px radius, 15 px horizontal
padding, `--surface-2` fill, `--line-strong` border, button shadow and inner highlight. Hover is
`--surface-3` with a lighter border (`.btn.lg` is 44 px tall, 15 px text, 10 px radius).
- *Primary:* solid `--accent` with `--accent-ink` text (600). Hover is `--accent-hi`. Use at most one
  primary button per view.
- *Danger:* transparent with a `--bad` border at 45% and `--bad` text. Hover tints it `--bad-soft`.
- *Ghost:* no fill or border, `--dim` text. Hover fills `--surface-2`.
- *Press:* `scale(.97)` over 160 ms.
- *Disabled:* 50% opacity and a not-allowed cursor. Disabled anchor buttons (`aria-disabled="true"`,
  `role="link"`, `tabindex="0"`) keep readable `aria-label` and `title` text ("coming soon") and do not
  navigate.

**Badges (chips).** `.chip` is an inline-flex pill: 12 px/500 text, 999 px radius, 1 px `--line-strong`
border, `0.05rem 0.55rem` padding, `--dim` text, transparent fill, 0.35 rem gap. Semantic chips
(`ok`, `warn`, `bad`, `gold`, `accent`) drop the border and use the tinted background with matching
text. A badge always has a word, never colour alone. The "low sample" badge (`.chip.low`) uses a
dashed border and `--faint` text, so it reads as a quiet caveat rather than an error. `.chips` is a
wrapping flex row with 0.4 rem gaps. There is no separate `.tag` style; use `.chip`.

**Banners.** A banner is an 8 px radius box with a 3 px left border in the state colour and a tinted
background (`warn` default, `bad`, `ok`, or `info` with `--surface` and an accent left border).
Padding is 12 px by 16 px.

**Segmented control.** Use it for two to four mutually exclusive views: Ranking / Top runs, GPU / CPU
rank by, Setup / Exact board match. The track is `--bg-sunken` with a 1 px `--line` border, 3 px
padding and a 10 px radius. Segments are 36 px tall (minimum 36 px wide), 13 px text, `--dim`, 6 px
radius. The selected segment is `--surface-2` with a `--line-strong` border, button shadow and
`--fg-title` text. Expose it with `aria-pressed` or `role=tab` + `aria-selected` (with arrow-key
support and roving `tabindex`). There is no separate underline tab style; tabs use this component.

**Filters are dropdowns, never pill lists.** Anything whose options grow with the data (setups/boards,
launchers, versions, vendors, CPUs, RAM, packs, sort) is a native `<select>` styled like the inputs,
with a 12 px uppercase `--faint` caption above it (`selectField()` in `app.js`), an "All" first option
where "no filter" makes sense, and its value synced to the URL. The board select is `.fsel.wide`
(16 to 24 rem). A dependent select (Version after Launcher) is disabled with a tooltip until its parent
is chosen. Never render a raw pipe key as an option label; unknown values get a readable fallback label.
Single status badges (low sample, flagged, tier, supported) are fine; lists of chips that multiply with
the data are not. `.fbar` is the wrapping filter row; `.boardline` is the muted one-line summary under
it (bold setup name in `--fg-title`).

**Expandable rows.** GPU and CPU ranking rows open inline to show that row's runs (score, CPU or GPU,
RAM, launcher, version, date, link). The row is clickable and carries a toggle
`<button class="xp" aria-expanded aria-controls>` (36 px) so it works from the keyboard. While the runs
load, the panel shows sized `.ph-line` placeholder bars, never a "Loading..." text line. `.xpanel` uses
`--bg-sunken`.

**Column headers say what they hold.** "Median score", "Range P10 to P90", "Runs", "Launcher",
"Version". Abbreviations get a `title` tooltip (CV %, GPU-bound %, p99 ms, Hitches/min, Peds, Vehicles).
Every chart has one plain line under it saying what it shows (`.chartnote`, 12 px `--faint`).

**Tables.** A `.tablewrap` container scrolls horizontally with a `--surface` background, hairline
border, 14 px radius and card shadow; inside a card it drops its border, radius and shadow
(`.card .tablewrap`).
- Headers are 12 px uppercase, `--faint`, 500 weight, with +0.04em tracking and a `--surface` fill.
- Cells use 0.7 rem by 0.9 rem padding, `--line` bottom borders, and middle vertical alignment. Rows
  hover to `--surface-2`.
- Numeric columns are right-aligned with tabular Inter (`.num`). Score cells (`.sc`) are 650 weight in
  `--fg-title`.
- The first column is sticky (`position: sticky; left: 0`) with an opaque `--surface` background
  (the hovered row keeps its `--surface-2`), so it stays visible while the table scrolls.
- `.pc-table` folds CPU and RAM columns (`.c-pc`) into a muted `.pcline` second line under the GPU or
  score on narrow screens (`.pcline` is hidden on wide screens).
- Muted rows (`.ghost`) use `--faint` text. `table.mini` inside expanded panels is 13 px.

**Inputs and selects.** These are 36 px tall with an 8 px radius, `--bg-sunken` fill and a
`--line-strong` border (`0 0.7rem` padding, 14 px text).
- Hover makes the border `#4A433C`.
- Focus changes the border to `--accent` and adds `--ring` = `0 0 0 3px rgba(255,122,77,.28)`.
- Placeholders are `--faint`.
- Selects use a custom CSS chevron drawn with two small linear gradients and 2 rem right padding;
  option backgrounds are `--surface-2`.
- The native file input button uses the button look. Checkboxes use `accent-color: var(--accent)`.
- `.field-hint` is 13 px `--faint` helper text.

**Drop zone.** A `--bg-sunken` box with a 1 px dashed `--line-strong` border, 14 px radius, and
`40 px / 20 px` padding. While a file is dragged over it, the border turns accent and the fill turns
`--accent-soft`. Show a short `.field-hint` saying where the `.lbshare` file comes from and the size
limit.

**Loading.** Each page fetches all of its data first (`settle()` in `app.js`, built on
`Promise.allSettled`). Until then, every data region (`[data-load]`) holds sized placeholders of the
final size (`.ph` blocks, `.ph-line` bars 0.9 em high with a faint 1.6 s shimmer, `.sk-row` list rows
for ranking tables, `.xpskel` bars for expanded rows), so nothing shifts. `.ph-line` is capped at
`max-width: 100%` and inline widths use `min(Nrem, 100%)` so skeletons never overflow on phones. Then
everything is rendered in one pass and revealed together with one 280 ms fade (`reveal()`), while
charts grow in. No spinners, no "Loading..." text, no card-by-card pop-in. When loading fails, clear
the placeholders and show one plain error card (`errorCard()`: `.card.errcard`, `role="alert"`) with a
"Try again" button; permanent states (not found, empty) use a plain card without a retry action.

**Charts.** Plain SVG/HTML from `charts.js`, no libraries. One series is the accent; a second series is
`--sand`. Bars are thin (6 to 10 px with a 4 px rounded data end), gridlines are hairline `--grid`,
axis text is 11 px `--faint`, values are in text colours (never in the series colour). Bars start
collapsed and grow with `scaleX`/`scaleY`; lines draw in with `pathLength="1"`. Every mark that carries
a value has a hover/focus tooltip (`data-tip`, plus a native `title` fallback for touch) and
`tabindex="0"`. One `ResizeObserver` is kept per chart element in a `WeakMap` and disconnected before a
new chart on the same element; never leak observers on re-render. Hero dots: the white figure of the
logo only (`/img/logo-mask.png`), drawn as dots.

**Meters and bars.** No tick meter. The meter components are:
- `.meter`: 8 px `--surface-3` pill track with an accent fill. Used for a percentile.
- `.track` (ranking rows): 18 px track with a P10 to P90 band (`--accent-band`, 14 px, 4 px radius),
  a 6 px accent median bar from the left, and a 2 by 18 px `--fg-title` median tick.
- `.krange`: 8 px `--surface-3` pill track for KPI tiles, with an `--accent-band` P10 to P90 range and
  a 3 px accent median tick (8 px taller than the track).
- `.sbar`: 8 px segmented share bar (flex row, 2 px gaps, pill clipping) with muted neutral tones
  `.s1` to `.s4` (`#D8CCBD`, `#9A9087`, `#665E56`, `#3F3934`) and a legend in `.kf .lg`.
- `.bl-t` (bar lists): 6 px `--surface-3` pill track with an accent fill.

**Gates and labels.** Small uppercase filter labels and eyebrows only. Copy stays plain and specific:
"Flagged for review", "low sample", "No ranked runs with these filters." Explain abbreviations and
terms with `title` tooltips or a short glossary card.

## 5. Motion

| Token | Value | Use |
| --- | --- | --- |
| `--ease-out` | `cubic-bezier(.23,1,.32,1)` | Everything the user triggers, and entrances |
| `--t-fast` | 150 ms | Hover colour and border changes |
| `--t-base` | 220 ms | Drop-zone state, row hover transitions |
| `--t-reveal` | 280 ms | Coordinated page reveal fade |
| `--t-grow` | 800 ms | Meter and bar growth (`scaleX`/`scaleY` 0 to 1 from the left/bottom) |
| press | 160 ms | Button `scale(.97)` |

- One coordinated entrance per page: all data regions fade in together (280 ms, `fade` keyframes),
  bars grow (800 ms, ease-out), lines draw in (1100 ms), and `.g-fade` points fade in at 500 ms with a
  250 ms delay. All starting on the same frame. No stagger.
- Hero dots fade in over 600 ms once drawn.
- Never loop anything except the placeholder shimmer (1.6 s linear).
- `prefers-reduced-motion: reduce` turns all animation and transitions off (1 ms), stops the shimmer,
  and removes the hero dots transition.

## 6. Accessibility

- Text contrast is at least 4.5:1 (see the table in section 1). Focus is a 2 px `--accent` outline
  with a 2 px offset, on every interactive element.
- State is always a word plus a colour: "Valid", "flagged", "low sample", "Frame gen on".
- The page has a skip link, `aria-current="page"` on the nav, and `aria-live="polite"` on regions
  that load data. Segmented controls use `aria-pressed`; view switches use `role=tablist` / `role=tab` /
  `aria-selected` with Left/Right/Home/End arrow-key support and roving `tabindex`.
- Touch targets are at least 36 px where practical: nav links, segmented buttons, expand toggles,
  header link buttons, buttons and inputs. Inputs stay at 14 px or larger.
- Tooltips that carry key information pair the custom `data-tip` with a native `title` attribute so
  touch devices and assistive tech can still get the text.
- Disabled anchors stay readable: `role="link"`, `tabindex="0"`, `aria-disabled="true"`, an
  `aria-label` and a `title` explaining "coming soon"; enabling removes the disabled attributes and
  sets `href`.
- In forced-colors mode, cards, badges and banners get a `CanvasText` border; the ranking track band
  and median, `.meter i` and `.hb .bar i` use `Highlight`.

## 7. Do / don't

| Do | Don't |
| --- | --- |
| Use one accent, sparingly: one primary button, links, the active marker, meters | Use gradients, gradient text, glows, coloured shadows, or purple/pink/orange decoration |
| Let grey layering and hairlines create structure | Use thick borders, heavy shadows or nested cards |
| Show numbers in Inter with tabular figures, right-aligned in tables | Use proportional digits in columns, or mono for numbers |
| Use a dropdown for any filter whose options grow with the data | Add rows of pills or chips that multiply with the data |
| Use semantic colours only for state | Colour-code categories that carry no state (for example, giving each KPI its own colour) |
| Write plain, calm, specific copy: "No validated runs for this group yet." | Write hype, exclamation marks, emoji or game spoilers |
| Fetch everything, then reveal once with sized placeholders; show an error card with retry on failure | Use spinners, a "Loading..." line, layout jumps, staggered pop-in or raw pipe keys as labels |
| Keep the footer disclaimer on every page | Drop "Self-reported results." |

## 8. Applying this to the Win32 desktop launcher

**Translates directly:**
- All hex colours, contrast pairs and the semantic mapping.
- The spacing grid (multiply by the DPI scale: `px * dpi / 96`) and the radii. Win32 can draw
  rounded rectangles with GDI+ / Direct2D; on Windows 11, `DwmSetWindowAttribute(DWMWA_WINDOW_CORNER_PREFERENCE)`
  rounds the window itself.
- The type scale in points (pt = px × 0.75): 14 px is about 10.5 pt. Inter can be bundled with the launcher
  under the SIL OFL 1.1 (ship `OFL.txt` next to it; load it privately with `AddFontResourceEx(FR_PRIVATE)`
  or DirectWrite's in-memory font loader). Fallback: Segoe UI Variable on Windows 11, Segoe UI on
  Windows 10. Numbers use the font's tabular figures (DirectWrite `DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES`);
  Cascadia Mono or Consolas only for ids and hashes.
- Layout ideas: page head, KPI grid (label row, figure, micro-visual, supporting line), stat rows, card
  grid, tables with right-aligned tabular numbers, segmented controls, chip badges and the meter
  components (draw bands, fills and ticks as rectangles).
- Motion durations and easings, if the toolkit can animate, and a reduced-motion switch. Respect
  `SystemParametersInfo(SPI_GETCLIENTAREAANIMATION)` as the reduced-motion equivalent.
- Dark title bar via `DwmSetWindowAttribute(DWMWA_USE_IMMERSIVE_DARK_MODE, TRUE)`. Set the caption
  colour to `--bg` with `DWMWA_CAPTION_COLOR` on Windows 11.

**Needs adaptation:**
- *Shadows and the backdrop blur:* GDI has neither. Approximate card elevation with the 1 px `--line`
  border alone, or with a 1 px `#000` line under the card. Skip the inner highlight. Mica or acrylic
  are allowed on the window background only, never behind text-heavy cards.
- *Hover states:* owner-drawn controls must track `WM_MOUSEMOVE` / `TrackMouseEvent` to show hover.
  If the toolkit cannot, keep only the focus and pressed states.
- *Focus ring:* draw a 2 px `--accent` rounded rectangle 2 px outside the control on keyboard focus
  only (`WM_UPDATEUISTATE` / `UISF_HIDEFOCUS`), not on mouse click.
- *Skeleton shimmer:* use static `--surface-3` placeholder bars, or animate the gradient with a timer
  at 30 fps or slower.
- *Sticky table column and horizontal scroll:* in a ListView, freeze the first column, or keep tables
  narrow enough not to scroll.
- *High contrast:* when `SPI_GETHIGHCONTRAST` is on, drop the palette and use system colours
  (`GetSysColor`). This is the forced-colors equivalent.
- *Paint never touches the disk:* a wheel tick repaints the whole window, so paint reads facts the
  launcher refreshes on its timer, after a state change and after an action (no folder listing, no file
  hashing while drawing). Checks that guard a launch stay fresh and never read that cache. Wheel steps
  keep their fractions (touchpads send less than a notch).

**Does not apply:** CSP, the URL-synced state, the `prefers-color-scheme` media query (the app is
dark-only, like the site) and the font preload.
