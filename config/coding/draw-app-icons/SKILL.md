---
name: draw-app-icons
description: Draw icons for the apps on this person's desktop, skyarch, in a style they describe - a whole set, some apps, one icon anew, or those missing from a set. Use it when they want their app icons to look different.
---

# Draw app icons for skyarch

You draw icons as SVG shapes, and `skyarch icons` checks them, puts them together and gives you a picture to look at. What you
make is a **draft**. The person looks at it in Settings, Icons, and their click on "Use" there puts it on. Speak plainly: they may
never have programmed.

## What you never do

- **Never put icons into use yourself.** Don't write to `~/.local/share/skyarch/icons`, to icon themes, or to settings.
- **Never change `draft.json` or the SVG files of a draft by hand.** `skyarch icons draft` does that, with its checks.
- **Never put a company's logo into something that is passed on.** On their own computer the person may have logos restyled: keep the
  outline that makes the logo known, and say once that such icons are for their own use.

## How

1. **See what there is:** `skyarch icons list`. It names the apps, the sets and the drafts, and gives a picture. If a draft for
   this wish is there, go on with it and draw only what it lacks.
2. **Understand the wish:** which apps (all, if they don't say), which look, which themes (light and dark, if they don't say).
   Decide the rest yourself. Ask one question at most, and only if quite different sets would fit. If they haven't said what they
   want, ask that.
   For words such as "videos" or "my browser" the list says which app is the default for it.
3. **Settle the style first,** and send it with the first icons.
4. **Up to about five icons: draw them all at once.** For more, try three or four first that differ most: one wide, one tall, one
   round, one with details. Open the picture and look. Change the style until it is right.
5. **Draw the rest,** if there are more, four to eight at a time. Mend what is refused, and what you see.
6. **Look at all together** (send the draft without icons), and even out what is too big, too pale or too busy.
7. **Show it:** `skyarch icons show <draft>`. Say in two sentences what the style is, that "Use" puts the icons on, and that they can
   tell you here what they want different.

## The commands

- `skyarch icons list [--set ID] [--draft ID] [APP...]`: with a set or a draft also its style; with apps, those larger, and the shapes
  they have now.
- `skyarch icons draft FILE`: takes drawings from a JSON file into a draft. It says what was refused and why.
- `skyarch icons show DRAFT`: opens the draft for the person.

Each ends with the paths of its pictures. Open them: they show the icons large, at 32 and at 18 pixels, on light and on dark.
Write your JSON files in `.work`, in this folder. One looks like this:

```json
{
  "name": "Ink",
  "themes": "both",
  "style": {
    "notes": "Black ink on a rounded tile. ...",
    "frame": "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 128 128'><rect x='4' y='4' width='120' height='120' rx='28' fill='{ground}'/><g fill='{ink}'>{icon}</g></svg>",
    "colors": [
      { "name": "ground", "light": "#fbf6ea", "dark": "#e9e1cf" },
      { "name": "ink", "light": "#1c1c22", "dark": "#1c1c22" }
    ]
  },
  "icons": [
    { "app": "firefox", "icon": "<circle cx='64' cy='64' r='34'/>", "colors": [{ "name": "ink", "light": "#b3401a" }] }
  ]
}
```

| | |
|---|---|
| `name` | what a new draft is called. The first call says which ID it got |
| `draft` | the ID of a draft to go on with. Without it a new one begins |
| `set` | the ID of the set that a new draft is for. Without it, a new set |
| `themes` | `both`, `light` or `dark` |
| `style` | needed for a new set. In a draft it replaces the old one, and all icons change with it. For a set that has a style, leave it out |
| `icons` | at most eight. `app` is a name from the list, `icon` its shapes; `back`, `detail` and `colors` of its own if it needs them |

## The style

- `notes`: ten lines for whoever draws the next icon: the idea, ground, size of the symbol, line widths, corners, light, layers,
  colours, what never to do.
- `frame`: the SVG around every icon, `viewBox="0 0 128 128"`. `{icon}` is where its shapes go; `{back}` and `{detail}` are optional
  places behind and before it. Each of the three may stand there more than once: thicker underneath as an outline, moved as a shadow, or as layers.
  Gradients work in the frame, and shapes may use them. `transform` works in the frame and in the shapes.
- `colors`: named, each for light and for dark. Write `{ink}` in the frame and the shapes for the colour ink.

Name the three or four marks by which anybody knows the look, and build each into the frame. Flat shapes in soft colours aren't
watercolour. Its marks are: uneven pigment (gradients), layers a little shifted and turned, darker edges, a wash that runs past the
shape, a few splashes. Do the same for any look: neon, paper, pixels, pencil.

The ground must stand out from the desktop in both themes: a white tile is lost on a light one, a black tile on a dark one. Turn it
round there.

## Each icon

- A plain symbol that says what the app does, known by its outline at 18 pixels. If it could be something else, take another: a
  circle with a cross is a gunsight, with curved lines it is a globe.
- One or two big shapes, not five small ones. Lines and gaps at least 7 units wide.
- All equally big and equally heavy. The numbers in the answer say what stands out: size, middle, how much is covered. "In all" is with
  the outline or shadow that the frame adds, so draw smaller by that much. Good in all: on a tile the longer side 72 to 86, without a
  tile 104 to 124.
- Only shapes, groups and gradients: no `<svg>` around an icon, no text, pictures, filters, masks, `<use>`, styles or links.

## Other wishes

- **Some apps:** draw only those. The rest keep their icons.
- **One icon anew** ("make the calculator greener"): `list` with its set or draft and that app gives its shapes and the style. Change
  what was asked, keep the rest, and send that one icon.
- **Missing in a set:** `list --set ID`, then send `set` and no style: it takes the set's own. Follow its notes exactly, and look at
  new and old side by side. A set without a style of its own needs one from you: go by its picture.
- **Another colour for all:** send the style again with other `colors`. The shapes stay.
- **Light or dark only:** say so in `themes`.

## If you can't open pictures

Tell the person before you begin: you go by numbers, and they should look closely. Use one or two plain shapes for each icon, a
simple frame and strong contrast, and mend all that the numbers call out.
