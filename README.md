<img src="assets/icon.png" width="128" alt="Kandong icon: 懂 with a blue third-tone mark">

# Kandong 看懂

Read the Chinese that's already on your screen. Highlight it in any Mac app, or snap a region of the screen, and Kandong shows how it's read, what each word means and what it says, without leaving the app you're in.

<img src="docs/images/hero.png" width="720" alt="A chat with 上次的钱我还没还你，今晚我请你吃火锅，行吗？ highlighted, and Kandong’s panel below it with tone-coloured pinyin, the translation “I still haven’t paid you back for last time. How about I treat you to hot pot tonight?” and two new words">

**[Install](#install)** · [Website](https://kandong.tiencheng.dev) · [Use](#use) · [AI backends](docs/backends.md) · [Build from source](#build-from-source) · [Buy me a coffee](https://buymeacoffee.com/tiencheng)

## Install

Needs macOS 26 or later. New to this? [The install page](https://kandong.tiencheng.dev/install/) has a picture of each step.

1. **Download** [Kandong.dmg](https://github.com/Tien-Cheng/kandong/releases/latest/download/Kandong.dmg). Open it and move **Kandong** to **Applications**.
2. **Open Kandong.** macOS blocks it the first time and says "Kandong.app" Not Opened. Click **Done**, not **Move to Trash** (or **Move to Bin**).
3. **Allow it.** Go to **System Settings → Privacy & Security**, scroll down to **Security**, and click **Open Anyway** next to Kandong. Click **Open Anyway** again in the message that follows, and enter your password if asked.
4. **Grant Accessibility** when Kandong asks, so it can read the text you highlight. It asks for **Screen Recording** when you first capture a region.

<img src="docs/images/first-launch.svg" width="880" alt="Step 2: in the “Kandong.app” Not Opened message, click Done, not Move to Trash. Step 3: in System Settings, Privacy &amp; Security, click Open Anyway.">

**Why the warning?** Apple only vouches for apps from developers who pay for its yearly programme, and Kandong is a free project that doesn't. The code is all here, and you can [build it yourself](#build-from-source). You only do this once; updates open normally.

**No Open Anyway button?** It only appears for about an hour after macOS blocks the app. Open Kandong again, click **Done**, and go back to Privacy & Security.

Translation works out of the box with Apple Intelligence: turn it on in **System Settings → Apple Intelligence & Siri**, or [use another AI](docs/backends.md).

### Homebrew

```sh
brew install --cask tien-cheng/tap/kandong
```

macOS blocks the first launch here too, so follow steps 2 to 4.

### Linux

For Ubuntu and other desktops with GTK 4, built from source: see [docs/linux.md](docs/linux.md).

## What you get

- **Reading**: the text with tone-coloured pinyin above each character (instant, offline)
- **Words**: each word with pinyin, gloss and HSK level; ★ to save it to your Vocabulary
- **Translation**: natural English for the selection. AI backends use your Terms and Context
- **Explain**: on-demand grammar and usage notes
- **English → Chinese**: highlight English instead and it shows how to say it in Chinese

| Click a word | Explain | English → Chinese |
|---|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/word-dark.png"><img src="docs/images/word-light.png" width="280" alt="The word 还 selected, with a card showing its reading hái, HSK 1, its meaning and a Save button"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/explain-dark.png"><img src="docs/images/explain-light.png" width="280" alt="An explanation of 还没还, 请 and 行吗 below the translation"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/reverse-dark.png"><img src="docs/images/reverse-light.png" width="280" alt="An English message with its Chinese version, 行！我七点前到，别点太辣的。"></picture> |

It also reads images: capture a screen region or copy a picture. On macOS 26, that uses on-device OCR rather than the model.

## Use

| Shortcut | Action |
|---|---|
| tap right ⌘ | Look up the selection (tap key can be changed in Settings — right ⌥ / ⌃ or off) |
| ⌃⌥L | Look up the selection |
| ⌃⌥S | Capture a screen region |
| ⌃⌥V | Look up the clipboard (image or text) |
| add ⇧ | …using the Local backend instead (e.g. for private messages) |

All shortcuts can be changed in Settings. Tap again while the panel is open to close it, or, for text that mixes Chinese and English, to say it all in Chinese instead (the 中 → EN button in the panel's header does the same).

Most backends show text longer than a paragraph in passages, each with its translation beneath it. Apple Translate shows one translation for the whole selection.

In the panel, click a word (or use ← →) to see what it means and save it to your Vocabulary:

| Key | In the panel |
|---|---|
| ← → | Previous / next word |
| ↑ ↓ | Previous / next passage (long text) |
| Space | Say the word (or the whole text) |
| S | Save the word to Vocabulary |
| E | Explain |
| R | Say it the other way (mixed Chinese and English) |
| P | Pin: keep the panel open when clicking elsewhere |
| ⇧⌘C | Copy the Translation (or the Chinese) |
| Esc | Let go of the word, then close |

Lookups can also be scripted: `open "kandong://lookup?text=你好"`, `kandong://clipboard`, `kandong://selection`, `kandong://capture`, each optionally with `&local=1`.

## Open at login

Kandong's shortcuts only work while it's open. The Result panel asks once whether to open it when you log in; change it any time with **Open Kandong at login** in **Settings → General** (off until you turn it on). This needs Kandong to be in Applications. It also appears in **System Settings → General → Login Items**, and if you turn it off there, turn it back on there.

## Updates

From 0.4.0, Kandong updates itself. It checks GitHub for a new version once a day, downloads it in the background and installs it when Kandong quits; **Restart to Update** in the menu bar installs it straight away, and **Check for Updates…** checks now. Both can be turned off in **Settings → Updates**. Nothing about your Mac is sent. Updates don't need **Open Anyway** again. Homebrew installs update the same way (the cask is marked `auto_updates`).

## Feedback

**Send Feedback…** in the menu bar reports a problem or suggests something; no GitHub account needed. To report a wrong reading or translation, click the Backend's name in the panel and choose **Report a Problem…**, which can include that Lookup if you tick the box. If Kandong quits unexpectedly, its menu offers to send a crash report the next time it's open.

Nothing is sent until you click **Send**, and the window shows what goes with it: the Kandong and macOS versions, your Mac's model and the kind of Backend. Feedback goes to a private repo that only Kandong's developer can read.

## AI backends

Kandong uses **Apple Intelligence** by default, so there's nothing to sign in to and text stays on this Mac. You can use a ChatGPT Plus or Pro plan, Claude, a local model through LM Studio or Ollama, any OpenAI-compatible API, or a coding agent instead. Set them up in the **AI** section of the main window; [docs/backends.md](docs/backends.md) covers each one, including what leaves your Mac.

For **Apple Translate**, choose it in **AI** and download the Simplified Chinese and English language packs. It translates on this Mac. Kandong uses dictionary pinyin without AI corrections, and Apple Translate skips your Terms and Context.

## Workspace: Context, Terms, Vocabulary

Plain files in `~/.config/kandong/` (the folder can be changed in Settings). Edits — yours or your agents' — apply to the next lookup:

- `context.md`: who you are and what you read. Kandong includes it in AI prompts when space allows.
- `terms.csv` (`chinese,english,note`): fixed translations for names, slang and set phrases.
- `vocabulary.csv`: saved words with the sentence they came from. Anki can import it directly.
- `dictionaries/`: add-on dictionaries in CC-CEDICT format (`简体 简体 [pin1 yin1] /meaning/`), whose words are read as words and passed to the AI as a glossary. **Settings → Dictionaries → Technical terms** downloads the [CSET-ETO Chinese Technical Glossary](https://glossary.eto.tech) (about 15,000 AI, chip and science terms; CC BY-NC 4.0, so non-commercial use only) and converts it here. Add your own files too.

History, repeat-sighting counts and backend answers are kept in `~/Library/Application Support/Kandong/history.sqlite` (90 days by default). An AI lookup can reuse an earlier answer for the same request and model. **Regenerate**, in the menu on the Backend's name in the panel or beside an Explanation, asks again. Apple Translate makes a fresh request for each lookup. Open an entry from History to see its saved translation. Deleting a History entry deletes its answers too.

## Build from source

Needs the Xcode Command Line Tools (full Xcode isn't required).

```sh
scripts/make-signing-identity.sh   # once: stable self-signed identity, so permissions survive rebuilds
scripts/build-app.sh --install     # downloads dictionary data, builds, installs to ~/Applications, launches
```

Tests: `swift test`. Backend eval (多音字, Translation fidelity, Reverse, Explain, latency): `KANDONG_LIVE=1 KANDONG_EVAL_BACKEND=apple swift test --filter KandongEval`; set `KANDONG_EVAL_BACKEND` to an LM Studio model to evaluate it, e.g. `KANDONG_EVAL_BACKEND='lmstudio:google/gemma-4-e4b'`. Releases are built by GitHub Actions; see [RELEASING.md](RELEASING.md).

See [GLOSSARY.md](GLOSSARY.md) for the vocabulary used in the code and [docs/adr](docs/adr) for the main decisions. `scripts/make-screenshots.sh` regenerates the pictures of the panel; the first one is a real Lookup on `docs/images/hero-page.html`.

### Windows (in development)

A Windows 11 version is being built in `windows/`, on a Rust Core in `core/` ([why](docs/adr/0013-windows-companion-on-a-shared-rust-core.md)). There's no release yet. With [Rust](https://rustup.rs) installed:

```powershell
cargo xtask fetch-data
cargo run --release -p kandong-windows
```

## Data

Dictionary: [CC-CEDICT](https://www.mdbg.net/chinese/dictionary?page=cc-cedict) (CC BY-SA 4.0). HSK 3.0 levels: [complete-hsk-vocabulary](https://github.com/drkameleon/complete-hsk-vocabulary) (MIT). Both are downloaded by `scripts/fetch-data.sh` and not committed. The Reading is set in [LXGW WenKai Lite](https://github.com/lxgw/LxgwWenKai-Lite) (SIL OFL 1.1), downloaded by the same script and bundled in the app; the icon's 懂 is outlined from [LXGW WenKai](https://github.com/lxgw/LxgwWenKai).

On Linux, Offline Translate is [fxtranslate](https://crates.io/crates/fxtranslate) with [Firefox's translation models](https://github.com/mozilla/translations) (both MPL 2.0), which are downloaded only if the user asks.

The Windows and Linux apps and their Core split text with [jieba-rs](https://github.com/messense/jieba-rs) (MIT), and count each character's usual reading from the CPP dataset in [g2pM](https://github.com/kakaobrain/g2pM) (Apache 2.0).

## License

Code: [MIT](LICENSE). The dictionary data and the font keep their own licenses above; a built `Kandong.app` bundles them, so keep those notices if you redistribute the app.
