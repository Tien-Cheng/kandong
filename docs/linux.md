# Kandong for Linux

A GTK 4 app on the same Rust Core as Kandong for Windows ([ADR 0013](adr/0013-windows-companion-on-a-shared-rust-core.md)). It is developed on Ubuntu 26.04 with GNOME on Wayland; other desktops should work but haven't been tried. It needs GTK 4.14, libadwaita 1.5 and Pango 1.56 or later.

## Install

```sh
sudo apt install libgtk-4-dev libadwaita-1-dev tesseract-ocr tesseract-ocr-chi-sim libsecret-tools speech-dispatcher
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

## Translation

The Reading and Words need no setup and work offline. For Translation, Explanation and English → Chinese, choose a Backend in **AI**: a ChatGPT plan, Claude, a local model through LM Studio or Ollama, OpenRouter or any OpenAI-compatible API, or a coding agent. [backends.md](backends.md) covers each one and what it is sent. Apple Intelligence and Apple Translate are only on the Mac.

Ollama also lists models that run on its own servers (`…:cloud`, `…-cloud`). Kandong treats those as online: they can't be the Local Backend.

## Where things are

- `~/.config/kandong/`: your settings and, unless you choose another folder, the Workspace: `context.md`, `terms.csv`, `vocabulary.csv` and `dictionaries/`, as on the Mac.
- `~/.local/share/kandong/history.sqlite`: History and the answers that can be reused.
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

`linux/tests/desktop/run.sh SCENARIO.py` drives a debug build in a headless GNOME session of its own, with a stand-in AI and keyring, and saves screenshots in `build/desktop`. To release, raise the version in `linux/Cargo.toml` and attach the package to a GitHub release tagged `linux-v` and that version.
