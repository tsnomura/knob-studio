# Knob Studio

Slint GUI for a ch57x mini keyboard (3 buttons + 1 knob, VID 1189 / PID 8890):

- edit the key mapping, open/save YAML, upload it to the keyboard, capture keys
- edit the AutoHotkey knob rules (`knob_rules.ini`) used by `ResolveKnob.ahk`
  in the `ahk` repository

Split out of `ch57x-keyboard-tool` (branch `windows-hid-capture`), whose
library it uses through a path dependency, so both repositories are expected
side by side:

```
20261025_ahk/
  ch57x-keyboard-tool/   library + CLI
  knob-studio/           this GUI
  ahk/                   ResolveKnob.ahk
```

Install:

```bash
cargo install --locked --path .
```

Settings (last opened files): `%APPDATA%\knob-studio\settings.txt`.
