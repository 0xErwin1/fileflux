# Fileflux design system

This file is the library the app and every artboard draw from. It has three parts, in
this order:

1. **Tokens** — the only colours, sizes, faces and cuts that exist.
2. **Components** — one entry per Bolt component the app renders, with the Bolt type,
   its metrics and the state rules, each cited to the pinned revision.
3. **App patterns** — the compositions the app builds out of those components (shell,
   sidebar, toolbar, subbar, table, details panel, status bar, disk usage views), each
   cited to the Fileflux source that draws it.

If a screen needs something that is not in parts 1–3, it is not drawn: it is added here
first, as a composition of documented tokens and components, or it stays an open
decision in `odd/tasks/usage-treemap.md`.

Every element of an artboard carries `data-component="<name>"`, naming an entry of this
file, so the artboards can be checked against the library mechanically.

## Sources

Bolt is vendored from the DBFlux checkout at
`/home/iperez/dev/personal/Rust/dbflux-worktree/main/crates/bolt`, pinned at revision
**9a1c777** (7a23516 plus `primitives::floating_frame`). Citations below are paths inside `crates/bolt` at that revision.

- `crates/bolt/src/theme.rs` — the palette roles and their mapping onto the `gpui_component`
  theme. This is where the neutral and semantic values live (not `colors/mod.rs`).
- `crates/bolt/src/tokens.rs` — every size, spacing, chamfer, height and shell metric.
- `crates/bolt/src/brand.rs` — the washes derived from the installed accent.
- `crates/bolt/src/typography.rs` — the embedded faces (Archivo, Archivo Expanded, JetBrains
  Mono; OFL, `assets/fonts/`).
- `crates/bolt/src/primitives/text.rs` — the eight text roles.
- `crates/bolt/src/controls/`, `crates/bolt/src/primitives/`, `crates/bolt/src/components/`, `crates/bolt/src/composites/`,
  `crates/bolt/src/modals/` — the components.
- Fileflux side: `src/theme.rs` installs the brand; `src/explorer/` draws the app
  patterns.

The previews in `design/` embed the same faces as subset latin woff2, so what an
artboard shows is the metric the app draws.

## Tokens

### Colour

The neutral ladder, darkest to lightest. Source: `crates/bolt/src/theme.rs:440-470` (dark palette),
mapped onto the theme at `crates/bolt/src/theme.rs:555-620`. Fileflux installs a cobalt accent at
`src/theme.rs:14-29`.

| Token | Value | Usage |
|---|---|---|
| `--desk` | `#050507` | Ground behind the islands and under the window |
| `--background` | `#09090B` | Fields, segmented tracks, preview ground |
| `--panel` | `#100F13` | Island and modal surface |
| `--raised` | `#1A181E` | Secondary button fill, selected segment thumb |
| `--line` | `#232128` | Hairline borders, dividers between regions |
| `--line-2` | `#37333D` | Checkbox ring, modal border, emphasis edge |
| `--row-divider` | `#18161B` | Row separators inside a list or table |
| `--strong` | `#F7F4F7` | Primary text, selected row text, headings |
| `--foreground` | `#C6C3CC` | Body text |
| `--muted` | `#8E8996` | Secondary text, icons at rest |
| `--info` | `#6EA8FF` | Folder glyphs, accent data |
| `--success` | `#7BE0A0` | Available volume, measured share |
| `--warning` | `#FFC23D` | Estimates, cautions, a full disk |
| `--danger` | `#FF6B5E` | Destructive action text and its soft fill |
| `--hover` | `rgba(255,255,255,.04)` | Control hover (`crates/bolt/src/theme.rs:464`) |
| `--island-edge` | `rgba(255,255,255,.05)` | Island outline (`ChromeColors::island_edge`, `crates/bolt/src/tokens.rs:635-650`) |

Accent roles. Fileflux's brand: `src/theme.rs:17-21`.

| Token | Value | Usage |
|---|---|---|
| `--accent` | `#2B45B8` | Filled primary button, checked checkbox |
| `--accent-hover` | `#3451C8` | Primary button hover |
| `--accent-pressed` | `#1F3389` | Primary button pressed |
| `--tint` | `#9DB1FF` | Focus ring, tint text on dark, selected glyph |
| `--on-accent` | `#FFFFFF` | Text and icons on the accent fill |

Washes derived from the accent (`crates/bolt/src/brand.rs:64-96`):

| Token | Value | Usage |
|---|---|---|
| `--selected-row` | `rgba(157,177,255,.07)` | Selected table/list row (`theme.list_active`) |
| `--selected-item` | `rgba(157,177,255,.12)` | Selected sidebar row, filter chip wash |
| `--focus-wash` | `rgba(157,177,255,.25)` | Selected text |
| `--overlay` | `rgba(5,5,7,.62)` | Modal scrim (`crates/bolt/src/theme.rs:470`) |

Rules: a selected row is the wash **plus** a 2 px `--tint` bar on its leading edge
(`composites/list_row.rs:22-40`), never a filled row. Folder glyphs are `--info`;
`--tint` is focus and selection only; `--accent` is a fill, never text.

#### Mixed surfaces

These are derived values, each the output of a formula this file already states,
rounded to 8-bit sRGB (Bolt mixes in `Rgba`; `crates/bolt/src/controls/button.rs:440-520`).
A screen that needs a mix not listed here adds its row first; it never writes the
literal inline.

| Token | Value | Derivation |
|---|---|---|
| `--danger-14` | `rgba(255,107,94,.14)` | `--danger` at 14 %: `Button::danger` rest fill and text (`crates/bolt/src/controls/button.rs:130-165, 440-520`) |
| `--danger-22` | `rgba(255,107,94,.22)` | `--danger` at 22 %: the danger button's hover fill |
| `--tint-14` | `rgba(157,177,255,.14)` | `--tint` at 14 %: selected secondary/ghost button fill, the highlighted menu row (`crates/bolt/src/composites/menu_popup.rs`) |
| `--info-14` | `rgba(110,168,255,.14)` | `--info` at 14 %: the selected permission option (`src/explorer/permissions.rs:717-870`) |
| `--progress-track` | `rgba(157,177,255,.25)` | `--tint` at 25 %: the `Progress` track, `Feedback::PROGRESS_TRACK_ALPHA` (`crates/bolt/src/tokens.rs:930`) |
| `--hatch-line` | `rgba(247,244,247,.10)` | `--strong` at 10 %: the reclaimable hatch stroke (`src/explorer/usage/treemap_paint.rs`, `HATCH_ALPHA`, `hatch_stripes`) |

Rings ladder: `src/core/usage_chart.rs:334-420` — hue `0.600 + 0.015 × ladder`,
saturation `.78`, lightness `.66 − .07 × branch step − .05 × (ring − 1)`, clamped
`.28–.70`. These are the three first top-level branches of the first ring, the
ones `design/refined-usage/01` names in its legend; the app computes every other
slice from the same formula.

| Token | Value | Derivation |
|---|---|---|
| `--ring-branch-1` | `#659BEC` | hue `.600`, lightness `.66` |
| `--ring-branch-2` | `#4586E8` | hue `.600`, lightness `.59` |
| `--ring-branch-3` | `#2572E4` | hue `.600`, lightness `.52` |

Kind fill ladder: a tile of the Treemap pattern is filled with its kind's semantic
colour mixed over `--panel` at 24 / 34 / 46 % — step 1, 2, 3 by depth, lighter as the
tile goes deeper (`src/explorer/usage/treemap_paint.rs`, `LADDER`). `--kind-none` mixes `--line-2`
over `--raised` at the same shares instead and carries no hue; it also fills Others.
Every step is the rounded 8-bit result of the formula; `design/refined-usage/05` and
`07` read these rows, and the legend and the Selection block's 8 px swatch use step 2.

