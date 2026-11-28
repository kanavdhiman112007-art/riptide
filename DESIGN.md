# Design

Riptide launcher (egui, `apps/victory-launcher`). Windows 11 native structure, one bold accent. See PRODUCT.md for who it is for.

## Visual theme

Scene: a player at a dim gaming desk at night, launcher on a big monitor minutes before the game takes the whole screen. Dark, neutral (chroma 0) surfaces in Windows 11 dark-mode layers; a single chartreuse accent carries Play and selection. No gradients, glows, shadows, blur or decorative art. Boldness comes from type size and the one solid Play button.

Color strategy: Restrained. Accent at most 10% of any screen.

## Color (OKLCH, sRGB used in code)

| Role | OKLCH | sRGB | Use |
|---|---|---|---|
| rail | 0.165 0 0 | 14 14 14 | navigation pane |
| canvas | 0.205 0 0 | 23 23 23 | content background |
| card | 0.255 0 0 | 35 35 35 | settings cards, inputs |
| card-hover | 0.29 0 0 | 43 43 43 | hover fill, standard buttons |
| stroke | 0.31 0 0 | 48 48 48 | 1px card and control borders |
| text | 0.97 0 0 | 245 245 245 | primary text (16.4:1 on canvas) |
| text-2 | 0.80 0 0 | 190 190 190 | descriptions (8.5:1 on card) |
| accent | 0.88 0.20 120 | 200 233 40 | Play, selected items, on toggles, progress |
| accent-hover | 0.92 0.18 120 | 214 245 91 | |
| accent-press | 0.81 0.19 120 | 178 209 15 | |
| on-accent | 0.18 0.03 120 | 16 19 5 | text on accent (14:1) |
| selected | 0.30 0.035 120 | 43 48 28 | selected navigation item fill |
| success | 0.80 0.16 150 | 102 218 133 | |
| warning | 0.84 0.15 80 | 253 190 69 | |
| error | 0.72 0.17 25 | 253 115 109 | (5.9:1 on card) |

Status colour always comes with words or an icon, never alone.

## Typography

Segoe UI from the system (`segoeui.ttf`, `seguisb.ttf`, `segoeuib.ttf`), egui defaults if missing. One family, weights for hierarchy, ratio about 1.2.

| Token | Size | Weight | Use |
|---|---|---|---|
| display | 40 | bold | Overview headline |
| title | 28 | semibold | page titles |
| subtitle | 18 | semibold | run stage |
| body-strong | 14 | semibold | group titles, setting names |
| body | 14 | regular | text, controls |
| caption | 12 | regular | descriptions, metadata |

Group titles are sentence case, not uppercase eyebrows.

## Shape and spacing

4 px grid (4, 8, 12, 16, 24, 32). Radius: controls 4, cards 6. Settings cards stack with 4 px gaps; groups are 24 px apart. Content max width 880.

## Components

- Navigation item: 40 px, radius 4, 16 px line icon. Hover card-hover; selected fill `selected`, icon and label in accent. No side stripes.
- Settings card: card fill, 1 px stroke, radius 6, min height 64, 16 px padding; name (body-strong) and description (caption, text-2) left, control right. Clickable cards end in a chevron.
- Toggle: Windows 11 switch 40x20 with "On"/"Off" text to its left. Off: 1 px text-2 outline and thumb. On: accent fill, on-accent thumb.
- Selector: Windows SelectorBar-style segments for 2-4 short options; selected segment `selected` fill with accent text. Longer lists use ComboBox.
- Buttons: standard (card-hover fill, stroke, radius 4, 32 px). Accent (Play): solid accent, on-accent semibold text, radius 6; 200x56 on Overview, 120x36 in page headers. Disabled: card fill, text-2.
- Progress: 4 px track (stroke), accent fill.
- InfoBar: card fill, 1 px status-colored stroke, status dot plus message, dismiss button.

## Motion

150 ms state changes only (toggle thumb, hover fill). Nothing loops or pulses.

## Behaviour

Settings save automatically on change (as Windows Settings does); Play is always in the top-right of the page header.
