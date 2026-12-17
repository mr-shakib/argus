<p align="center">
  <img src="bridge-extension/argus@bitstreamhq.com/argus-eye.svg" width="72" alt="Argus eye logo">
</p>

<h1 align="center">Argus</h1>

<p align="center"><b>Tell your Linux desktop what to do, by voice or text. Argus clicks, types and saves files for you.</b><br>
GNOME on Wayland · English and Bangla · speech recognition runs on your machine · about $0.01 per task</p>

<!-- DEMO: replace with docs/demo.gif (30–60 s screen recording) -->

```bash
argus run "open Settings and turn on Night Light"
argus run "open Text Editor, write 'meeting at 5' and save it as ~/notes/today.txt"
argus run "LibreOffice Writer খুলে লিখুন: আমার নাম আর্গাস"
```
No terminal needed: press **Super+Alt+Space** (or click **Argus** in the app grid) and type the task into
the command bar. Or press **Super+Alt+A**, say it, and press the shortcut again.

OpenAI's Skydive brought voice-controlled computer use to the Mac. Argus is an independent,
open-source take on the same idea for Linux. It is not affiliated with OpenAI.

## What it does

- **Works with any GNOME app:** Files, Settings, Text Editor, Calculator, LibreOffice, Brave or Firefox, and others.
  It reads each window's buttons and fields through the accessibility bus. It takes a screenshot only when that
  isn't enough, for example in web pages and canvas apps.
- **Shows what it is doing:** a status pill with an eye at the top of the screen, brackets that lock onto the
  button it is about to press, a ghost cursor and a click ripple.
- **Saves files properly:** `save_as` works with GNOME 50's new save dialog and LibreOffice's own dialog. It then
  checks that the file is really on disk.