| Token | Value | Derivation |
|---|---|---|
| `--kind-info-1` | `#27344C` | Code/Documents at step 1 |
| `--kind-info-2` | `#304363` | Code/Documents at step 2 |
| `--kind-info-3` | `#3B5580` | Code/Documents at step 3 |
| `--kind-warning-1` | `#493A1D` | Cache/Build/Archives at step 1 |
| `--kind-warning-2` | `#614C21` | Cache/Build/Archives at step 2 |
| `--kind-warning-3` | `#7E6126` | Cache/Build/Archives at step 3 |
| `--kind-success-1` | `#2A4135` | Toolchain at step 1 |
| `--kind-success-2` | `#345643` | Toolchain at step 2 |
| `--kind-success-3` | `#416F54` | Toolchain at step 3 |
| `--kind-muted-1` | `#2E2C32` | Git/Synced at step 1 |
| `--kind-muted-2` | `#3B3840` | Git/Synced at step 2 |
| `--kind-muted-3` | `#4A474F` | Git/Synced at step 3 |
| `--kind-danger-1` | `#492525` | Media at step 1 |
| `--kind-danger-2` | `#612E2C` | Media at step 2 (the formula gives `#612E2D`; this file keeps the value the app's f32 mix produced) |
| `--kind-danger-3` | `#7E3936` | Media at step 3 |
| `--kind-none-1` | `#211E25` | `--line-2` over `--raised` at step 1 |
| `--kind-none-2` | `#242129` | `--line-2` over `--raised` at step 2 |
| `--kind-none-3` | `#27242C` | `--line-2` over `--raised` at step 3 |

### Typography

Faces (`crates/bolt/src/typography.rs:23-32`): **Archivo** for interface text, **Archivo Expanded**
for display labels, **JetBrains Mono** for data. Weights embedded: Archivo 400/500/600/
700/800, Archivo Expanded 700/800/900, JetBrains Mono 400/500/600/700.

Size scale (`crates/bolt/src/tokens.rs:58-74`): label 11, xs 12, sm 13, base 13, lg 15, xl 18, title 20.

The eight roles (`crates/bolt/src/primitives/text.rs:20-46`); a caller may override size, weight
or colour for one call site:

| Role | Face | Size / weight | Colour | Use |
|---|---|---|---|---|
| Title | Archivo | 20 / 700 | strong | Window-level title |
| Heading | Archivo | 18 / 700 | strong | Section and dialog heading |
| Body | Archivo | 13 / 500 | foreground | Body copy and rows |
| BodySm | Archivo | 12 / 500 | foreground | Dense secondary text |
| Label | Archivo Expanded | 11 / 800, uppercase, `.14em` | muted | Design-system section label (`crates/bolt/src/primitives/text.rs:9`) |
| Caption | Archivo | 12 / 500 | muted | Metadata and hints |
| Code | JetBrains Mono | 13 / 500 | foreground | Paths, sizes, identifiers |
| KeyHint | JetBrains Mono | 12 / 500 | muted | Shortcut hints |

The app also sets sizes directly (for example the 16 px subbar title, below); every
direct size is a step of the scale above a documented metric, never a new value.

### Geometry

Radii are square (`crates/bolt/src/tokens.rs:78-106`). Only chamfers exist, measured along both axes
from the cut corner (`crates/bolt/src/tokens.rs:92-113`):

| Token | Value | Applies to |
|---|---|---|
| `KEYCAP` | 4 px | Badges, keycaps, checkboxes, small inline chips |
| `CONTROL` | 6 px | Buttons, fields, selects, icon buttons, segmented tracks |
| `INPUT` | 8 px | Text fields, document tabs, a menu row's inner edge |
| `LARGE_CONTROL` | 10 px | 44 px call-to-action buttons |
| `OVERLAY` | 12 px | Menus, popovers, toasts, overlays |
| `CARD` / island | 14 px | Islands (sidebar, document) |
| `MODAL` | 18 px | Modals |

Only the **top-left** and **bottom-right** corners are cut, unless a component says
otherwise.

| Token | Value | Source |
|---|---|---|
| Row | 28 px (compact 24) | `crates/bolt/src/tokens.rs:34-35` |
| Header row | 40 px | `crates/bolt/src/tokens.rs:36` |
| Toolbar | 32 px (library); the explorer's own row is 50 px | `crates/bolt/src/tokens.rs:37`, `src/explorer/toolbar.rs:275` |
| Field / button | 30 px | `crates/bolt/src/tokens.rs:39-40`, `305-309` |
| Checkbox | 16 px | `crates/bolt/src/tokens.rs:434` |
| Segment | 26 px | `crates/bolt/src/tokens.rs:423` |
| Status bar | 38 px | `crates/bolt/src/tokens.rs:1795` |
| Status chip | 26 px | `crates/bolt/src/tokens.rs:1799` |
| Menu row | 30 px, max 220 | `crates/bolt/src/tokens.rs:452-454` |
| Toast | 440 px wide, 14/12 padding, limit 4 | `crates/bolt/src/tokens.rs:897-900`, `crates/bolt/src/toast.rs:267` |
| Spacing | 4, 6, 8, 12, 16, 24 | `crates/bolt/src/tokens.rs:23-29` |
| Focus ring | 1.5 px inside the shape | `ChamferRing::focus_for`, `crates/bolt/src/primitives/chamfer.rs` |

## Components

Each entry names the Bolt type, its source, its metrics, and its states. The app's
equivalent usage is in the patterns below.

### Button — `controls::Button` (`crates/bolt/src/controls/button.rs`)

Variants: primary, secondary (default), ghost, danger (`button.rs:24-40`). Sizes
(`button.rs:44-100`, metrics `crates/bolt/src/tokens.rs:302-353`):

| Size | Height | Cut | Padding x | Gap | Font | Icon |
|---|---|---|---|---|---|---|
| inline | 24 | 6 | 10 | 6 | 12 | 12 (icon-only 13) |
| regular | 30 | 6 | 12 | 8 | 12.5 | 15 (icon-only 16) |
| large | 44 | 10 | 16 | 8 | 13 | 15 |

Fills (`button.rs:130-165`, `440-520`): the button paints a **fill only**, no border.

| Variant | Rest | Hover | Pressed | Content |
|---|---|---|---|---|
| primary | `--accent` | `--accent-hover` | `--accent-pressed` | `--on-accent` |
| secondary | `--raised` | `--line` | `--line-2` | `--foreground` |
| ghost | transparent | `--raised` | `--line` | `--foreground` |
| danger | `--danger` at 14 % | 22 % | 30 % | `--danger` |

A selected secondary or ghost button takes the tint at the same 14/22/30 % and tint
text. Disabled: fill and content at 45 % (`crates/bolt/src/tokens.rs:352`). Icon-only keeps the size's
height and is 32 px wide at regular (24 inline, 44 large). `w_full()` stretches a
button; the review dialog's default action uses it.

### Segmented control — `primitives::SegmentedControl` (`crates/bolt/src/primitives/segmented_control.rs`)

A `--background` track with a 1 px `--line` border, cut 6 (`crates/bolt/src/tokens.rs:423-431`), 2 px
padding, 2 px gap. Each segment is 26 px high, 10 px side padding, 6 px gap, 13 px
icon, 12 px label (`crates/bolt/src/tokens.rs:423-431`). Active segment: a **`--raised` thumb cut 4**
and **`--strong` text** (`segmented_control.rs:350-380, 420-470`). Inactive: `--muted`,
hover thumb at `--hover`. Keyboard focus draws a **2 px `--tint` underline** inside the
segment, never a ring. Disabled: fill and content at 45 % together. A control marked
`tabs(true)` keeps the same look and exposes the tab roles.

### Checkbox — `controls::Checkbox` (`crates/bolt/src/controls/checkbox.rs`)

A **16 px box cut 4** (`crates/bolt/src/tokens.rs:434-438`). Checked: `--accent` fill and a 12 px check
glyph in `--on-accent` (`checkbox.rs:100-150`). Unchecked: `--line-2` ring
(`theme.input`). Focus: the 1.5 px tint ring outside the fill (checked) or inside the
ring (unchecked). Label: 13 px, 10 px gap, vertically centred. Disabled: ring, fill and
label fade; the label moves to muted. **There is no mixed state.** A group that needs
one is `GroupCheckbox` below.

### GroupCheckbox — derived, `src/explorer/usage/cleanup.rs:476-514`

A cleanup group can be partly marked, and Bolt's `Checkbox` cannot draw that. The
box is Bolt's `Checkbox` box and nothing else — 16 px, cut `KEYCAP`
(`crates/bolt/src/tokens.rs:434-438`) — and **off** and **on** are exactly Bolt's two
states: off is the inset 1.5 px `--line-2` (`theme.input`) ring, on is the `--accent`
(`theme.primary`) fill with the 12 px check in `--on-accent` (`theme.primary_foreground`)
(`crates/bolt/src/controls/checkbox.rs:100-150`). **Mixed** — the state Bolt omits — adds
the `--tint` wash at 12 % (`--selected-item`), a 1 px `--tint` ring and a 1.5 px `--tint`
dash, the three values `src/explorer/usage/cleanup.rs:473, 503-513` draws. It is not a new
component style; the app draws this box at `src/explorer/usage/cleanup.rs:483-514` and
artboard 06 draws it too.

### Text field and search field — `controls::input`, `controls::search_field`

Height 30 (24 inline), cut 8, padding x 10, gap 8, value 12.5 px
(`crates/bolt/src/tokens.rs:391-407`). Fill `--background`, border `--line`; focus adds a 1.5 px tint
ring; placeholder `--muted`. A trailing action inside the field is a 24×24 icon button;
a match count is 11.5 px mono, at most 96 px wide. The search field's filter trigger
(`src/explorer/toolbar.rs:443-470`) is the same 24×24 box, tinted and washed while on.

### Select trigger — `controls::select_trigger`

Same box as a field: 30 px, cut 8, 10 px padding, 8 px gap, 14 px leading icon, 12 px
chevron (`crates/bolt/src/tokens.rs:391-407`). The open menu is `Menu` below.

### Menu — `composites::menu_popup`, `composites::menu_item`

Panel: `--raised`, 1 px `--line-2`, cut 12, 8 px vertical padding, 6 px row inset, rows
30 px, max height 220 (`crates/bolt/src/tokens.rs:448-456`). Row: 13 px, 10 px padding, 8 px gap; a
highlighted row takes `--tint` at 14 % and `--strong` text. Section heading: 11 px
uppercase label. Separator: 1 px `--line`. Disabled row: 45 %.

### Keycap — `primitives::Kbd` (`crates/bolt/src/tokens.rs:359-369`)

Mono 10.5/14, 6 px horizontal and 2 px vertical padding, cut 4, `--line` border,
`--muted` text. On a filled button the keycap instead takes `--on-accent` at 14 % and
5/1 px padding.

### Progress — `primitives::Progress` (`crates/bolt/src/primitives/loading_state.rs:188-260`)

A 4 px track (`crates/bolt/src/tokens.rs:928`) of `--progress-track` — `--tint` at 25 %
(`tokens.rs:930`) — with a `--tint` fill, square ends (`Radii::SM` is 0 px in the default
style, `crates/bolt/src/tokens.rs:81-90`). One tint, no second colour. Clamped 0–1 and
announced as a progress indicator; the label it takes is announced, not drawn, so its
numbers go in mono beside it, never on the bar (rule 10).

### StatusChip — `composites::StatusChip` (`crates/bolt/src/composites/status_chip/mod.rs`)

A status-bar chip: 26 px high, cut 6, 12 px padding, 8 px gap, 13 px icon
(`crates/bolt/src/tokens.rs:1799-1803`), on the island fill. Clickable chips take `--raised` on hover
and `--line` pressed. A toned chip draws its text semibold in the tone; with `wash()` it
sits on the tone at 12 %.

### Island — `composites::Island` (`crates/bolt/src/composites/island.rs`)

`--panel` fill, 14 px cut top-left/bottom-right (`crates/bolt/src/tokens.rs:1996-2005`), a 1 px
`--island-edge` hairline, and an 8 px desk gutter between islands and to the window
edge. No shadow. A side panel docked inside a document repeats the gutter on its left
and top.

### Grid — `components::grid` (`crates/bolt/src/components/grid/mod.rs`)

Header 40 px including its 1 px `--line-2` bottom edge, row 31 px (30 + 1 px divider),
10 px cell padding, mono 12.5 px text, 10.5 px type text, 12 px header icon, 6 px
header gap, tint at 12 % behind a selected cell (`crates/bolt/src/tokens.rs:1097-1125`). No row-number
gutter unless the host adds one. The explorer borrows its header height through
`bolt::fonts::grid_header_height` (`src/explorer/table.rs:900`).

### ListRow — `composites::ListRow` (`crates/bolt/src/composites/list_row.rs`)

Not a widget: the selected/hovered/focused states of a row. Selected: `--selected-row`
wash and, with `selection_bar(true)`, a 2 px `--tint` bar on the leading edge
(`list_row.rs:22-40, 80-120`). Hover: `--hover`, only while not selected. Focus: the
selection wash plus the bar, shown only while focus is visible. Rows have no cut.

### TreeNav and document tree — `components::tree_nav`, `components::document_tree`

Row 26 px, indent 14 px per depth, 12 px side padding, 7 px gap, 12 px chevron, 15 px
icon, 13 px label, 11 px meta, 2 px selection bar (`crates/bolt/src/tokens.rs:1040-1062`). Indent
guides run through the depth-0 chevron.

### Splitter — `composites::Splitter` (`crates/bolt/src/composites/splitter/mod.rs`)

A 6 px gutter (`crates/bolt/src/tokens.rs:994-1004`) with a three-dot grip (2 px dots, 3 px gaps,
12 px total). Drag resizes, arrows step, double-click or Enter collapses. The app's
sidebar and details handles use the same 6 px hit area with a 2 px tint line on hover
(`src/explorer/sidebar.rs:1124-1135`).

### Modal — `modals::Modal` (`crates/bolt/src/modals/modal.rs`, metrics `crates/bolt/src/tokens.rs:135-181`)

A cut-18 card, `--panel` fill, 1 px `--line-2` border, over `--overlay` (62 % desk).
Header **46 px**, padding x **18**, 10 px gap, 16 px icon, **14 px / 700** title, a
keycap and a 13 px ghost close button. Body padding **18**, blocks 14 px apart, minimum
96 px. Footer: 18 px side padding, 12 px vertical, 8 px gap, actions right-aligned,
primary last. Default width 480 (the review dialog sets 560). A danger modal adds a
2 px `--danger` edge along the header top.

### Toast — `crates/bolt/src/toast.rs` (`crates/bolt/src/tokens.rs:897-918`)

440 px wide, 14 px horizontal and 12 px vertical padding, 4 px kind stripe, 16 px kind
icon, 12 px close icon, title 13 / body 12.5, meta 11 mono, 8 px row gap, 16 px from the
document edges, at most **4** stacked (`crates/bolt/src/toast.rs:267`).

### Chart — `chart/` (`crates/bolt/src/chart/mod.rs`, `legend.rs`, `crates/bolt/src/tokens.rs:2285-2305`)

Line/column charts with axes, decimation, a stat line and a legend. Legend chip: 10 px
square swatch, 4 px gap, 11 px label, 4 px padding, 1 px hairline; a hidden series is at
40 %. The fileflux Rings chart is **not** this component; see the pattern.

## App patterns

Every pattern cites the Fileflux source that draws it and lists the components it
composes. Sizes are the app's own; no new token is introduced.

### Window shell — `src/explorer/view.rs:4137-4195`

The desk (`--desk`) with an 8 px outer gutter, the sidebar island, an 8 px gap, the
document island, then the 38 px status bar at the bottom of the same column
(`view.rs:4468-4469, 4968`). Islands are `Island`: `--panel`, cut 14, 1 px
`--island-edge`. Content is 13 px `--foreground`, 8 px gaps
(`IslandMetrics::GAP`). Components: `Island`, `StatusChip`, `Button`.

### Section label — `src/explorer/sidebar.rs:145-158`

The app has **one** section label. 11 px / 400 in the interface face, sentence case, no
tracking, `--muted`. It is **not** Bolt's `Text::Label` (Archivo Expanded 800, 11 px,
uppercase, 0.14em tracking): the app's only uppercase label is the treemap column's own
header name (10.5 / 800, `src/explorer/usage/treemap_view.rs`, `header`), which is a column
header documented in the Treemap pattern, not a section label. The sidebar sets the
section label 24 px above and 8 px below its list, 16 px inside the island
(`sidebar.rs:146-157`); the findings panel draws the same label for `Selection`,
`Worth a look` and `Marked` inside its own 14 px padding and 14 px gaps
(`src/explorer/usage/panel.rs:208-222`, 11 px / 400 on an 18 px line). This is the
label for every artboard heading that is not a title or a table header, except inside the
sidebar, whose section headers are the uppercase fold buttons of the Sidebar pattern.

