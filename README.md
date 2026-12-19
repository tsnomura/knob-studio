# Knob Studio

Slint GUI and bundled AutoHotkey v2 runtime for a ch57x mini keyboard (3 buttons + 1 knob, VID 1189 / PID 8890) and Contour ShuttleXpress:

- edit the ch57x key mapping and AutoHotkey knob rules together in a single `knob_rules.ini` (`[Keymap]` section, ignored by AHK), upload keymaps to the keyboard, capture keys
- import/export keymaps as YAML for `ch57x-keyboard-tool` CLI compatibility
- show whether the AutoHotkey runtime for the opened `knob_rules.ini` and its `ahk-http` bridge are running; start, reload or stop it

Split out of [`tsnomura/ch57x-keyboard-tool`](https://github.com/tsnomura/ch57x-keyboard-tool) (branch `windows-hid-capture`).

## Install

### Scoop (recommended)

```powershell
scoop bucket add tsnomura https://github.com/tsnomura/scoop-bucket
scoop install autohotkey tsnomura/knob-studio
```

The package bundles:

- `knob-studio.exe` — GUI editor
- `ahk-http.exe` — LAN HTTP bridge for `http:<name>` rules and tablet button panel
- `runtime/KnobStudio.ahk` (`ResolveKnob.ahk` + `HttpBridge.ahk` + `ShuttleBridge.ahk`) — AutoHotkey v2 runtime
- `extras/resolve/` — optional DaVinci Resolve Lua scripts (`Resolve-CloseUp.lua`, `Resolve-Adjust.lua`) and ShuttleXpress key-check helper

### Build from source

```bash
cargo install --locked --path .
```

Settings (last opened file): `%APPDATA%\knob-studio\settings.txt`.
The Mini Keyboard keymap is stored in the `[Keymap]` section of `knob_rules.ini` (ignored by AutoHotkey). Legacy YAML files can still be imported/exported from the **ファイル** menu.

## Running the AutoHotkey runtime

Keep your personal `knob_rules.ini` (and any scripts called by `run` rules) in your own folder — separate from the Knob Studio installation:

- **From Knob Studio**: open your `knob_rules.ini` on the AHK rules tab and click **起動**. It launches `runtime/KnobStudio.ahk "<path-to-knob_rules.ini>"`.
- **Standalone / Windows Startup**:
  ```powershell
  AutoHotkey64.exe "$env:USERPROFILE\scoop\apps\knob-studio\current\runtime\KnobStudio.ahk" "C:\path\to\knob_rules.ini"
  ```
- **Included inside your own `main.ahk`**:
  ```ahk
  #Requires AutoHotkey v2
  global RULES_FILE := A_ScriptDir "\knob_rules.ini"
  #Include "%A_AppData%\..\..\scoop\apps\knob-studio\current\runtime\KnobStudio.ahk"
  ```

Relative paths in `run` actions and `knob_debug.log` are resolved relative to the folder containing `knob_rules.ini`.

## Rules per application

Rules are grouped in blocks, evaluated in this order (each top-down, first match wins):

```
[Rules]            global: in every app, before the app's rules
[Rules.<name>]     only while the active window's executable is in [Apps] <name>
[Default]          after the app's rules, so an app can override it
```

```ini
[Apps]
resolve=Resolve.exe,Fusion.exe

[Rules.resolve]
1=F13|*|send ^s
```

If no rule matches, the original key is passed through. Each executable may belong to one app only.

Actions: `scrub <px>` drags the mouse, `send <keys>` sends keys (AHK `Send`), `hold <key>` holds a key while the trigger is held, and `run <command line>` starts a program hidden without waiting (relative paths from the rules file's folder), for example a DaVinci Resolve script with `fuscript.exe`. `scrub <px> x<n>` and `send <keys> x<n>` accelerate up to `n` times (`[Settings] AccelGapMs`, `AccelRampSteps`).

## HTTP actions (`ahk-http`) & tablet button panel

Rules with trigger `http:<name>` can be fired from the LAN (phone, tablet, other PC):

```
POST http://<pc>.local:8765/action/mute
Authorization: Bearer <token>        (or ?token=<token>)
```

For press-and-hold, send `POST /action/<name>/down` (repeat every 0.5 s while held) and `POST /action/<name>/up`.
`GET /panel?token=<token>` serves a DaVinci Resolve Speed Editor style touch panel for tablets (`src/panel.rs`).

Setup:

1. In the AHK rules page, set the HTTP port, press **生成** for a token (empty token disables HTTP), and save.
2. Start or reload the AHK runtime — `HttpBridge.ahk` automatically starts the bundled `ahk-http.exe` with your `knob_rules.ini` (and registers `<MdnsName>.local` via Bonjour `dns-sd.exe` if configured for Android).
3. On first start Windows asks whether to allow `ahk-http.exe` through the firewall: allow it on **private networks only**.

## Contour ShuttleXpress

`runtime/ShuttleBridge.ahk` (included automatically by `KnobStudio.ahk`) reads a ShuttleXpress (VID 0B33 / PID 0020) via Raw Input and fires:

| Trigger | When |
|---|---|
| `shuttle:b1` … `shuttle:b5` | buttons, left to right (press and release, `hold` works) |
| `shuttle:jogR` / `shuttle:jogL` | each click of the inner jog wheel |
| `shuttle:ringR` / `shuttle:ringL` | repeatedly while the outer ring is turned, faster the further (`ShuttleSlowMs` to `ShuttleFastMs`) |
| `shuttle:ringR1` … `ringR7`, `shuttle:ringL1` … `ringL7` | while the ring is at that position (`hold` works) |
| `shuttle:ring0` | when the ring returns to the center |

See `extras/resolve/resolve-shuttle.md` for the DaVinci Resolve Edit-page trim setup and helper Lua scripts.

## License

MIT. The `ch57x-keyboard-tool` library is MIT as well (© Mikhail Trishchenkov).
