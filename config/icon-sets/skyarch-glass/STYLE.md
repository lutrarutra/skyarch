# skyarch app icons: the Glass style

One colour tile per app, one white glass symbol lying on it. Made for 18 px (the bar) to 128 px, from one SVG per app
and theme. The examples are the SVGs in `dark/` and `light/` beside this file: read two or three before drawing.

## Grid

- `viewBox="0 0 128 128"`, width and height 128. Middle: 64, 64.
- Tile: `<rect x="4" y="4" width="120" height="120" rx="28">`. Always this one.
- Symbol, by its outer shape (front and back together): round 74-76 across; wide 78 x 58-66; tall 58-64 x 74-76.
  Nothing outside 20-104, but for a tip that sticks out (to 108 at most).
- Corners of glass plates: 10-13. Small shapes inside: 4.5-6. No sharp corners, but for a cut in a round shape.
- 1 px at 18 px is 7 units. So: ink lines 7-10 wide, gaps at least 5 (better 7), ink shapes at least 12 x 12.

## Layers, from the bottom

1. **Tile**: a gradient from top to bottom, the app's two colours.
2. **Rim**: `<rect x="4.75" y="4.75" width="118.5" height="118.5" rx="27.25">`, no fill, white 1.5 wide,
   opacity 0.3 (light), 0.26 (dark).
3. **Back layer** (none or one): plain white, no line. Opacity 0.54 (light), 0.46 (dark) where it shows beside the
   glass; 0.3 (light), 0.24 (dark) where the glass lies wholly on it, as the disc under the play triangle.
4. **Shadow**: the front shape twice, moved down by 3 and by 6, in the ink colour, opacity 0.16. Never blurred.
5. **Glass** (always): white from top to bottom, opacity 1 to 0.88 (light), 1 to 0.84 (dark), with a white line 1.5 wide.
6. **Ink** (if the symbol needs it): the app's darkest colour, flat and solid; the same in both themes. Two to six shapes.

Light comes straight from above: lighter at the top, shadow below. Nothing is tilted or in perspective, but a pencil
or the like may lie at 45 degrees.

## Dark and light

The same drawing. Only the tile's two colours and the opacities above change: light has brighter tiles, dark has a
top a little calmer and a bottom much deeper, so that it glows rather than shines.

## Colours

| App | light, top / bottom | dark, top / bottom | ink |
|---|---|---|---|
| Settings | `#8494ad` `#56657d` | `#66758c` `#2b3543` | `#1e293b` |
| Firefox | `#7476f2` `#4338ca` | `#6163ee` `#2b2585` | `#2e2a80` |
| Terminal | `#63636e` `#3a3a43` | `#50505b` `#222228` | `#18181b` |
| Files | `#4a92f8` `#1d5fe0` | `#3b82f6` `#173a94` | `#1e3a8a` |
| Image Viewer | `#1fb9a6` `#0b7d73` | `#14a898` `#0a4a47` | `#0f4a46` |
| Text Editor | `#f2b61d` `#cf8a04` | `#e0a010` `#8a5a06` | `#6b3f0c` |
| Calculator | `#f0702a` `#c2410c` | `#e8621a` `#7a2a0e` | `#7c2d12` |
| Resources | `#35c065` `#15803d` | `#25b457` `#0f4a28` | `#14532d` |
| Disk Usage | `#ae6cf5` `#7e22ce` | `#a04bf0` `#4a1580` | `#581c87` |
| Disks | `#1fb0d4` `#0e7490` | `#12a3c4` `#0d4459` | `#134556` |
| Celluloid (video) | `#f4566f` `#be123c` | `#ee3a5c` `#7a0f2f` | `#881337` |

Tried with other apps, and free for the shipped set:

| Colour | light, top / bottom | dark, top / bottom | ink |
|---|---|---|---|
| brown (mail) | `#b98d66` `#82593a` | `#a87c55` `#4d3220` | `#4a2f1d` |
| lime (calendar) | `#8fb82a` `#567a10` | `#82ab20` `#33490b` | `#364d0e` |
| pink (music) | `#ee5cb0` `#b81d78` | `#e045a0` `#700f49` | `#7a124f` |

An app beyond these takes the free colour that fits it best; when all are taken, one from the table that no app of
the same kind has. For a new colour: white on the light tile's top needs a contrast of about 1.8 or more, on its bottom about 3 or more;
the ink on white 7 or more.

Teal, grey and pink look alike to people with red-green weakness, and so do orange, green, red, brown and lime, or
blue, indigo and violet. So colour never tells two apps apart alone: their outlines have to differ too.

## Do

- One idea: the thing the app works with (a folder, a page and a pencil), known by its outline alone.
- Fill the outline with glass; put details in ink on it.
- Look at it at 18, 32 and 128 px, dark and light, in a row with the others. It must not look bigger, heavier or paler.

## Don't

- No maker's logo, mascot or lookalike, also not in glass. No letters, numbers or words.
- No second bright colour, no black, no white tile, no other tile shape.
- No faint ink: if a detail needs to be paler, leave it out.
- No thin lines, no more than six ink shapes, no separate version for small sizes.

## SVG

Only `svg`, `defs`, `linearGradient`, `stop`, `g`, `rect`, `circle`, `ellipse` and `path`. Two gradients: `t` (tile)
and `g` (glass). No `use`, `style`, `filter`, `mask`, `clipPath`, `text`, `image`, scripts or references to anything
outside the file. Under 3 KB. File name: the `Icon=` of the app's .desktop file, in `dark/` and `light/`. `defs` stands first and names
each gradient that is used. `skyarch-icons` checks all of this and writes the file anew, with its own names for the gradients:
`cargo run -p skyarch-icons --example check FILE.svg` shows what comes out, or says what is wrong.