### Sidebar — `src/explorer/sidebar.rs`, artboard `design/sidebar-refresh/01-cards-and-device-group.html`

The authoritative sidebar pattern: artboard `01` of the sidebar refresh
(`odd/tasks/connect-server-form.md`, S11–S14), implemented in `sidebar.rs`. Artboard `02`
(flat server rows, Unmounted as a section) is the alternative that was not adopted; it
stays documented in its own entry below.

290 px default (range 200–600, `src/core/settings.rs:58`), resizable through a 6 px
handle in the gutter (`sidebar.rs`, `resize_handle`). Inside, in order:

- Header: 48 px row, 14 px inset, one 30×30 ghost icon button (`hamburger_row`).
- Section header (`sidebar-section-header-row`, `sidebar-section-header`): the one sidebar
  heading, uppercase Archivo 600 at the header size (12 px by default), 0.08em tracking,
  `--muted`, 16 px inset, 12 px above the row, a row of `header × 1.5 + 14` px. The whole row is a
  button (`FoldToggle`): the title at the left, a 14 px chevron at the right, down while
  open and right while folded. Network adds a 24×24 ghost `+` button
  (`sidebar-section-add`, opens Connect to Server) before the chevron. A folded header shows
  the section's item count in mono (`section-count`). Click, Enter and Space toggle it;
  hover is a wash, keyboard focus is the ring. The state is saved in settings
  (`collapsed_sections`). This is the exception to rule 6 below; it supersedes the Section
  label pattern inside the sidebar only.
