# Kandong for Linux

A GTK 4 app on the same Rust Core as Kandong for Windows ([ADR 0013](adr/0013-windows-companion-on-a-shared-rust-core.md)). It is developed on Ubuntu 26.04 with GNOME on Wayland; other desktops should work but haven't been tried. It needs GTK 4.14, libadwaita 1.5 and Pango 1.56 or later.

## Install

```sh
sudo apt install libgtk-4-dev libadwaita-1-dev tesseract-ocr tesseract-ocr-chi-sim libsecret-tools speech-dispatcher
# and Rust, from https://rustup.rs
scripts/install-linux.sh
```

This installs to `~/.local` and, on GNOME, adds three shortcuts. Change them in **Settings → Keyboard → Custom Shortcuts**, or pass `--no-shortcuts`.

| Shortcut | Command | Looks up |
|---|---|---|
| Ctrl+Alt+L | `kandong selection` | the highlighted text, without copying it |
| Ctrl+Alt+S | `kandong capture` | a region of the screen |
| Ctrl+Alt+V | `kandong clipboard` | copied text, or a copied picture |

On other desktops, bind those commands yourself. There is also `kandong lookup 你好`, `kandong://lookup?text=你好` and `kandong quit`. Kandong stays running after the first Lookup so that later ones are instant.

The panel's keys are the Mac's: ← → words, Space say, S save, E explain, R the other way, P pin, Ctrl+Shift+C copy, Esc close.

## Translation

The Reading and Words need no setup and work offline. For Translation, Explanation and English → Chinese, name any OpenAI-compatible API in `~/.config/kandong/backend.json`:

```json
{ "url": "http://localhost:11434/v1", "model": "qwen3:8b" }
```

That is Ollama; for OpenRouter the URL is `https://openrouter.ai/api/v1`. The text you look up, your Context and matching Terms are sent there. If it needs a key, keep it in the keyring:

```sh
secret-tool store --label='Kandong' app kandong
```

`KANDONG_API_KEY` also works, but shortcuts don't see variables set in `.bashrc` or `.zshrc`.

`context.md`, `terms.csv` and `vocabulary.csv` in the same folder work as on the Mac.

## Not there yet

History, the main window and settings, tapping a modifier key, ⇧ for a Local backend, add-on dictionaries, AI corrections to the Reading, a Translation beneath each Passage, other Backend types, updates and packages. Wayland doesn't let an app place its own window, so the panel opens where the desktop puts it, not beside the selection.

## Develop

```sh
scripts/fetch-data.sh
cargo test -p kandong-core -p kandong-linux
cargo run -p kandong-linux -- lookup 你好
```
