# Knob Studio

Slint GUI for a ch57x mini keyboard (3 buttons + 1 knob, VID 1189 / PID 8890):

- edit the key mapping, open/save YAML, upload it to the keyboard, capture keys
- edit the AutoHotkey knob rules (`knob_rules.ini`) used by `ResolveKnob.ahk`
  (part of a personal AutoHotkey setup, not included here yet)
- show whether the AutoHotkey script next to the rules file (`main.ahk`) and
  its ahk-http are running; start, reload or stop the script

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

## Rules per application

Rules are grouped in blocks, evaluated in this order (each top-down, first
match wins):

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

If no rule matches, the original key is passed through. Each executable may
belong to one app only. In the AHK rules page, pick the block on the left;
"+ アプリ" adds an app (its executables can be picked from open windows), and
the rule inspector moves a rule to another block. Files without `[Apps]` and
`[Default]` work as before, except that a key no rule matches used to be
swallowed.

Actions: `scrub <px>` drags the mouse, `send <keys>` sends keys (AHK `Send`),
`hold <key>` holds a key while the trigger is held, and `run <command line>`
starts a program hidden without waiting (relative paths from the rules
file's folder), for example a DaVinci Resolve script with `fuscript.exe`.
`scrub <px> x<n>` and `send <keys> x<n>` accelerate: while input in the same
direction goes on, the distance grows (or the keys repeat) up to n times
(`[Settings] AccelGapMs`, `AccelRampSteps`).

## HTTP actions (ahk-http)

Rules with trigger `http:<name>` can be fired from the LAN (phone, other PC):

```
POST http://<pc>.local:8765/action/mute
Authorization: Bearer <token>        (or ?token=<token>)
```

`<pc>.local` is the mDNS name of the PC (Windows answers it), so the URL keeps
working when its IP address changes. PCs and iOS resolve it, Android doesn't:
Android asks from a random port and waits for a direct answer, which Windows'
own mDNS never sends. For Android set an alias in the AHK rules page
("mDNS 名", `[Http] MdnsName=hoso-ahk`): HttpBridge.ahk then registers
`hoso-ahk.local` → this PC's IPv4 address with Bonjour (`dns-sd.exe -P`, from
Apple's Bonjour, which answers Android) while ahk-http runs. The alias must
differ from the PC name, which Windows already claims.

This presses and releases at once. To hold, send press and release apart:

```
POST /action/<name>/down     again every 0.5 s while held
POST /action/<name>/up
```

AHK releases a trigger whose `down`s stop for 1.5 s (`up` lost, tablet
asleep). So `hold` works, and `http:<name>` can start a combination
(`http:split+shuttle:jogR`) or end one (`F13+http:mute`).

204 fired, 401 bad token, 404 no rule uses `http:<name>`, 503 AHK not running.
`GET /` answers without a token, to check the PC is reachable.

### Button panel

`GET /panel?token=<token>` is a page for a tablet with the two left key
blocks of the DaVinci Resolve Speed Editor (`src/panel.rs`; its search dial
and right keys are left to the ShuttleXpress). Each key fires `http:<key>`
(`http:roll`, `http:trimIn`, `http:cam1`, …) while it is touched; as on the
Speed Editor, pressing again quickly fires the function under the label
instead (`http:slide`, `http:undo`, …). Keys without a rule are dimmed. The
AHK rules and Panel pages show the URL; on iPad, "Add to Home Screen" opens
it full screen.

The Panel page of knob-studio draws the same keys: clicking a key or its
small label lists the rules of all blocks that use it and adds a rule or a
combination (`http:split+shuttle:jogR`), like the Shuttle page.

```
phone ──HTTP──▶ ahk-http.exe ──WM_COPYDATA──▶ HttpBridge.ahk ──▶ rule http:<name>
                (port and token from knob_rules.ini)
```

Context and app work as for other rules (current cursor, active window).

Setup:

1. `cargo install --locked --path .` installs `ahk-http.exe` too (it must be
   on `PATH`; `~/.cargo/bin` is).
2. Copy `extras/ahk/HttpBridge.ahk` next to `ResolveKnob.ahk` and include it
   after it in `main.ahk`:

   ```ahk
   #Include Modules\ResolveKnob.ahk
   #Include Modules\HttpBridge.ahk
   ```

   It starts `ahk-http.exe` hidden with the rules file, restarts it when AHK
   reloads (rules file saved) and stops it on exit. It uses `RULES_FILE`,
   `RULES`, `HELD`, `VIRTUAL_DOWN`, `HandleTrigger` and `HandleTriggerUp` of
   `ResolveKnob.ahk`.
3. In `LoadRules` of `ResolveKnob.ahk`, do not register `http:` triggers as
   hotkeys:

   ```ahk
   if InStr(key, "http:") != 1
       triggers[key] := true
   ```

4. In the AHK rules page, set the port, press Generate for a token (empty
   token disables HTTP), add a rule such as `http:mute | * | send {Volume_Mute}`
   and save. The rule inspector shows its URL.
5. On first start Windows asks whether to allow `ahk-http.exe` through the
   firewall: allow it on private networks only.

From a phone: Android "HTTP Shortcuts", or iOS Shortcuts "Get Contents of URL"
with method POST and the `Authorization` header (or `?token=` in the URL).

```bash
curl -X POST -H "Authorization: Bearer <token>" http://<pc>.local:8765/action/mute
```

If AutoHotkey runs as administrator, `ahk-http.exe` started by it is elevated
too, so messages are not blocked by UIPI.

## Contour ShuttleXpress

`ShuttleBridge.ahk` reads a ShuttleXpress (VID 0B33 / PID 0020) with Raw
Input and fires rules with these triggers. knob-studio writes it next to
`knob_rules.ini` whenever it saves the rules: the trigger names from
`src/ahk.rs`, then `src/shuttle_bridge.ahk`. Edit those, not the written
file.

| Trigger | When |
|---|---|
| `shuttle:b1` … `shuttle:b5` | buttons, left to right (press and release, `hold` works) |
| `shuttle:jogR` / `shuttle:jogL` | each click of the inner jog wheel |
| `shuttle:ringR` / `shuttle:ringL` | repeatedly while the outer ring is turned, faster the further (`[Settings] ShuttleSlowMs` at position 1 to `ShuttleFastMs` at 7) |
| `shuttle:ringR1` … `ringR7`, `shuttle:ringL1` … `ringL7` | while the ring is at that position (`hold` works) |
| `shuttle:ring0` | when the ring returns to the center |

Buttons and ring positions can start a combination
(`shuttle:b1+shuttle:jogR`, `shuttle:b2+F18`). Jog, `ringR`/`ringL` and
`ring0` have no release, so they cannot use `hold` or start a combination.
If both `ringR` and `ringR3` have rules, both fire.
While a button is held, ring positions fire only combination rules
(`shuttle:b1+shuttle:ringR3`), so the ring alone can drive playback and the
ring with a button can trim. Keys sent by ring position rules are paced
`[Settings] ShuttleKeyDelayMs` apart (default 40; DaVinci Resolve drops
`l`s sent at once), and positions passed while turning are skipped.

The Shuttle page draws the device: buttons B1–B5, the jog halves, the ring
positions L7 … 0 … R7 around it and the ring repeats. Clicking a part lists
the rules of all blocks that use it (combinations included; a row opens the
rule in the AHK rules page) and adds a rule or a combination for it to the
block shown in the AHK rules page. The ring settings above are edited there.

Setup: uninstall Contour's own software (it reads the same device), save the
rules once in knob-studio and include `ShuttleBridge.ahk` after
`ResolveKnob.ahk` (`#Include *i` skips it until it is written). `ResolveKnob.ahk` must not register triggers containing `:` as hotkeys
nor pass them through, and must check `VIRTUAL_DOWN` for such prefixes of a
combination (done in `tsnomura/ahk`).

## License

MIT. The `ch57x-keyboard-tool` library is MIT as well (© Mikhail Trishchenkov).