- Nav row: `ListRow` with the 2 px bar, minimum height 26, 16 px side padding, 8 px gap,
  15 px glyph (`--muted`, `--tint` when active), label at the row size (14 px),
  `--strong` when active (`row_shell`, `nav_row`). Favorites use the folder glyph.
- Favorites empty state: a dashed 1 px `--line-2` box, 10 px/12 px padding, caption-size
  `--muted` text (13 px), 16 px inset.
- Network notice: caption size `--muted`.
- Server card (`server-card`): a 12 px-inset card with a 1 px `--line` border and an 8 px
  cut at top-left and bottom-right (the `INPUT` cut), the network glyph, the name at the row
  size and the protocol under it (`WebDAV`, `SFTP`, `SMB`, `FTP`, `FTPS`, `Nextcloud`) at the
  caption size in `--muted`. A status dot (`server-status-dot`, an 8 px square with 4 px cuts,
  the `KEYCAP` cut) is solid `--success` while the server is mounted and a hollow `--muted`
  ring when it is not; while mounted an `unmount-button` (24×24 ghost, eject glyph) sits left
  of it. Selected is the nav row rule on the card: a `--tint` wash plus a 2 px `--tint` edge,
  while the active tab is inside the mount. The right-click menu is the bookmark's. A gvfs
  mount of a saved server (same account by `ServerUri::same_as`) is only this card's
  connected state and never a Devices row (S11); unsaved network mounts and phones stay in
  Devices.
- Analyzed row: 26 px, 16 px margin, 8 px padding, 8 px gap, 14 px `--info` pie glyph,
  label `Disk usage · <name>` at the caption size, trailing state at `--muted`.
- Device row (`device-row`, `device-meter`): a `ListRow` of auto height, 8 px vertical
  padding, 5 px gap; the name and the used percent (mono, `--muted`) on one line, the name
  `--strong`; a 4 px bar inset 25 px on `--raised` with an `--info` fill, or `--warning` from
  85 % used; an `N free` line in mono (`--muted`); the eject button and a 22×22 dots button
  that turns raised with a `--line-2` border while its menu is open. The percent, the bar and
  `N free` are left out when `statvfs` gave no numbers.
- Unmounted (`unmounted-group`, `unmounted-toggle`, `unmounted-row`): the devices that are not
  mounted fold into one row at the bottom of Devices: the row-size label `Unmounted`, the count
  in mono and a chevron, folded by default; its rows show the name with `Not mounted` (or
  `Locked`) in mono, `--muted`.
