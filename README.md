# Corrector

Corrector runs in the background and fixes typos in any text box as you type, in English and Spanish. It works out the language by itself, and you can mix both.

It works in two steps:

1. **When you finish a word**, it fixes clear typos: `becuase` becomes `because`, `manana` becomes `mañana`. It also moves a space that came early or late: `escribiend opero` becomes `escribiendo pero`.
2. **When you pause**, it reads the whole text and looks for mistakes that only the context can show, in spelling, grammar and punctuation. A hint under the caret previews the corrected text, and **Ctrl+Space** applies it: `yo creo que es un apuesta segura` becomes `Yo creo que es una apuesta segura`.

The second step uses a small neural network that was trained for this and is part of the program. There is nothing else to install, and it needs no graphics card. It does not write text. For each word it picks a word, a capital and punctuation marks, and only changes that look like a correction of what you typed get through.

## Install on Windows

You need [Rust](https://rustup.rs).

```powershell
cargo build --release -p corrector-app
.\target\release\corrector.exe
```

To run it at sign-in, choose **Start with Windows** in the tray menu.

`corrector.exe` is the whole program. To use it on another PC with 64-bit Windows, copy that one file. Windows may warn about it the first time, because it is not signed.

## Use a larger model

On a PC with a graphics card, a larger model in [Ollama](https://ollama.com) finds more mistakes. Download it with `ollama pull gemma4:e2b` (4.6 GB), then set `"ollamaModel": "gemma4:e2b"` in the settings file.

Corrector starts Ollama when it needs it, and the model leaves memory after 15 minutes without use. The built-in network answers first when the larger model is slow, and alone when it is missing.

## Use

- **Undo a fix.** Press Backspace straight after it. Your text comes back, and those words are left alone until you restart Corrector.
- **Keep a word for good.** After you undo a fix, choose **Never correct '...'** in the tray menu.
- **Turn an app on or off.** Click into the app, then use **Correct in ...** in the tray menu.
- **Use or skip a hint.** Press Ctrl+Space to apply it. Keep typing, click or scroll to dismiss it. Ctrl+Space keeps its usual meaning while no hint is showing.
- **Change the hotkey.** Set `fixHotkey` in the settings file, for example to `"Ctrl+Shift+F"` or `"F8"`.
- **Turn off grammar.** Untick **Check grammar and punctuation**.
- **Turn off hints.** Untick **Suggest fixes when I pause**.
- **Pause everything.** Choose **Pause**, which also removes the keyboard hook.

Terminals, code editors, password managers and Remote Desktop are off by default. Settings are in `%APPDATA%\Corrector\settings.json`.

## Privacy

Corrector works offline. When you pause, it reads up to 3,000 characters before the caret. It keeps recent text in memory only and never writes it to disk. If you use Ollama, it is always the one on this computer, whatever address `OLLAMA_HOST` names, and models that run in the cloud are refused. It ignores password fields, and fields that it cannot identify.

## Limits

- It cannot type into apps that run as administrator unless it also runs as administrator.
- It skips apps that do not tell the system which field has focus.
- A hint covers the current paragraph, up to 2,000 characters back, and nothing before a link, mention or emoji.
- Applying a hint retypes the text from the first fix on, which takes about two seconds for 500 characters.
- It does not suggest a full stop at the very end, because you may go on typing.
- It does not add accents that the RAE made optional, such as `sólo`.

## How the code is organised

| Crate | What it does |
|---|---|
| `corrector-core` | Decides what to fix. No operating system code. |
| `corrector-app` | Tray menu, settings, keyboard and focus. System code is in `src/platform/`. |
| `corrector-train` | Builds the language files, and scores accuracy. |
| `corrector-e2e` | Types into real windows and checks the result. Windows only. |

### Adding macOS

`crates/corrector-app/src/platform/mod.rs` describes what a system must provide. `macos.rs` has the same functions, not written yet, each with a note on which Apple API to use. The rest is shared.

## Test

```powershell
cargo test --release
cargo build --release
.\target\release\nvim-qt.exe .\target\release\corrector.exe plain
```

The last command types into a test window, so leave the keyboard alone while it runs. Set `CORRECTOR_E2E_GRAMMAR=1` to test grammar. Use `rich`, `edge` or `tray` for other targets. The test is called `nvim-qt` because Corrector ignores that name by default, so a copy that you already have running does not interfere.

## Rebuild the language files

```bash
crates/corrector-train/fetch.sh data
cargo build --release -p corrector-train
for l in en es; do target/release/corrector-train data $l crates/corrector-core/data/$l.bin data/heldout_$l.txt; done
```

The network needs Python with PyTorch and a graphics card with 12 GB:

```bash
target/release/corrector-noise vocabulary data data/tagger
target/release/corrector-noise examples data data/tagger 6000000 train
target/release/corrector-noise examples data data/tagger 40000 dev
cd crates/corrector-train/tagger
python train.py ../../../data/tagger tagger 36000
python export.py ../../../data/tagger tagger ../../corrector-core/data/tagger.bin
```

The network in this repository was trained in two rounds: 35,000 steps, then 16,000 more (`train.py <dir> second 16000 first more`) after the generator learned to make more mistakes with articles and verbs.

To score it, run the lines of `crates/corrector-train/tests-data/` through `corrector-core`'s `tagger` example, and give the result to `score.py`.

To teach it slang or names, add them to `crates/corrector-train/words/` first. Where the data comes from, and its licences, is in `crates/corrector-core/data/LICENCES.md`.
