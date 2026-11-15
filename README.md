# Knob Studio

Slint GUI for a ch57x mini keyboard (3 buttons + 1 knob, VID 1189 / PID 8890):

- edit the key mapping, open/save YAML, upload it to the keyboard, capture keys
- edit the AutoHotkey knob rules (`knob_rules.ini`) used by `ResolveKnob.ahk`
  (part of a personal AutoHotkey setup, not included here yet)

Split out of `ch57x-keyboard-tool`. Its library comes from the private fork
`tsnomura/ch57x-keyboard-tool` (branch `windows-hid-capture`), fetched with
the git CLI (`.cargo/config.toml`), so your git credentials need access to it.

After changing the library, push the fork and pick it up here:

```bash
cargo update -p ch57x-keyboard-tool   # then commit Cargo.lock
```

To try unpushed library changes, temporarily add a `[patch]` in a Cargo
config of the parent directory (it rewrites Cargo.lock, so remove it and run
`cargo update -p ch57x-keyboard-tool` before committing):

```
20261025_ahk/
  .cargo/config.toml     [patch."https://github.com/tsnomura/ch57x-keyboard-tool.git"]
                         ch57x-keyboard-tool = { path = "ch57x-keyboard-tool" }
  ch57x-keyboard-tool/   library + CLI
  knob-studio/           this GUI
  ahk/                   personal AutoHotkey setup (ResolveKnob.ahk)
```

Install:

```bash
cargo install --locked --path .
```

Settings (last opened files): `%APPDATA%\knob-studio\settings.txt`.

## HTTP actions (ahk-http)

Rules with trigger `http:<name>` can be fired from the LAN (phone, other PC):

```
POST http://<PC>:8765/action/mute
Authorization: Bearer <token>        (or ?token=<token>)
```

204 fired, 401 bad token, 404 no rule for `http:<name>`, 503 AHK not running.
`GET /` answers without a token, to check the PC is reachable.

- Set port and token in the AHK rules page (Generate makes a random token;
  empty token disables HTTP). The rule inspector shows the URL of a `http:` rule.
- `cargo install` also installs `ahk-http.exe`. `extras/ahk/HttpBridge.ahk`,
  included after `ResolveKnob.ahk`, starts it with the rules file and runs the
  rule it is asked for (see the comment there for the one-line change
  `ResolveKnob.ahk` needs).
- On first start Windows asks whether to allow `ahk-http.exe` through the
  firewall: allow it on private networks only.

## License

MIT. The `ch57x-keyboard-tool` library is MIT as well (© Mikhail Trishchenkov).