- Type scale: row, header, caption and mono sizes come from the Fileflux-local type scale
  (`core::type_scale`, `[preferences.type_scale]`): defaults row 14, header 12, caption 13,
  mono 12.5 at 100 % (Bolt's own 13, 11, 12 and 12), a global multiplier of 85–120 %. It
  applies to the sidebar, list, grid and status bar text Fileflux sizes itself; Bolt's
  components keep their sizes.

Components: `Island`, `ListRow`, `Button` (ghost/icon-only), `Chamfer`, `Icon`, `Menu`.

Deviations from the Section label pattern and the rules, adopted with artboard `01`:

1. Header face: uppercase Archivo 600, header size, 0.08em tracking, `--muted`, for the
   sidebar only (Archivo Expanded is not used). Rule 6 names this exception.
2. Device bar: 4 px high (the former meter was 3 px).
3. Status dot: an 8 px square with 4 px cuts (`KEYCAP`), not a circle, to keep rule 1.
4. Server card: 1 px `--line` border, 8 px cut (`INPUT`); a card is not a bare fill (rule 11).
5. The type-scale panel (`type-scale-panel`, `type-scale-slider`) is artboard-only tuning
   tooling, never app UI: a floating `--raised` surface with a 12 px cut. The app edits the same
   scale in a Settings modal, designed separately.

Departures of the implementation from the artboard: the hover wash of a card row is a
rectangle (the card's cut corners are drawn by its outline, not clipped); and the
`Connect to Server…` row that preceded the cards is gone, replaced by the header's `+`.

### Sidebar alternative (not adopted) — `design/sidebar-refresh/02-flat-rows-unmounted-section.html`

Artboard `02` draws saved servers as flat nav rows (`server-row`) with the protocol in mono at
the right and Unmounted as its own section, collapsed by default, and shares the header, the
device row and the type scale with `01`. It is an alternative: nothing of it is implemented.

### Explorer toolbar — `src/explorer/toolbar.rs:183-330`

One row, 50 px high, inner padding 14 px left / 10 px right, 6 px gaps, bottom 1 px
`--line`; when the pane is narrow the search and view toggle move to a second 44 px
row. Contents: ghost icon buttons for back / forward / up (32×30), the breadcrumb bar
or path editor (30 px, `--background`, 1 px `--line`, 4 px padding, 7 px per segment,
13 px text, 12 px chevrons, 6 px gap, `--line-2` chevrons; `toolbar.rs:471-660`), the
search field with its 24×24 filter trigger, the view toggle (a 28×24 segment set, 2 px
padding, 2 px gap; raised and `--tint` when active; `toolbar.rs:401-440, 660-695`), and
one ghost icon-only overflow button. Toolbar controls are Bolt `Button`s.

### Explorer subbar — `src/explorer/view.rs:4774-4870`

44 px high, 20 px side padding, 10 px gaps, 1 px `--row-divider` below. Title: 16 px
700 `--strong`, at most 200 px wide. Meta beside it: mono 12 `--muted`
(`3 of 4 items`). Then the flexible gap, secondary `Sort` and `Filter` buttons with
15 px icons, and the primary `New folder` (or danger `Empty Trash`) at the end.

### Table (details list) — `src/explorer/table.rs:844-910`

Built on `gpui_component::table::DataTable`, not on a Bolt table widget (Bolt has none;
its `Grid` is the row/cell renderer for data views). Header: the grid's 40 px, 12 px /
600 `--muted`, sort arrow `--tint`, 1 px `--line` bottom edge. Rows: 28 px in the
explorer (24 compact), 12 px cell padding, 1 px `--row-divider`, selected row
`--selected-row` wash + 2 px `--tint` bar, folder glyph 14 px `--info`, name 13 px,
size and modified 12 px. No row numbers.

### Explorer entries: grid and compact — `src/explorer/entries.rs`, `zoom.rs`

Grid (`src/explorer/zoom.rs:69-88`, Medium — the app's default): a 112 px tile on a
2 px gap, a 64 × 52 thumb box with the 62 × 46 folder silhouette centred, a 40 px
label block and a 28 px meta line; name 13 px, item count 11 px mono, both centred.
Compact (`src/explorer/zoom.rs:119-131`, Medium): a fixed 190 × 32 cell, 2 px apart
across, a 20 px icon and a one-line 13 px name; the capture places the labels 194 px
apart inside 24 px side padding and the raised branch starts 4 px down. List: the
table above. A selected tile or cell takes the `--selected-item` wash; a selected list
row the `--selected-row` wash plus the 2 px tint bar, never a filled block.

### Details panel — `src/explorer/inspector.rs:641-758`

300 px (range 240–600, `src/core/settings.rs:61-62`), 1 px `--line` on its left, 16 px
inner margins, scrolls. Preview box: 180 px, `--background`, 1 px `--line`, centred
glyph. Title 14 px / 700 `--strong`; subtitle 12 px `--muted` (`Folder`, `File · RAW`).
Facts: 12 px rows, 8 px apart, term `--muted` left, value mono right-aligned, wrapping
(`inspector.rs:727-758`). Empty selection ends with a 24 px-padded 12/18 centred hint.
The permissions editor below it (`src/explorer/permissions.rs:717-870`) is the same
definition-list style: a 12 px/600 `Permissions` heading, an Owner select (30 px, cut 8,
10 px padding, 12 px chevron), three permission classes with a 74×22 option cell per
choice, an 11 px/600 `Allow executing` checkbox row, and a Group select.

### Status bar — `src/explorer/view.rs:4968-5180`

38 px on the desk, 16 px side padding, 14 px gaps, 12 px `--muted`. Left: the count
`N items` / `N selected · size` in `--foreground` when a selection exists. Right: a 6 px
success square with the volume's `N free of N`, or a warning line. The disk usage view
replaces the left text with its own footer (`usage_view.rs:275-330`) and keeps the
volume line on the right.

### Disk usage subbar — `src/explorer/usage_view.rs:34-52, 100-270`

44 px, 20 px padding, 10 px gaps, 1 px `--row-divider`: a 16 px/700 `Disk usage`
title, then the mono trail of folder segments (`12 px`, `/` separators in `--line-2`,
ancestors `--muted`, current `--strong`), the stale `freed space is an estimate` note
(11 px mono `--warning` with a 12 px icon), the `Usage`/`Cleanup` segmented tab list,
the `Treemap`/`Rings` segmented chart toggle (disabled on Cleanup), and one secondary
`Stop` / `Analyze again` button.

### Ranked list and Rings chart — `src/explorer/usage_view.rs:340-460`, `rings.rs`

Rings: a 360 px column, 14 px padding, 1 px `--line` on its right; the 332 px chart
centred, the folder name 15/700 and its size mono 11 in the 38 %-radius hole; the three
largest top-level rows as a legend under it (8 px swatch, 8 px gap, 12 px name
`--foreground`, size mono `--strong`, 6 px row gap). Chart colours are the documented
ladder of `src/core/usage_chart.rs:330-430`: hue `.600`, saturation `.78`, lightness
`.66 − .07 × branch step − .05 × (depth − 1)`, clamped `.28–.70`; the folded rest is
`hsl(.76,.08,.28)`. Three rings, centre hole 38 % of the radius, slices start at 12
o'clock and run clockwise; the selected slice is 15 % lighter. List: 40 px header
(`Name`, `Share`, `Size on disk`, `Items`), 28 px rows, 12 px padding, the share as a
6 px `--line` bar with a `--info` fill, numbers mono 12 right-aligned, selected row
`--selected-row` + 2 px bar, 14 px chevron and 14 px folder glyph, folder name 13 px.

### Tooltip — `gpui_component::tooltip::Tooltip`, `src/explorer/toolbar.rs:462`, `src/explorer/tabstrip.rs:322`

The app has one tooltip: gpui-component's `Tooltip::new(text)` attached with
`.tooltip(|window, cx| Tooltip::new(text.clone()).build(window, cx))` on a stateful
element (it needs an id). It is plain text on the popover surface (`--popover` fill,
`--popover-foreground`, 1 px `--line` border, medium shadow, 12 px margin from the
element), the same one the toolbar buttons, the tab strip, the sidebar rows and the
permissions matrix already show. Nothing about it is drawn per screen.

- **Rule: any text that can be cut shows its whole self on hover.** Every element that
  truncates (`.truncate()`, an ellipsis, a column narrower than its text) carries the
  tooltip with the full, uncut string — a path as the full relative path, a name as
  the whole name, a line as the whole line. A text that always fits has none.
- **In the disk usage view** that is: the Selection block's path and name, a finding's
  line and path, a Cleanup row's path and hint, the Review dialog's rows, the footer's
  status line, the ranked list's name column, and the treemap column header's name and
  path/size line (`src/explorer/usage/tip.rs`, `FullText::full_text`, the one helper
  that gives the element its id and the tooltip).
- **The treemap's hover card is not this tooltip.** It follows the pointer over a tile
  (see Treemap, Hover card) and sets its name whole, wrapped, so it never truncates.

### Treemap — derived, `src/explorer/usage/treemap_paint.rs`, `treemap_view.rs`, `treemap.rs`

Bolt has no treemap, and a treemap is not a stack of panels: on a real home (880 GB,
13 M items) a frame, a band and a gutter at every level ate the space, leaves turned into
empty boxes and a kind shown as an 8 px swatch left the map grey on grey
(`odd/tasks/usage-treemap.md` S9). The pattern is flat tiles filled by kind, after
disktree's map but built from this file's tokens only.

- **Legend.** One swatch per hue, in this order: `Code` (info), `Cache & build`
  (warning), `Toolchains` (success), `Git` (muted), `Media` (danger), `Other` (none),
  then the hatched swatch `Regenerable`. Build output and caches share the warning
  hue, so they share **one** swatch, `Cache & build`; there is no separate `Build`
  entry. A file whose extension names no category takes the kind of its folder, and a
  folder named only by a generic name (`deps`) inside build output or a cache stays that
  kind, so the `.rlib`, `.rmeta` and `.o` files of a `target` are drawn in its hue.
- **Ground.** The map column is `--background` with 14 px padding; a 24 px header row
  (the folder's name 10.5 / 800 uppercase `--muted`, then the mono path, size and item
  count, and an inline `Up a level`) and an 18 px legend row sit above and below it. The
  map itself is `--background`, and that ground is also the line between tiles.
- **Quads only (performance).** The app paints thousands of tiles per frame, so the
  pattern must be paintable with **filled quads plus at most one path per hatched
  tile**: no frame, hairline, chamfer, clip, shadow, rounding, inset or per-level
  padding on a tile; no text for a tile that cannot show it. A tile that has drawn
  children paints nothing under them (only the top level paints its strip and band
  zone), so no pixel is painted twice except by the hatch, the selection and the labels.
- **Fill by kind.** A tile is its kind's fill from the Kind fill ladder: step 1 for the
  top level, 2 for its children, 3 from the third level down. A tile of no kind (and
  Others) uses `--kind-none`. Kinds read at a glance because the whole tile is the
  colour, never an 8 px swatch; the 8 px swatch survives only in the legend and the
  Selection block.
- **Separation.** Siblings are told apart by **1 px of `--background`**: each tile's
  layout rect is snapped to whole pixels and painted 1 px short on its right and
  bottom. There is no gutter, padding or cut anywhere else.
- **Top level only: strip and band.** A top-level tile carries a **2 px strip** on its
  top edge in the kind's semantic colour (`--info`, `--warning`, `--success`, `--muted`,
  `--danger`; `--line-2` for no kind and Others) and, under it, a **20 px name band**:
  the name left (13 / 600 `--strong`, ellipsis) and the size right (mono 12 `--muted`,
  dropped under 110 px). The band exists only when the tile is at least 44 px wide and
  tall enough for it plus the 6 px a folder needs to open (`Options::min_open`,
  `band_fits` in `src/core/treemap/layout.rs`); children are laid out below its 22 px. No deeper level has a strip or a band.
- **Deeper levels: chained labels.** A deeper tile is labelled at its top-left, 5 px in
  and 3 px down: the name (Archivo 12 / 500 `--strong`) and the size (mono 11
  `--foreground`, 8 px after the name), on one 14 px line. A tile's biggest child sits
  in the same corner, so when both are labelled the child's label is the **next line**
  (14 px lower), and the chain continues (`personal 214 GB` / `Rust 172 GB` /
  `dbflux-worktree` / `main`). A label is drawn only if it fits inside its tile and
  inside its biggest child; the size is dropped before the name; a label that would land
  on one already placed (ancestors first) is not drawn. A tile too small for text is
  colour texture, never an empty box with a label-less frame. The size is
  `--foreground`, not `--muted`: `--muted` measures 1.7 : 1 on the step-3 warning and
  success fills (2.2 : 1 on info 3) against 3.3–4.3 : 1 for `--foreground`.
- **Labels stay on the visible part of their tile.** The band and the chain are placed
  against the part of the tile that is on screen — the tile clipped to the map — not at
  its own corner: a tile zoomed past the map's edge keeps its name at the map's top and
  left, the way a sticky header does, clamped so the label never leaves its tile (a
  tile with less than a label's height left on screen shows none). The label's room is
  the visible width, so a big zoomed folder never loses its name because its corner is
  off screen.
- **Down to a minimum tile, not a fixed depth.** A folder is laid out as far as its
  area allows: it opens while the area left for its children is at least 6 × 6 px.
  Children thinner than **3 px**, and the tail past 96 children, fold into one
  **Others** tile (S2.1, `select_nth_unstable_by`); the bytes of a folder not listed
  below it are Others as well. A tile either has drawn children or is a filled leaf.
- **Overflow pages.** When the largest child of the folder shown would leave the others
  together a proportional strip narrower than 120 px (and is bigger than all of them),
  it gets a page to itself and they go to the next one, laid out at their own scale; the
  rule repeats on what is left (`layout_wide` in `src/core/treemap/layout.rs`). The first
  page is the map's width less a 48 px peek of the next, the following ones half of it.
  A map narrower than 240 px never overflows, and with no dominant child the layout is
  the one-page one. **Areas compare only within a page, not between pages**; the labels
  carry the sizes. Folders below the top level are never paged.
- **Others.** The neutral `--kind-none` fill at its depth, no tint, no ring, no strip
  colour of its own, and the label `Others` (with its size) only if it fits. It is never
  drawn as selected: Others has no selection state. It does answer the pointer: the
  hover wash and the hover card say `Others`, its size and share, and how many smaller
  items it folds (`N smaller items folded`). A click on it selects nothing and never
  drills (it is no folder), but it still starts a pan.
- **Hover card.** The deepest tile under the pointer, Others and the walk's partial map
  included, gets the hover wash and a card 12 px off the pointer, painted over
  everything and kept inside the window (`tip.rs` `floating_card`): `--raised`, 1 px
  `--line`, 8 px padding, up to 240 px wide — the name (`--strong`, wrapped whole), the
  size and its share of the drawn folder (`--muted`), the item count and, when the
  space can be had back, the reason.
- **Reclaimable hatch.** Diagonal 1 px `--hatch-line` lines, 7 px step, painted **over
  the fill** of the topmost reclaimable tile — the whole tile, its children included —
  and under the labels. Independent of kind; the legend names it. One path per hatched
  tile.
- **Selection, hover and focus.** Selection is the `--selected-item` wash (tint at 12 %)
  plus a 2 px `--tint` inset edge over the tile's rect; the keyboard cursor a 1.5 px
  `--tint` ring just inside it; hover a `--hover` wash over the deepest tile under the
  pointer. Three different visuals; none of them is a fill colour of a kind.
- **Navigation.** The map is moved like a map, not a page. **Scroll** (a wheel or a
  trackpad) pans a zoomed or overflowing map vertically and horizontally, and **Shift + wheel** pans
  it sideways; **Ctrl + wheel** and the **pinch** zoom toward the pointer, with the
  same rules as before — magnify until the folder under the pointer fills the map,
  the next step enters it, and zooming out at the fit scale goes up one level
  (animated; a pinch takes one level per gesture) — except at the analysis root, which
  has no level above it inside the view: there Ctrl + wheel at the fit scale does
  nothing, and leaving the view stays Up's job. A **drag** pans too, and it starts from
  **any press inside the map** — on a tile, on an Others tile or on a gap — so no part
  of the map refuses the gesture; only a tile also answers the click. Unzoomed, an overflowing map has nothing to
  pan vertically, so a plain vertical wheel pans it sideways. The arrow keys pan it the
  least that shows the tile they select (also the folder left when going up). With the
  whole content in view scroll has nothing to pan and does nothing; it never leaves a
  margin past the content's edge. Only an overflowing map draws a **scroll thumb**: 4 px
  of `--muted` along the bottom edge, not interactive. There is no hint text and no
  extra control.
- **Home-sized sample.** `design/refined-usage/05-treemap-panel.html` lays out a tree
  modelled on a developer home, 880 GB and several thousand folders over 6 levels
  (`dev` with Rust projects and their `target`s, `.local/share` with containers,
  flatpak and Steam, `.cache`, `.cargo`, `.rustup`, media), in JavaScript from the
  container size (squarify, as `treemap.rs`), so the same rules can be judged at the
  scale of the real map and at any window size.
- **Measuring state.** Until the walk ends there is no tree, so the map draws what
  is counted so far instead of waiting: **one level** of tiles from the streamed
  rows (`Partial::ranked`, `src/core/usage.rs:538-575`), in the finished map's own
  rules — the 2 px strip and 20 px name band, the step-1 kind fill and the 1 px
  `--background` line — but with no children and no hatch, because nothing below or
  inside a row is known yet (`design/refined-usage/07-treemap-measuring.html`)
  (`treemap.rs` `PartialMap`, `session.rs` `partial_layout`). A grown row takes a
  bigger tile; a row with no measured bytes yet gets no tile, so the folders the walk
  has not touched are counted in the text and never drawn. The tile tail folds into
  `Others` at the same 96-child limit the finished map uses. The map is laid out
  again only when the counted rows or the map's size change, never on a repaint.
- **Progress line.** While the walk runs, the column adds an 18 px row between the
  map and the legend: Bolt's `Progress` bar (`Progress`, 4 px) of the children
  finished over the children found, with `N of N measured` in mono 12 `--muted`
  beside it (rule 10: the number never sits on the bar)
  (`treemap_view.rs` `measuring`, `session.rs` `children_measured`). The footer's
  status line ends with the same count (`Measuring… 404 GB in 6.1 M items so far ·
  105 of 160 children measured`). The map header says the totals counted **so far**
  while they are still growing, the subbar's `Analyze again` is Bolt's `Stop` button,
  and the panel has no Selection block (there is no tree to select from): `Worth a
  look` says `Measuring…`, and `Review…` is disabled.

### Findings panel — `src/explorer/usage/panel.rs:45-520`

320 px, 14 px padding, 14 px gaps, 1 px `--line` on its left. Section label: the
Section label pattern, sentence case 11 px / 400 `--muted`, for `Selection`,
`Worth a look` and `Marked`. Selection block: relative path mono 12 `--muted`, name 13/600
`--strong` with an 8 px kind swatch and 12 px kind label, size mono 16/500 `--strong`
beside `N% of the analysis` mono 12 `--muted`, then 12 px facts 4 px apart (term muted,
value mono right). Findings: rows with a Bolt `Checkbox` (16 px keycap box), title 12
`--muted` and size mono 12 `--strong`, path mono 12 `--foreground`, 6 px vertical
padding, `--row-divider` bottom. Marked block: `N folders` with mono 12 `--strong`
size, then the one meter of the panel — Bolt's `Progress` bar of the volume in use:
4 px, `--progress-track` under a single `--tint` fill (`panel.rs:465-478`) — two mono
12 `--muted` projection lines, and one full-width primary
`Review…` button. A trailing `--warning` line for marks elsewhere.

While the walk runs there is nothing to list yet: `Worth a look` shows one line of
mono 12 `--muted` copy, `Measuring…` — the words the empty list and the Rings hole
already use — instead of the empty state, and a stopped walk shows
`Not checked: the walk stopped before it ended.`, because nothing was checked
(`panel.rs` `findings_note`). `Review…` is enabled only when a mark waits for it and the walk is over; at
zero marks, or while measuring, it is disabled through Bolt's own disabled state (fill and content at
45 %, `crates/bolt/src/tokens.rs:352`), which is what the panel's `Marked` block
draws while measuring and before any mark (`panel.rs` `review_ready`).

### Cleanup table — `src/explorer/usage/cleanup.rs`

34 px column header: `Folder`, `Project marker`, `Items`, `Last modified`, `Size on
disk`, 12 px/600 `--muted`, 12 px padding, fixed column widths (40 check, 180 hint, 96
items, 126 modified, 116 size), 1 px `--line` beneath. Under it the table is one
virtualized list (`uniform_list`) of **31 px rows**, Bolt's `Grid` row height: a
virtualized list needs one row height, and the group rows and the folder rows share it.

The two row kinds must read apart at a glance, so they differ in surface, weight and
indent, never in a new style:

- **Group header** — a `--raised` band (the surface cards and menus use) between two 1 px
  `--line` rules. `GroupCheckbox`, the label 13/600 `--strong`, the folder count mono
  12 `--strong`, the safety note 12 `--muted`; the group's item count and its total
  size sit right in the `Items` and `Size on disk` columns, mono 12 `--strong`.
- **Collapsing** — a group header is a disclosure: its first element is the **row chevron
  of the Ranked list** (`Ranked list and Rings chart` above, `usage_view.rs:548-580`),
  reused as is, not a new glyph: a 12 px chevron in a 14 px cell, `--muted`, pointing
  down (`ChevronDown`) while the group is open and right (`ChevronRight`) while it is
  collapsed, 8 px before the label and vertically centred on the header. Clicking the
  chevron or the label toggles the group; the checkbox keeps marking the whole group and
  does not toggle. A collapsed group is its header line alone, which keeps its checkbox
  (and its mixed state), label, folder count, note, items and total: collapsing hides
  rows, never numbers (`06-cleanup-tab.html` shows `Rust build output` collapsed). The
  state is the session's: it survives the walk's updates and Analyze again of the same
  root, and another root starts with every group open. Left/Right do not collapse: the
  Cleanup list has no focused row to apply them to.
- **Folder row** — the `--panel` surface of the island, a 1 px `--row-divider` beneath,
  and **indented one cell padding (12 px)** under its header: the `Checkbox` and the
  path start 12 px right of the header's box and label. Relative path mono 12
  `--foreground`, marker 12 `--muted`, items and date mono 12 `--muted` right, size
  mono 12 `--strong` right; a marked row takes the `--selected-item` wash.

**Every folder of a group is listed**, in the finished and in the measuring state:
there is no "N more folders" row and no limit per group. The list scrolls and draws
only the rows in view, so a group of hundreds of `node_modules` stays smooth.

**Measuring state** (`design/refined-usage/08-cleanup-measuring.html`). The tab is not
empty while the walk runs, like the treemap and the Rings it sits beside. A folder
the finder recognises is listed **when its own subtree is fully measured**, so its size
is final the moment it appears (never a growing number): groups appear and grow as
candidates are found, and only the topmost folder of a nest is listed, as in the
finished list. Because a listed size is final, its row is **markable at once** (the
same `Checkbox`, the same marks the Usage tab and the findings panel share). What
changes while measuring:

- the group's total says **so far**: mono 12 `--muted` `so far` in the group's
  `Last modified` cell, right-aligned beside the total (the cell is empty on a
  group row otherwise, so no column changes width);
- a **progress line** under the list, the Treemap's own (`cleanup-progress`: Bolt's
  `Progress`, 4 px, with `N of N measured` in mono 12 `--muted` beside it, rule 10),
  the same count the treemap and the status line say (`session.rs`
  `children_measured`);
- the footer's line says `reclaimable so far in N folders` and ends with the
  `N of N children measured` count, like the Usage tab's; `Review…` is the same filled
  `button-primary` as the findings panel's (rule 4: the view's one filled control), inline
  size in the footer (`usage_view.rs` footer), and it is disabled
  until the walk ends, because removing a folder while the walk may still be inside it
  would change the totals under it (`session.rs` `review_ready`). Marks made meanwhile
  are kept and counted in the footer;
