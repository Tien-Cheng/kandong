---
name: Kandong site
description: A Chinese sentence as a metro line. Applies to site/, not the app.
colors:
  sign-blue: "#2160c8"
  exit-yellow: "#ffd21f"
  band-black: "#14181d"
  ground: "#eef2f3"
  ground-dark: "#1b2127"
  tunnel: "#15171c"
  tone-1: "#c42a26"
  tone-2: "#1a6f32"
  tone-3: "#2160c8"
  tone-4: "#7c39b9"
  tone-neutral: "#5f6468"
typography:
  signs: { fontFamily: "Overpass", fontWeight: 800 }
  body: { fontFamily: "Overpass", fontSize: "19px", fontWeight: 500 }
  chinese: { fontFamily: "LXGW WenKai Lite" }
rounded: { sign: "10px", plate: "8px" }
---

# Design: Kandong site

Metro wayfinding. A sentence is a line, each character is a stop, and its sound is the stop's name.

## Rules

- **Yellow means go, or you are here.** Only the Download plate, the train, shortcut keys and the "try it" band are yellow.
- **The black plate is a side trip**, such as Star on GitHub. It never competes with Download. Its outlined form (`.plate.quiet`) is for a second side trip beside it, such as Buy me a coffee.
- **Blue fields are station signs.** Use them for the page's main message and the first-launch notice.
- **Tone colours only mark tones**, always with the tone mark. On light ground they are slightly darker than the app's so small pinyin stays readable. On black they use the app's dark-mode values.
- **A capsule-shaped stop is an interchange:** the same character with another sound in this sentence (还 hái, huán).
- **The vertical line is for order or a journey**, such as the install steps. Number stops only when the order matters.
- **Black boards show information; the tunnel shows the app.** Its colour matches the screenshot's background, so the picture has no edge.
- **One motion:** the line arrives, then the train moves when a word is chosen. Reduce Motion turns both off.
- macOS windows are drawn from scratch in the page's own colours, never captured.

## Layout

Content is 1312px at most, set by `--edge`. The first view fits Download on a 680px-tall laptop screen. Below 760px the sentence breaks at its punctuation, one line per clause.

## Changing it

After adding Chinese text or changing the pictures in `docs/images`, run `scripts/make-site-assets.sh`. The font holds only the characters the pages use.
