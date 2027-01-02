# Kandong for Linux

A GTK 4 app on the same Rust Core as Kandong for Windows ([ADR 0013](adr/0013-windows-companion-on-a-shared-rust-core.md)). It is developed on Ubuntu 26.04 with GNOME on Wayland; other desktops should work but haven't been tried. It needs GTK 4.14, libadwaita 1.5 and Pango 1.56 or later.

## Install

```sh
sudo apt install g++ libgtk-4-dev libadwaita-1-dev tesseract-ocr tesseract-ocr-chi-sim libsecret-tools speech-dispatcher
# and Rust, from https://rustup.rs
scripts/install-linux.sh
```

This installs to `~/.local`. To make a package instead, which also brings in what it needs:

```sh
scripts/make-deb.sh
sudo apt install ./build/kandong_*.deb
```

Use one or the other: if both are there, each `kandong` command runs whichever comes first on your `PATH`.

## Use

Kandong stays in the top bar after it starts, so that Lookups are instant. (Plain GNOME shows no icons there without the [AppIndicator extension](https://extensions.gnome.org/extension/615/appindicator-support/); Ubuntu has it.) On GNOME it adds these shortcuts the first time, where nothing else uses them. Change them in Kandong's **Settings**.

| Shortcut | Command | Looks up |
|---|---|---|
| Ctrl+Alt+L | `kandong selection` | the highlighted text, without copying it |
| Ctrl+Alt+S | `kandong capture` | a region of the screen |
| Ctrl+Alt+V | `kandong clipboard` | copied text, or a copied picture |

With Shift as well, or `--local` after the command, the Lookup uses your Local Backend and stays on this computer. On other desktops, bind the commands in the desktop's own settings.

There is also `kandong lookup 你好`, `kandong://lookup?text=你好`, `kandong settings` (or `history`, `vocabulary`, `terms`, `ai`) and `kandong quit`.

## Grammar

<img src="images/linux-grammar.png" width="480" alt="A Lookup in Kandong for Linux, with the pattern 虽然…但是 opened and marked in the Reading">

Under the Translation, **Grammar** lists the patterns in the text, such as 虽然…但是, 把 or 还没. Click one to mark its words in the Reading and see why it is used there, with an example. A long text's are folded into one line.

There are about 240, in four levels. HSK 1–2 comes with Kandong; turn on HSK 3–4, 5–6 or 7–9 in **Settings → Grammar** and it is downloaded from GitHub (a few kilobytes), after which it works offline. Turn off a level you know to see only what is above it. While **Check for Updates Automatically** is on, new and corrected patterns are downloaded too.

They are found by rule on this computer, with no Backend, so they also work with Offline Translate. Rules can miss a pattern or, now and then, see one that isn't there; **Explain** asks an AI to go deeper. The patterns are in [`grammar/`](../grammar), which says how to write more.

## Translation

The Reading and Words need no setup and work offline. For Translation, Explanation and English → Chinese, choose a Backend in **AI**: a ChatGPT plan, Claude, a local model through LM Studio or Ollama, OpenRouter or any OpenAI-compatible API, a coding agent, or one of the two translators below. [backends.md](backends.md) covers each one and what it is sent. Apple Intelligence and Apple Translate are only on the Mac.

Two Backends, only on Linux, translate and do nothing else, as Apple Translate does on the Mac. They skip your Terms and Context, the pinyin stays the dictionary's, and **Explain** asks which other Backend to use.

- **Offline Translate** runs the models Firefox translates web pages with on this computer: free, private and without the internet, so it can be the Local Backend. Open it in **AI** and click **Download** (79 MB, 106 MB once unpacked; the files come from Mozilla's public store and are checked before they are used). Everyday and news text reads well; slang and work jargon often don't. It needs a processor with AVX2, which nearly all since 2015 have.
- **Google Translate** uses Google's Cloud Translation API and your own key: **AI → Add… → Google Translate**. In Google Cloud, turn on billing and the Cloud Translation API, then create an API key. The first 500,000 characters a month were free in January 2027, and each Lookup counts, even of the same text ([pricing](https://cloud.google.com/translate/pricing)). Text is sent to Google.

Ollama also lists models that run on its own servers (`…:cloud`, `…-cloud`). Kandong treats those as online: they can't be the Local Backend.

## Where things are

- `~/.config/kandong/`: your settings and, unless you choose another folder, the Workspace: `context.md`, `terms.csv`, `vocabulary.csv` and `dictionaries/`, as on the Mac.
- `~/.local/share/kandong/history.sqlite`: History and the answers that can be reused.
- `~/.local/share/kandong/grammar/`: the Grammar patterns that were downloaded.
- `~/.local/share/kandong/offline/`: Offline Translate's files.
- The keyring: API keys and sign-ins.

## Not the same as on the Mac

- The panel opens where the desktop puts it, as Wayland doesn't let an app place its own window beside the selection.
- Tapping a single modifier key can't start a Lookup, as Wayland doesn't let an app watch the keyboard.
- Updates are announced in the top bar's menu and in Settings, with a link, rather than installed.
- Feedback opens a new issue on GitHub for you to finish and send.

## Develop

```sh
scripts/fetch-data.sh
cargo test -p kandong-core -p kandong-linux
cargo run -p kandong-linux -- lookup 你好
```

`linux/tests/desktop/run.sh SCENARIO.py` drives a debug build in a headless GNOME session of its own, with a stand-in AI and keyring, and saves screenshots in `build/desktop`. `translators.py` also tries Offline Translate if its downloaded files are in `build/models`. To release, raise the version in `linux/Cargo.toml` and attach the package to a GitHub release tagged `linux-v` and that version.