- no empty copy is shown before the first candidate: the table has its header, the
  progress line says how far the walk is, and a walk that ends without candidates ends
  in `Nothing to clean up here: …`.

When the walk ends, the streamed list is replaced by the one worked out from the
finished tree; the two hold the same folders, so the rows only settle in order.
A stopped walk keeps the candidates it found.

### Review dialog — `src/explorer/usage/review.rs:38-205`

Bolt `Modal`, width 560: header 46 px with the trash icon, `Review N marked folder(s)`
14/700, an `Esc` keycap and the close button; body 18 px padding — a 12.5 `--muted`
lead paragraph, 28 px rows (relative path mono 12, size mono 12 `--strong`,
`--row-divider`), a 13/600 `Total` line with the mono total, and the mono 12 `--muted`
projection; footer 18/12 padding, 8 px gap — secondary `Cancel`, danger
`Delete permanently…` (soft red fill + `--danger` text), then the primary `Move to
Trash`. Escape, the scrim and Cancel keep the marks.

### Connect to Server dialog — derived, `design/connect-server/02-two-pane-recent.html` (chosen; `01-stacked-form.html` and `03-address-first.html` are alternatives)

Composed from documented components, with no value of its own. A Modal (width 760 in the
two-pane artboard, 520 in the stacked and 640 in the address-first one) holds a form whose fields follow a
protocol Select trigger. Its `Menu` lists the protocols, one 30 px row each with the
scheme as a mono 11 hint and a check on the chosen one. Each field is a `Text field`
(30 px, mono for host, port, share, folder and user) under a 12/500 `--foreground`
**field label**, with 6 px between them. A field's error is a 12/500 `--danger` line
under it, its caption a 12/400 `--muted` line. Fields sit in **form groups** (12 px
apart) headed by a Section label (11 px `--muted`). `Anonymous` and `Remember password`
are Checkboxes. The password field's trailing action is the 24×24 icon button (show or
hide). The address preview is a read-only text field (mono 12.5 `--strong`) that never
contains the password. The footer's left side is a **form status** line, 12/400 `--muted`
(`--success` or `--danger` when it reports an outcome), then Cancel (secondary) and
Connect (primary). The two-pane artboard adds a Sidebar-style list of recent servers
(ListRow); the address-first artboard adds a row of **recent chips**, 24 px high
secondary buttons with a mono 12 address.

