# Kandong for Windows is a companion app on a Rust core the Mac can adopt later

Kandong for Windows is a separate app in this repo, with its own release pace and an interface native to Windows. It aims for every Mac feature except Apple Intelligence and Apple Translate, and is a best-effort beta. Its logic lives in a **Core** written in Rust, with no interface or operating-system code, so that a Linux app could use it and the Mac app can move to it piece by piece. KandongKit can't be that core as it stands: it relies on Apple's tokenizer, Security, CryptoKit and Foundation Models.

## One repo

```text
kandong
├── core/      # Rust: how a Lookup becomes a Result
├── windows/   # Rust: the Windows app
├── Sources/   # Swift: the Mac app, until it moves to mac/
└── site/, docs/, GLOSSARY.md
```

The Core will serve both apps, so a change to a prompt should be one pull request tested against both. The first two steps below are a trial on a branch. If they pass, `core/` and `windows/` merge into `main` and work carries on in short branches; Windows doesn't live on a branch of its own, where it would miss changes to the prompts, test cases and glossary. Before that merge:

- CI runs each app's checks only when its files or shared ones change.
- Windows releases use tags like `windows-v0.1.0`, since any `v*` tag releases the Mac app.
- Windows releases are never marked as GitHub's latest: Mac updates and download links use `releases/latest`.

## The interface

Windows uses real WinUI 3 controls through Microsoft's `windows-reactor`, so the whole app is Rust. Reactor is a preview: its API may change, and a layout value WinUI refuses ends the process. So a prototype of the Result panel comes first, and must:

- open beside the selection, take the keyboard and give focus back on closing;
- draw pinyin clearly at different display scales;
- let a screen reader read each word;
- survive 500 opens and closes.

If it fails, the interface is written in C# with WinUI 3 on the same Core.

**It passed** (January 2027), along with the offline Reading, which got more characters with several readings right than the Mac on sentences held back for the test (52 of 54, against 44). Two findings shape what follows:

- One panel window serves every Lookup and is hidden between them. WinUI keeps a little of every window it closes, even an empty one.
- Word splits come from `jieba-rs`, and readings from rules and a small table of counts. No language model was needed.

Unlike on the Mac ([ADR 0006](0006-result-panel-takes-the-keyboard.md)), the panel activates Kandong, because on Windows keys normally go to the active window. Some apps may hide their selection while it's open.

## What the Core shares

- **Shared:** prompts, reply parsing, Passages, dictionary lookup, Workspace files and the hosted, local and ACP Backends; History last, since existing databases must keep working.
- **Left to each app:** interface, selected text, hotkeys, speech, credential storage and Backends built into the system.
- **Swappable:** the tokenizer. The Mac keeps Apple's unless the Core's is as good.

The Core streams through plain callbacks, so Swift or C# can call it through generated bindings. The Mac app starts moving only after the Windows beta, beginning with prompts and reply parsing. A piece moves only if the Mac's tests still pass and it's no slower. Until a piece moves, its logic exists in both Swift and Rust, and shared test cases check that the two agree.

## Other decisions

- **No default Backend.** Reading and Word breakdown work offline, and the user picks a Backend for Translation ([ADR 0004](0004-apple-intelligence-on-device-default.md) still holds on the Mac). Many users will see only the offline Reading, so it must match the Mac's on the shared test sentences before release.
- **OCR is PP-OCRv6 Small, bundled** (31 MB). Windows' older OCR needs Chinese support installed, and its newer one is documented as needing an NPU. On eight clean rendered screenshots (702 characters), Tiny got 12 wrong, Small 2 and Medium 3, with Medium about four times slower than Small. Vertical text was read correctly but with its columns in the wrong order, so Kandong has to reorder them. It still needs checking on real screenshots.
- **Windows 11 on Intel and AMD** for the beta; Arm if people ask.
- **Microsoft Store and GitHub.** The Store updates its own installs; the GitHub version says when there's a new one and links to it. Unsigned builds aren't published. Still to confirm: that the Store accepts an app with a keyboard hook, and how the GitHub version is signed.

## Local models

The beta supports local models through LM Studio and Ollama, as the Mac does, so Kandong ships no engine. After it, **Run on this PC** will suggest a model for the PC's memory, show the size, and download llama.cpp and the model only when the user asks. It's never the default: models are mostly 1.5–7 GB.

- **llama.cpp**, using its Vulkan build (29 MB zipped), which covers most NVIDIA, AMD and Intel GPUs; the CUDA builds are roughly 600 MB or more. It runs as a local server, so the OpenAI-compatible Backend should mostly work with it, and it would suit Linux too. Kandong has to manage its updates and process.
- **Foundry Local**, not for now. It has a Rust SDK with JSON Schema output and adds about 48 MB, but [some telemetry reportedly can't be turned off](https://github.com/microsoft/Foundry-Local/issues/1254), and its catalogue has neither Gemma 4 E4B nor 12B, the models that did best on the Mac. Reconsider if the telemetry changes.
- **Aion Instruct**, once Windows includes it. The preview may not be shipped to users and needs a Copilot+ PC, but it could become Windows' equivalent of Apple Intelligence.

Still to check: translation quality and speed on Windows, and whether the Microsoft Store allows an app to download an engine. If it doesn't, the 29 MB build can be bundled.

## Order of work

1. The offline Reading, measured against the Mac's
2. The panel prototype
3. Selected text, clipboard and Backends
4. Vocabulary, History and Passages
5. Screen capture, OCR and speech
6. ChatGPT sign-in and ACP
7. Store and GitHub releases

## Considered Options

- Port KandongKit in Swift: WinUI bindings for Swift exist but look risky for one maintainer, and much of the Mac app is interface code that wouldn't carry over.
- C# throughout: WinUI 3 is better established there, but the Core would suit the Mac and a GTK or Qt app on Linux less well.
- One cross-platform interface (Slint, Avalonia, Tauri): less code, but none uses each system's own controls everywhere.
- Move the Mac app to the Core now: replaces working, tested code before the Core has proved itself.
- A separate repo for the Core and Windows: keeps the Mac's CI and releases untouched, but every shared change would need a release and two pull requests, and the repos would have to merge once the Mac uses the Core.