- **Voice, without sending audio away:** Whisper runs locally. Bangla speech can go through
  [Sarvam](https://www.sarvam.ai/) if you add a key.
- **Cheap:** the brain is DeepSeek (`deepseek-flash`). A typical task costs $0.002–0.03.

## Safety

You stay in control:

- **Move the mouse or press Ctrl+Super+Esc** and Argus stops at once.
- **It asks before anything that can't be undone:** sending, deleting, paying, posting, overwriting a file, or
  pressing Enter in a chat app. It waits for your answer. There is no timer.
- **It stays out of terminals.** It won't type commands into a terminal unless your task is about the terminal.
- **It never types into password fields.** It refuses to touch password managers and banking apps (a list you can edit).
- **Screenshots are deleted** as soon as they are read. Nothing is saved unless you turn it on.

## Install

Ubuntu or Debian with GNOME Shell 48–50 (tested on Ubuntu with GNOME 50, Wayland).

```bash
git clone https://github.com/mr-shakib/argus.git && cd argus
./install.sh
```

The installer:
- shows the `apt` packages it needs and asks before installing them;
- builds Argus and installs it into your home folder, with no system files changed;
- installs a small GNOME Shell extension;
- asks for a [DeepSeek API key](https://platform.deepseek.com/api_keys);
- downloads the Whisper model (190 MB).

Then:

1. Log out and back in, so GNOME loads the extension.
2. Run `argus grant` and turn on **Allow remote interaction**. You only do this once.
3. Run `argus doctor`; every line should say `ok`.
4. Press **Super+Alt+Space** and type a task, or run `argus demo` to see the overlay.

`./uninstall.sh` removes everything. Add `--purge` to also delete your key and the model.

## How it works

```
 voice ─► Whisper (local) ─┐
                           ├─► task ─► loop:  read window (AT-SPI) ─► DeepSeek picks ONE action ─► do it ─► check
 text  ────────────────────┘                  + screen frame only when needed      (click, type, key, open_app, save_as…)
```

- **Reading the screen:** the window's accessibility tree gives every button and field with its name and state.
  Argus draws numbered boxes on them, so the model answers "click 7" instead of guessing pixels.
- **Seeing:** frames come from the live screen stream that the remote-desktop session already has open
  (about 20 ms per frame, against about 540 ms for a screenshot request).
- **Acting:** mouse and keyboard go through the XDG RemoteDesktop portal, which is the Wayland-safe way to do it.
- **Why a GNOME extension:** on Wayland, apps don't know where their own windows are. The extension reports
  window positions, draws the overlay, and provides the stop shortcut.

## Numbers

Measured on one machine (Ryzen, GNOME 50) on 17 Dec 2026. These are small task sets, not a public benchmark.

| Task set | Result | Time |
|---|---|---|
| 10 test-window tasks (forms, dropdowns, Bangla text, a refused delete) | 10/10 | 6.9 s per task, 2.4 s per step |
| 7 real-app tasks (Files, Brave, Calculator, Text Editor, Settings, LibreOffice in Bangla) | 7/7 | 113 s in total, 10–37 s per task |
| Text Editor: type a note and save it to a folder | 4/4 runs | 13–18 s (74 s before `save_as`) |

## Running it fully local (experimental)

Argus talks to any OpenAI-compatible server, so it can run with [Ollama](https://ollama.com) and no cloud:

```bash
ollama pull qwen3.5:4b
ARGUS_BASE_URL=http://localhost:11434/v1 ARGUS_MODEL=qwen3.5:4b ARGUS_REASONING_EFFORT=none argus run "…"
```

Or put `base_url`, `model` and `"reasoning_effort": "none"` in the config. No API key is needed for a local
server. Raise Ollama's context to at least 12k tokens, because element lists can be long.

On a 6 GB GTX 1660 Super this is **not good enough yet**:
- **Agreement:** replaying 45 recorded steps (`bench/replay.py`), `qwen3.5:4b` chose the same action as the
  successful runs 62% of the time. DeepSeek scored 84%.
- **Speed:** about 8 s per step, against about 1 s for DeepSeek.
- **Live tasks:** it passed a simple one and failed a three-click one.

A GPU with more memory and a larger vision model should do much better. Results are welcome.

## Limitations

- GNOME only for now: Ubuntu/Debian, GNOME Shell 48–50. No KDE yet. Windows is planned.
- It decides one action per model call. Long tasks take many steps.
- It is weak at games and canvas-heavy apps.
- Push-to-talk, not always listening.
- A fully local model works, but it is still weak on a 6 GB GPU (see above).
- Bangla *typing* works well. Bangla *speech* needs a Sarvam key; without one, Whisper handles it poorly.
- The bridge extension's D-Bus service can be called by any program in your session. It reports window
  titles and positions and can set the clipboard. Sandboxed Flatpak apps can't reach it.

## Roadmap

- Planning several actions per model call
- Results on a public benchmark (an OSWorld subset)
- Windows (UI Automation)
- GPU (Vulkan) speech recognition and a larger Whisper model
- Limiting the bridge to the `argus` binary

## Development

```bash
cd agent && cargo build --release
python3 bench/bench.py --native        # 10 test-window tasks (starts testbed/testbed.py)
python3 bench/real.py --only R4,R6     # real-app tasks; they work only inside ~/argus-bench
argus fx-reload                        # reload overlay.js live after editing it (no logout)
argus tree                             # print what Argus sees in the focused window
```

Configuration lives in `~/.config/argus/config.json`:
- `deepseek_api_key` (or `api_key`)
- `base_url`
- `reasoning_effort`
- `model`
- `max_steps`
- `vision`: `auto`, `always` or `never`
- `denied_apps`
- `sarvam_api_key`
- `whisper_model`

The environment variables `DEEPSEEK_API_KEY`, `SARVAM_API_KEY`, `ARGUS_BASE_URL`, `ARGUS_MODEL`,
`ARGUS_REASONING_EFFORT` and `ARGUS_VISION` override these.

`python3 bench/replay.py --model <name> --base-url <url>` scores any model on recorded steps without
touching the desktop.

## Credits

Built by [BitStream](https://bitstreamhq.com) using:
- [whisper.cpp](https://github.com/ggerganov/whisper.cpp) through [whisper-rs](https://github.com/tazz4843/whisper-rs)
- [ashpd](https://github.com/bilelmoussaoui/ashpd) (XDG portals)
- [atspi](https://github.com/odilia-app/atspi) (accessibility)
- [DeepSeek](https://www.deepseek.com/)

## License

[Apache-2.0](LICENSE). Copyright 2026 Shakib Howlader / BitStream.