### Settings screen — `src/explorer/settings_panel.rs`, artboard `design/settings/01-docked-panel-live-window.html`

Implemented from artboard `01`, the docked panel; artboard `02` (a centred Modal with a 196 px
section list and an in-modal preview strip) is the alternative that was not adopted and
nothing of it is built. Composed from documented components, with no value of its own except the
Slider below. It edits the app-wide Fileflux type scale (`core::type_scale`): Global scale
85–120 %, then Rows 11–18, Section headers 10–16, Secondary text 10–16 and Data / mono 10–16
(the clamps of `TypeScale::sanitized`; the artboard drew 85–130, 12–18, 10–16, 11–16 and 11–16),
and restyles the real window live.

- **Entry:** a gear **icon button** (30×30 ghost, 16 px icon, `Settings (Ctrl+,)`) in the
  Sidebar header, right of the hamburger. While Settings is open it is selected (`Button::selected`);
  keyboard focus stays the ring. Ctrl+, toggles the panel from anywhere in the shell.
- **Container (`settings-panel`):** a non-modal card, `--panel` fill, 1 px `--line-2`, cut 12 (a
  `Chamfer`), 430 px wide, docked at the right edge (16 px from the right, 64 px from the top,
  54 px from the bottom), drawn above the window and occluding only itself; the window behind
  stays live. A 48 px **section rail** (`settings-section-list`) at the left holds one
  `settings-section-item`, Appearance: a wash and a 2 px `--tint` edge, `--tint` icon.
- **No fake sections:** v1 lists only Appearance; the rail shows nothing disabled or invented.
- **Fixed-size chrome:** the panel uses literal px (13/18 labels, 12/16 captions, mono 12.5
  values) and never follows the scale being edited, so it does not move under the pointer while
  a slider is dragged. It is the only text in the app that stays out of the type scale.
- **Header and footer:** a 46 px header (14/700 `--strong` title, `/ Appearance` in `--muted`, an
  `Esc` Keycap, a ghost close icon button) and a footer with a **save status**
  (`settings-save-status`, 12/400 `--muted` with a `--success` check, "Saved automatically") and the
  one primary Button, Close. There is no Cancel: changes apply live and are saved by the normal
  debounced preferences save, Esc or Close keeps them, and the resets undo them.
- **Slider (`settings-slider`, `src/explorer/slider.rs`; Bolt has none):** a row of label (13/600
  `--strong`), the size actually drawn when the global scale is not 100 % (mono 12 `--muted`,
  `→ 15.4 px`), the value (mono 12.5 `--strong`) and a 24×24 ghost reset icon button
  (`settings-slider-reset`, hidden at the default). Under it the control: a 4 px **track** in
  `--line-2`, a **filled part** in `--tint` up to the value and the **Chamfer thumb**, 10×18 in
  `--strong` with the top-left and bottom-right corners cut 3 px (rule 1); focus is a ring in
  `--tint` around the control (1 px, 3 px away). Beneath, a 12/400 `--muted` hint left and the
  default and Bolt's value in mono 12 right. Mouse: press the track or drag the thumb (the drag
  follows the pointer outside the track); keyboard: arrows one step (0.5 px, 5 % for the global
  scale), PageUp and PageDown a page (1 px, 10 %), Home and End the ends. The artboard's other
  thumb styles (thin bar, thumbless track) were compared and not adopted.
- **Actions:** Reset to defaults is a secondary Button (dimmed at the defaults); "Use Bolt's
  original sizes" is a ghost Button (dimmed at Bolt's sizes), with `13 / 11 / 12 / 12` in mono
  beside it. A `settings-note` (12/400 `--muted`) says how changes are kept and undone.

Departures of the implementation from the artboard: the ranges follow the clamps of the scale,
as above; the focus ring is 1 px; the "Use Bolt's original sizes" button has no underline;
and the preview strip exists only in artboard `02`.

### Menu (app usage) — `src/explorer/menu_tree.rs`

Bolt's menu: `--raised`, cut 12, 1 px `--line-2`, 8 px vertical padding, 6 px row inset,
30 px rows, 14 % tint highlight, 13 px labels, mono 10.5 shortcut hints right-aligned,
section headings 11 px uppercase `--muted`, 1 px separators. Disabled rows at 45 %.

## Rules

