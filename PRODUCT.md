# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

(The website in `site/`. Kandong itself is a native macOS app with its own interface.)

## Stack

Static HTML and CSS with a little JavaScript, no framework or build step. Published from `site/` to GitHub Pages by GitHub Actions, at kandong.tiencheng.dev.

## Users

People learning Chinese who read English, on a Mac, who keep meeting Chinese they can't quite read: messages from friends, posts, articles, subtitles, screenshots. Many have never used GitHub or Homebrew. They arrive from a link someone sent them, often with no idea what the app does.

Secondary: developers and AI enthusiasts, who want to know about Backends and the source. The README serves them.

## Product Purpose

Kandong lets you read the Chinese that's already on your screen without leaving the app you're in. Highlight it, or snap a region, and a panel shows the Reading (tone-coloured pinyin above each character), the Words (meaning, HSK level), a Translation and, on request, an Explanation. Highlight English and it says it in Chinese.

The site succeeds when a learner understands that within seconds, downloads it, and gets past macOS's first-launch block without giving up.

## Positioning

It works on Chinese anywhere on a Mac, including inside images, in the place you met it. AI translation is a supporting detail, not the pitch.

## Operating Context

- Tap right ⌘ (or ⌃⌥L) on selected text; ⌃⌥S for a screen region; ⌃⌥V for the clipboard.
- The Reading and Words come from an offline dictionary at once; the Translation follows from the AI Backend.
- macOS blocks the first launch because Kandong isn't notarized. Steps: click Done (not Move to Trash, or Move to Bin), then System Settings → Privacy & Security → Open Anyway, and Open Anyway again. Then grant Accessibility.

## Capabilities and Constraints

- Free and open source (MIT). macOS 26 or later.
- Apple Intelligence by default, on this Mac. ChatGPT plans, Claude, local models and others are optional; what leaves the Mac depends on the Backend, so never claim that text always stays on the Mac.
- Download: https://github.com/Tien-Cheng/kandong/releases/latest/download/Kandong.dmg. Homebrew: `brew install --cask tien-cheng/tap/kandong`.
- Not notarized: say so plainly and explain why.
- Use the terms in GLOSSARY.md.
- Two pages: a landing page and `/install`. English only. No analytics or tracking.
- One prewritten sentence visitors can click through, word by word; no live AI.

## Brand Commitments

- Name: Kandong 看懂 ("to read and understand").
- The icon: 懂 with a blue third-tone mark.
- LXGW WenKai for Chinese, as in the app.
- The app's tone colours: 1 red, 2 green, 3 blue, 4 purple, neutral grey. They always mean tones.
- Light and dark, both designed.

## Evidence on Hand

- `docs/images/hero.png`: a real Lookup over a sample chat.
- `docs/images/{lookup,word,explain,reverse}-{light,dark}.png`: the panel, rendered from the app's own views with sample text.
- `docs/images/first-launch.svg`: the first-launch steps, illustrated.
- The sample sentence: 上次的钱我还没还你，今晚我请你吃火锅，行吗？ (还 is hái, then huán).
- No testimonials, user numbers, press or awards. Don't invent any.

## Product Principles

- Show the reading happening; don't describe it.
- Meet the visitor where they are: no GitHub or Terminal knowledge assumed.
- Be honest about the first-launch warning before it surprises them.
- Never promise fluency, and no streaks or gamification.
- No "AI-powered" pitch, and no red-and-gold, dragon or lantern clichés.

## Accessibility & Inclusion

WCAG 2.2 AA. Tone is never shown by colour alone: the tone marks carry it. Chinese is marked up as `zh-Hans`, and its pinyin is available to screen readers. Motion respects Reduce Motion, and everything works from the keyboard.