1. Corners are square. Only the documented cuts exist, only top-left and bottom-right.
   The border of a menu or a dropdown list follows its cuts (Bolt's `floating_frame`).
2. Selection is the wash plus a 2 px tint edge. Never a filled row, never a border on
   all four sides.
3. Hover and keyboard focus are different: hover changes a fill, focus draws the 1.5 px
   tint ring (or the segmented control's 2 px underline).
4. One filled accent control per view. Danger buttons are the exception Bolt defines:
   a soft `--danger` fill at 14 % with `--danger` text, never a solid red block.
5. Data that must align (sizes, dates, counts, paths) is JetBrains Mono; prose is
   Archivo.
6. Uppercase Archivo Expanded is Bolt's `Text::Label` role; Bolt uses it for menu section
   headings. The app draws it itself in one place, the treemap column header. Every
   section label is the Section label pattern — 11 px / 400, sentence case, `--muted` —
   except the sidebar's section headers, the one exception: uppercase Archivo 600 (not
   Expanded) at the header size, 0.08em tracking, `--muted` (Sidebar pattern).
7. Icons are the bundled lucide set: 24 viewBox, stroke 2, `currentColor`, sized per
   component (13–16 px in controls, 14–15 px in rows).
8. Density is the library's: 28 px rows, 30 px controls, 8 px gaps. A screen that needs
   more room adds columns or collapses to two toolbar rows; it never invents a row
   height.
9. A table is Bolt's `Grid` (40 px header, 31 px rows) or `ListRow`s; there is no table
   widget. The explorer's `DataTable` borrows the grid header metrics.
10. Numbers never sit on a bar or an icon: a bar has its own column, the number its own
    right-aligned column.
11. A surface that is not an island still has a hairline and a documented cut; a card and
    a menu are never a bare fill. The one exception is a treemap tile, which is a flat
    quad of its kind fill separated by 1 px of `--background` (Treemap pattern).

## Not in Bolt

These are Fileflux compositions, specified above as patterns so they are not invented
per screen: the **treemap** and the **Rings sunburst** (Bolt's `chart/` draws line and
column charts only, no radial chart), the **breadcrumb bar** (no Bolt component; the
app builds it from a 30 px field shell and 13 px segments), the **resizable sidebar and
details panel** (Bolt's `Splitter` is the gutter inside a split; the app keeps the pane
width itself), and the **permissions matrix** (three classes × three choices of 74×22
option cells). Everything else on a screen is a listed component.

## Artboard component names

Every `data-component` value used by `design/refined-usage/01-08` and
`design/connect-server/01-03`, and the entry it instantiates. A name absent from this table does not belong in an artboard.

| `data-component` | Entry in this file |
|---|---|
| `breadcrumb` | Explorer toolbar (app pattern): breadcrumb bar |
| `breadcrumb-separator` | Explorer toolbar (app pattern): breadcrumb chevron |
| `button-danger` | Button (component): danger variant |
| `button-ghost` | Button (component): ghost variant |
| `button-primary` | Button (component): primary variant |
| `button-secondary` | Button (component): secondary variant |
| `chart-legend` | Ranked list and Rings chart (app pattern): legend |
| `checkbox-off` | Checkbox (component): unchecked |
| `checkbox-on` | Checkbox (component): checked |
| `cleanup-chevron` | Cleanup table: group disclosure chevron (the Ranked list's row chevron) |
| `cleanup-group` | Cleanup table: group row |
| `cleanup-header` | Cleanup table: header row |
| `cleanup-progress` | Cleanup table: progress line while measuring |
| `cleanup-row` | Cleanup table: folder row |
| `cleanup-table` | Cleanup table (app pattern) |
| `details-hint` | Details panel: empty-selection hint |
| `details-panel` | Details panel (app pattern) |
| `details-preview` | Details panel: preview box |
| `details-subtitle` | Details panel: subtitle |
| `details-title` | Details panel: title |
| `device-meter` | Sidebar (app pattern): device row bar |
| `device-row` | Sidebar (app pattern): device row |
| `fact-row` | Details panel: fact row / Grid (definition list) |
| `favorites-empty` | Sidebar (app pattern): Favorites empty state |
| `field-label` | Connect to Server dialog (app pattern): field label above a text field |
| `finding-row` | Findings panel: finding row |
| `findings-list` | Findings panel: Worth a look list |
| `findings-panel` | Findings panel (app pattern) |
| `form-group` | Connect to Server dialog (app pattern): group of fields under a section label |
| `form-status` | Connect to Server dialog (app pattern): status line (footer and address status) |
| `group-checkbox-mixed` | GroupCheckbox (derived): some folders of the group marked |
| `group-checkbox-off` | GroupCheckbox (derived): unchecked |
| `group-checkbox-on` | GroupCheckbox (derived): checked |
| `icon-button` | Button (component) — icon-only, ghost/secondary |
| `island` | Island (component) — the desktop pane |
| `keycap` | Keycap (component) / Kbd |
| `kind-swatch` | Treemap (derived pattern): the 8 px swatch of the legend and the Selection block |
| `list` | Explorer entries: grid and compact (app pattern) |
| `list-row` | ListRow (component) / Explorer entries: compact row |
| `menu` | Menu (component): protocol list popup |
| `menu-item` | Menu (component): row |
| `meter` | Findings panel: the marked block's `Progress` meter |
| `modal` | Modal (component) |
| `modal-body` | Modal (component): body |
| `modal-footer` | Modal (component): footer |
| `modal-header` | Modal (component): header |
| `nav-row` | ListRow + Sidebar nav row |
| `panel-block` | Findings panel: block |
| `panel-marked-block` | Findings panel: marked block and meter |
| `panel-section-label` | Section label (app pattern) |
| `permission-cell` | Details panel: permission choice cell / Allow executing |
| `permission-grid` | Details panel: permissions matrix header |
| `permission-row` | Details panel: permission class row |
| `permissions-heading` | Details panel: permissions editor heading |
| `recent-chips` | Connect to Server dialog (app pattern): recent servers as chips |
| `review-row` | Review dialog (app pattern): marked-folder row |
| `ring-chart` | Ranked list and Rings chart (app pattern) |
| `ring-chart-panel` | Ranked list and Rings chart (app pattern): chart column |
| `scrim` | Modal (component): overlay |
| `search-field` | Text field and search field (component) |
| `section-count` | Sidebar (app pattern): item count of a collapsed section header |
| `segment` | SegmentedControl (component): one segment |
| `segmented-control` | SegmentedControl (component) |
| `select-trigger` | Select trigger (component) |
| `settings-live-preview` | Settings screen alternative `02` (not adopted): live preview strip |
| `settings-note` | Settings screen (app pattern): how changes are kept and undone |
| `settings-panel` | Settings screen (app pattern): docked non-modal panel |
| `settings-save-status` | Settings screen (app pattern): save status in the footer |
| `settings-section-item` | Settings screen (app pattern): section list item |
| `settings-section-list` | Settings screen (app pattern): section list or rail |
| `settings-slider` | Settings screen (app pattern): one text-size slider |
| `settings-slider-reset` | Settings screen (app pattern): per-slider reset icon button |
| `server-card` | Sidebar (app pattern): saved server as a card |
| `server-row` | Sidebar alternative `02` (not adopted): saved server as a flat nav row |
| `server-status-dot` | Sidebar (app pattern): connected / not connected dot |
| `share-bar` | Ranked list and Rings chart (app pattern): share bar |
| `sidebar` | Sidebar (app pattern) |
| `sidebar-header` | Sidebar (app pattern): header row with the hamburger and the Settings gear |
| `sidebar-section` | Sidebar (app pattern): collapsible section |
| `sidebar-section-add` | Sidebar (app pattern): the + button of the Network header |
| `sidebar-section-header` | Sidebar (app pattern): uppercase section header button with chevron |
| `sidebar-section-header-row` | Sidebar (app pattern): the header row holding the header button and the + button |
| `sidebar-section-label` | Section label (app pattern): the sidebar's 24/8 margins and 16 px inset |
| `status-bar` | Status bar (app pattern) |
| `status-chip` | StatusChip (component) |
| `subbar` | Explorer subbar (app pattern) |
| `table` | Table (details list) (app pattern) / Grid (component) |
| `table-header` | Table (details list): header row |
| `table-row` | Table (details list): row |
| `text-field` | Text field and search field (component) |
| `text-field-input` | Text field and search field (component): the editable value inside the field |
| `toolbar` | Explorer toolbar (app pattern) |
| `treemap` | Treemap (derived pattern) |
| `treemap-column` | Treemap (derived pattern): map column |
| `treemap-header` | Treemap (derived pattern): header row |
| `treemap-label` | Treemap (derived pattern): chained label |
| `treemap-legend` | Treemap (derived pattern): legend row |
| `treemap-progress` | Treemap (derived pattern): progress line while measuring |
| `treemap-selection-edge` | Treemap (derived pattern): selection edge |
| `treemap-selection-wash` | Treemap (derived pattern): selection wash |
| `treemap-tile` | Treemap (derived pattern): tile |
| `treemap-tile-band` | Treemap (derived pattern): top-level name band |
| `treemap-tile-hatch` | Treemap (derived pattern): reclaimable hatch |
| `treemap-tile-others` | Treemap (derived pattern): Others tile |
| `treemap-tile-strip` | Treemap (derived pattern): top-level kind strip |
| `type-scale-panel` | Sidebar (app pattern): artboard-only type-scale tuning panel, never app UI |
| `type-scale-slider` | Sidebar (app pattern): one slider of the type-scale panel, artboard-only |
| `unmount-button` | Sidebar (app pattern): unmount action of a connected server |
| `unmounted-group` | Sidebar (app pattern): collapsible Unmounted group inside Devices |
| `unmounted-row` | Sidebar (app pattern): unmounted device row |
| `unmounted-toggle` | Sidebar (app pattern): Unmounted group disclosure row |
| `usage-status` | Disk usage subbar and footer (app pattern) |
| `usage-subbar` | Disk usage subbar (app pattern) |
| `warning-line` | Findings panel: estimate warning |
| `window-shell` | Window shell (app pattern) |
