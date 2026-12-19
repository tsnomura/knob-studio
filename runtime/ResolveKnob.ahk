#SingleInstance Force
#Requires AutoHotkey v2

; ノブなどの入力を、マウスカーソルに応じて別の動作に差し替える。
; 設定は knob_rules.ini（knob-studio からも編集できる）。変更されると自動で再読み込みする。
; 引数に ini のパスを渡すとそれを使う（省くと A_ScriptDir\knob_rules.ini）。
;
; 初期ルール（ini が無いときに作る）は、ミニキーボードに次を書き込んである前提（fkeys.yaml）:
;   ボタン 1〜3 = F13〜F15、ノブ 左回し / 押す / 右回し = previous / stop / next
; ミニキーボードは経路（キーボード / メディア / マウス）ごとに 1 キーしか押した状態にできず、
; ノブもキーにすると押しているボタンが離される。そのためノブはメディアキーにしている。
; 同じ理由で、ノブを押しながら回す操作はできない。
;
;   [Cursors]  シグネチャ=コンテキスト名
;   [Apps]     アプリ名=実行ファイル名,実行ファイル名（例: resolve=Resolve.exe）
;   [Rules]    番号=トリガー|コンテキスト|動作   グローバル。どのアプリでも、アプリのルールより先に評価する
;   [Rules.<アプリ名>]                         アクティブウィンドウがそのアプリのときだけ評価する
;   [Default]                                  最後に評価する。アプリのルールで上書きできる
;              グローバル → アクティブなアプリ → デフォルトの順に、それぞれ上から評価し、
;              最初に一致したものを使う。どれにも一致しなければ元のキーをそのまま通す。
;              コンテキスト * はいつでも一致。実行ファイルは 1 つのアプリにだけ書く。
;              トリガー "F15+F18" は、F15 を押している間の F18。このとき F15 の hold で
;              押しているキーは send に付け足さない。
;              動作: "scrub <px>"  左ボタンを押したまま 1 段ごとに px だけ横に動かす
;                    "scrub <px> x<n>" 回し続けるほど最大 n 倍まで動かす量を増やす
;                                  （同じ向きの入力が AccelGapMs 以内に続く間を連続とみなし、
;                                    最初の 2 回は 1 倍、AccelRampSteps 回目で n 倍。
;                                    ノブは 1 段で約 50 ms 間隔の 2 回を送る）
;                                  BlockMouse=1 なら、ドラッグ中は実際のマウスの移動・ボタン・
;                                  ホイールを止める（スクラブを抜けるのはノブを止めたときだけ）
;                    "send <keys>" AHK の Send 書式で送る。押されている Ctrl/Alt/Shift を付け足す
;                    "send <keys> x<n>" scrub と同じく、回し続けるほど最大 n 回まで keys をくり返す
;                                  （向きはトリガーごと。shuttle:jogR と jogL は別の向き）
;                    "hold <key>"  トリガーを押している間だけ key を押す（Ctrl, LButton など）
;                    "run <cmd>"   コマンドを窓を出さずに起動する（終わるのを待たない）。
;                                  作業フォルダーは knob_rules.ini のフォルダー
;              "http:mute" や "shuttle:b1" のように ":" を含むトリガーはキーではなく、
;              HttpBridge.ahk / ShuttleBridge.ahk が HandleTrigger を呼ぶ。

ResolveFullPath(path)
{
    cc := DllCall("GetFullPathNameW", "Str", path, "UInt", 0, "Ptr", 0, "Ptr", 0, "UInt")
    if !cc
        return path
    buf := Buffer(cc * 2, 0)
    DllCall("GetFullPathNameW", "Str", path, "UInt", cc, "Ptr", buf, "Ptr", 0, "UInt")
    return StrGet(buf, "UTF-16")
}

ReadSavedRulesPath()
{
    settings := A_AppData "\knob-studio\settings.txt"
    if !FileExist(settings)
        return ""
    try
        text := FileRead(settings, "UTF-8")
    catch
        return ""
    for line in StrSplit(text, "`n", "`r")
    {
        line := Trim(line, " `t`u{FEFF}")
        if RegExMatch(line, "i)^ahk_rules\s*=\s*(.+)$", &m)
        {
            p := Trim(m[1])
            if p != "" && FileExist(p)
                return p
        }
    }
    return ""
}

if !IsSet(RULES_FILE)
{
    if A_Args.Length >= 1
        global RULES_FILE := A_Args[1]
    else if (saved := ReadSavedRulesPath()) != ""
        global RULES_FILE := saved
    else
        global RULES_FILE := A_ScriptDir "\knob_rules.ini"
}
RULES_FILE := ResolveFullPath(RULES_FILE)
global RULES_DIR := ""
SplitPath(RULES_FILE, , &RULES_DIR)
global OLD_CURSORS_FILE := RULES_DIR "\scrub_cursors.ini"

; knob-studio が RULES_FILE ごとの実行中プロセスを見つけるための隠しウィンドウ
global runtimeGui := Gui(, "knob-studio runtime: " RULES_FILE)

global HOLD_MS := 500
global RELEASE_MS := 80
global ACCEL_GAP_MS := 800
global ACCEL_RAMP_STEPS := 12
global BLOCK_MOUSE := true
global DEBUG := false
global DEBUG_FILE := RULES_DIR "\knob_debug.log"
global CURSORS := Map()
; すべてのブロックのルール（HttpBridge.ahk がトリガーの有無を調べる）
global RULES := []
; 評価するブロックごとのルール。APP_RULES はアプリ名 → ルール、APP_OF_EXE は実行ファイル名 → アプリ名
global GLOBAL_RULES := []
global APP_RULES := Map()
global DEFAULT_RULES := []
global APP_OF_EXE := Map()
global rulesFileTime := ""

global acc := 0
global dragging := false
global lastInput := 0
global dragStartX := 0
global dragStartY := 0
global dragMoved := 0

; 加速スクラブ / 加速 send 用：連続した入力の回数、前の入力の時刻と向き
global runSteps := 0
global lastStepTime := 0
global lastStepDir := 0
; 加速 send で、倍率の端数をためておく（1.5 倍なら 1 回と 2 回を交互に送る）
global sendCarry := 0

; ドラッグ開始位置へ戻すため、マウス座標は画面基準で扱う
CoordMode("Mouse", "Screen")

global lastContext := ""
global lastContextSeen := 0

; hold 中のキー（トリガー → 押しているキー）
global HELD := Map()
; ルールが無くてそのまま通したキー（離したときも通す）
global PASSED := Map()
; 押している状態のキー以外のトリガー（shuttle:b1 など。組み合わせの判定に使う）
global VIRTUAL_DOWN := Map()
OnExit(ReleaseHeld)

; 組み合わせトリガーの判定に、キーの物理的な状態を使う
InstallKeybdHook()

; ボタンを押し続けるとキーリピートで 1 秒に約 30 回ホットキーが来る。
; 既定（2 秒に 70 回）では暴走と判定され、確認ダイアログが出てしまう。
A_MaxHotkeysPerInterval := 1000

LoadRules()
SetTimer(WatchRules, 1000)

^F1::
{
    sig := GetCursorSignature()
    ctx := CURSORS.Has(sig) ? "`ncontext: " CURSORS[sig] : ""
    try
        exe := WinGetProcessName("A")
    catch
        exe := "-"
    app := CurrentApp()
    ToolTip(GetCursorHandle() "`n" sig ctx "`nexe: " exe (app != "" ? "`napp: " app : ""))
    SetTimer(() => ToolTip(), -15000)
}

!F1::
{
    sig := GetCursorSignature()
    if sig = ""
    {
        TrayTip("Cannot read cursor")
        return
    }

    if !CURSORS.Has(sig)
    {
        CURSORS[sig] := "scrub"
        WriteRules("Cursors", sig, "scrub")
        TrayTip("Scrub Cursor Added", sig)
    }
    else
    {
        TrayTip("Already registered (" CURSORS[sig] "):`n" sig)
    }
}

!+F1::
{
    sig := GetCursorSignature()
    if CURSORS.Has(sig)
    {
        CURSORS.Delete(sig)
        WriteRules("Cursors", sig)
        TrayTip("Scrub Cursor Removed", sig)
    }
    else
    {
        TrayTip("Not registered:`n" sig)
    }
}

; スクラブのドラッグ中は、実際のマウスのボタンとホイールを捨てる（移動は BlockInput で止める）。
; スクリプト自身が送るクリックはホットキーにかからない。
#HotIf dragging && BLOCK_MOUSE
*LButton::return
*LButton Up::return
*RButton::return
*RButton Up::return
*MButton::return
*MButton Up::return
*XButton1::return
*XButton1 Up::return
*XButton2::return
*XButton2 Up::return
*WheelUp::return
*WheelDown::return
*WheelLeft::return
*WheelRight::return
#HotIf

InitialRules()
{
    text := "
    (
; ResolveKnob.ahk の設定。knob-studio からも編集できる。
[Settings]
HoldMs=500
ReleaseMs=80
AccelGapMs=800
AccelRampSteps=12
BlockMouse=1

[Cursors]

[Rules]
1=F15+Media_Next|*|send {Right}
2=F15+Media_Prev|*|send {Left}
3=F13+Media_Stop|*|send ^z
4=F13|*|hold Ctrl
5=F14|*|hold Alt
6=F15|*|hold Shift
7=Media_Stop|*|hold LButton
8=Media_Prev|scrub|scrub -5 x4
9=Media_Next|scrub|scrub 5 x4
10=Media_Prev|*|send {Up}
11=Media_Next|*|send {Down}

    )"

    ; 以前の scrub_cursors.ini に登録したカーソルを引き継ぐ
    old := ""
    for pair in IniSection(OLD_CURSORS_FILE, "Cursors")
        old .= pair[1] "=scrub`n"
    return StrReplace(text, "[Cursors]`n", "[Cursors]`n" old)
}

LoadRules()
{
    global HOLD_MS, RELEASE_MS, ACCEL_GAP_MS, ACCEL_RAMP_STEPS, BLOCK_MOUSE, DEBUG, CURSORS, rulesFileTime
    global RULES, GLOBAL_RULES, APP_RULES, DEFAULT_RULES, APP_OF_EXE

    if !FileExist(RULES_FILE)
        FileAppend(InitialRules(), RULES_FILE, "UTF-16")
    rulesFileTime := FileGetTime(RULES_FILE)

    HOLD_MS := Integer(IniRead(RULES_FILE, "Settings", "HoldMs", 500))
    RELEASE_MS := Integer(IniRead(RULES_FILE, "Settings", "ReleaseMs", 80))
    ACCEL_GAP_MS := Integer(IniRead(RULES_FILE, "Settings", "AccelGapMs", 800))
    ACCEL_RAMP_STEPS := Integer(IniRead(RULES_FILE, "Settings", "AccelRampSteps", 12))
    BLOCK_MOUSE := IniRead(RULES_FILE, "Settings", "BlockMouse", "1") = "1"
    DEBUG := IniRead(RULES_FILE, "Settings", "Debug", "0") = "1"

    CURSORS := Map()
    for pair in IniSection(RULES_FILE, "Cursors")
        CURSORS[pair[1]] := pair[2]

    RULES := []
    triggers := Map()
    GLOBAL_RULES := ReadRules("Rules", triggers)
    DEFAULT_RULES := ReadRules("Default", triggers)
    APP_RULES := Map()
    APP_OF_EXE := Map()
    APP_OF_EXE.CaseSense := "Off"
    for pair in IniSection(RULES_FILE, "Apps")
    {
        app := pair[1]
        APP_RULES[app] := ReadRules("Rules." app, triggers)
        for exe in StrSplit(pair[2], ",", " `t")
        {
            if exe = ""
                continue
            if APP_OF_EXE.Has(exe)
                TrayTip(exe " は " APP_OF_EXE[exe] " と " app " の両方にあります", "先の " APP_OF_EXE[exe] " を使います")
            else
                APP_OF_EXE[exe] := app
        }
    }

    for trigger in triggers
    {
        try
        {
            Hotkey("*" trigger, (hk) => HandleTrigger(SubStr(hk, 2)))
            Hotkey("*" trigger " up", (hk) => HandleTriggerUp(SubStr(hk, 2, -3)))
        }
        catch as e
            TrayTip("Invalid trigger: " trigger, e.Message)
    }
}

; ルールのセクションを読み、RULES にも足す。ホットキーにするキーを triggers に足す。
ReadRules(section, triggers)
{
    ; AHK の変数名は大文字小文字を区別しないので、rules と書くとグローバルの RULES を隠してしまう
    list := []
    for pair in IniSection(RULES_FILE, section)
    {
        parts := StrSplit(pair[2], "|", " `t", 3)
        if parts.Length < 3
            continue
        action := StrSplit(parts[3], " ", " `t", 2)
        ; "F15+F18" は F18 のホットキーで受け、F15 が押されているかを調べる
        prefixes := StrSplit(parts[1], "+", " `t")
        key := prefixes.Pop()
        rule := {trigger: parts[1], key: key, prefixes: prefixes, context: parts[2],
                 kind: action[1], arg: action.Length > 1 ? action[2] : ""}
        list.Push(rule)
        RULES.Push(rule)
        ; http:<name> や shuttle:<name> は HttpBridge.ahk / ShuttleBridge.ahk が受ける
        if !IsVirtualTrigger(key)
            triggers[key] := true
    }
    return list
}

; キーではないトリガー（http:mute, shuttle:b1 など）
IsVirtualTrigger(key) => InStr(key, ":") > 0

; 再読み込みや終了で、押したままのキーが残らないようにする
ReleaseHeld(*)
{
    for trigger, key in HELD
        Send("{Blind}{" key " up}")
    HELD.Clear()
    for key in PASSED
        Send("{Blind}{" key " up}")
    PASSED.Clear()
}

; 外部（knob-studio など）で設定が書き換えられたら読み直す
WatchRules()
{
    if FileExist(RULES_FILE) && FileGetTime(RULES_FILE) != rulesFileTime && !dragging
        Reload()
}

; 自分の書き込みでは再読み込みしない。value を省くと削除。
WriteRules(section, key, value?)
{
    global rulesFileTime

    if IsSet(value)
        IniWrite(value, RULES_FILE, section, key)
    else
        IniDelete(RULES_FILE, section, key)
    rulesFileTime := FileGetTime(RULES_FILE)
}

; [key, value] の配列を返す。コメント行は飛ばす。
IniSection(file, section)
{
    pairs := []
    try
        text := IniRead(file, section)
    catch
        return pairs

    for line in StrSplit(text, "`n", "`r")
    {
        line := Trim(line)
        if line = "" || SubStr(line, 1, 1) = ";"
            continue
        kv := StrSplit(line, "=", " `t", 2)
        if kv.Length = 2
            pairs.Push(kv)
    }
    return pairs
}

; 今のカーソルに対応するコンテキスト。登録カーソルから外れても HOLD_MS の間は保つ。
CurrentContext()
{
    global lastContext, lastContextSeen

    if dragging
        return lastContext

    sig := GetCursorSignature()
    if CURSORS.Has(sig)
    {
        lastContext := CURSORS[sig]
        lastContextSeen := A_TickCount
        return lastContext
    }

    if (A_TickCount - lastContextSeen) < HOLD_MS
        return lastContext
    return ""
}

; アクティブウィンドウの実行ファイルが [Apps] にあれば、そのアプリ名
CurrentApp()
{
    try
        exe := WinGetProcessName("A")
    catch
        return ""
    return APP_OF_EXE.Has(exe) ? APP_OF_EXE[exe] : ""
}

; グローバル → アプリ → デフォルトの順に探す
FindRule(key, ctx, app)
{
    blocks := [GLOBAL_RULES]
    if app != ""
        blocks.Push(APP_RULES[app])
    blocks.Push(DEFAULT_RULES)
    for list in blocks
        for rule in list
            if rule.key = key && PrefixesDown(rule.prefixes) && (rule.context = "*" || rule.context = ctx)
                return rule
    return ""
}

; 組み合わせトリガーの前半のキーが、すべて物理的に押されているか
PrefixesDown(prefixes)
{
    for prefix in prefixes
    {
        if IsVirtualTrigger(prefix)
        {
            if !VIRTUAL_DOWN.Has(prefix)
                return false
            continue
        }
        try
        {
            if !GetKeyState(prefix, "P")
                return false
        }
        catch
            return false
    }
    return true
}

; Debug=1 のとき knob_debug.log に記録する
Log(message)
{
    if DEBUG
        FileAppend(FormatTime(, "HH:mm:ss") "." A_MSec " " message "`n", DEBUG_FILE, "UTF-8")
}

HandleTrigger(trigger)
{
    ; 押し続けるとキーリピートで何度も来るが、hold 中は押し直さない
    if HELD.Has(trigger)
        return

    ctx := CurrentContext()
    app := CurrentApp()
    rule := FindRule(trigger, ctx, app)
    Log(trigger " app=" (app = "" ? "-" : app) " ctx=" (ctx = "" ? "-" : ctx) " -> " (rule ? rule.kind " " rule.arg : "pass") (DEBUG && !dragging ? " cursor=" GetCursorSignature() : ""))
    if !rule
    {
        ; ルールが無ければ元のキーを通す（ホットキーはスクリプト自身の Send を受けない）
        if !IsVirtualTrigger(trigger)
        {
            PASSED[trigger] := true
            Send("{Blind}{" trigger " down}")
        }
        return
    }

    switch rule.kind
    {
        case "scrub":
            ; "5" または "5 x4"
            args := StrSplit(rule.arg, " ", " `t")
            maxFactor := args.Length > 1 && RegExMatch(args[2], "i)^x(\d+(?:\.\d+)?)$", &m) ? Float(m[1]) : 1
            Scrub(Integer(args[1]), maxFactor)
        case "send":
            ; 組み合わせの前半が hold で押しているキーは付け足さない（F15+F18 で Shift を付けない）
            exclude := []
            for prefix in rule.prefixes
                if HELD.Has(prefix)
                    exclude.Push(HELD[prefix])
            keys := rule.arg
            if RegExMatch(keys, "i)^(.*\S)\s+x(\d+(?:\.\d+)?)$", &m)
            {
                keys := m[1]
                n := SendTimes(trigger, Float(m[2]))
                repeated := ""
                Loop n
                    repeated .= keys
                keys := repeated
            }
            SendWithModifiers(keys, exclude)
        case "hold":
            HELD[trigger] := rule.arg
            Send("{Blind}{" rule.arg " down}")
        case "run":
            try
                Run(rule.arg, RULES_DIR, "Hide")
            catch as e
                TrayTip("run: " rule.arg "`n" e.Message)
        default:
            TrayTip("Unknown action: " rule.kind)
    }
}

HandleTriggerUp(trigger)
{
    if PASSED.Has(trigger)
    {
        PASSED.Delete(trigger)
        Send("{Blind}{" trigger " up}")
    }
    if !HELD.Has(trigger)
    {
        Log(trigger " up")
        return
    }
    key := HELD.Delete(trigger)
    Send("{Blind}{" key " up}")
    Log(trigger " up -> release " key)
}

; exclude に挙げたキー（"Shift", "LCtrl" など）に当たる修飾は付けない。
SendWithModifiers(keys, exclude := [])
{
    mods := ModifierPrefix(GetKeyState("Ctrl"), GetKeyState("Alt"), GetKeyState("Shift"), exclude)

    ; hold が {Shift down} で押した修飾は Send が自動では離さないので、送る間だけ明示的に離す
    release := "", restore := ""
    for name in exclude
    {
        if IsModifierName(name)
        {
            release .= "{" name " up}"
            restore .= "{" name " down}"
        }
    }

    if release = ""
        Send(mods keys)
    else
        Send("{Blind}" release mods keys restore)
}

IsModifierName(name) => RegExMatch(name, "i)Ctrl|Control|Alt|Shift|Win") > 0

ModifierPrefix(ctrl, alt, shift, exclude)
{
    for name in exclude
    {
        if InStr(name, "Ctrl") || InStr(name, "Control")
            ctrl := false
        if InStr(name, "Alt")
            alt := false
        if InStr(name, "Shift")
            shift := false
    }
    return (ctrl ? "^" : "") (alt ? "!" : "") (shift ? "+" : "")
}

; 連続した入力の回数（今回を含む）から倍率を決める。最初の 1 段（2 回）は 1 倍。
ScrubFactor(steps, maxFactor)
{
    if maxFactor <= 1 || ACCEL_RAMP_STEPS <= 2
        return 1
    t := (steps - 2) / (ACCEL_RAMP_STEPS - 2)
    return 1 + (maxFactor - 1) * Min(Max(t, 0), 1)
}

; 今回の入力を含めた連続回数を返す。ACCEL_GAP_MS 止まるか向きが変わったら数え直す。
StepCount(now, dir)
{
    global runSteps, lastStepTime, lastStepDir

    if dir != lastStepDir || now - lastStepTime > ACCEL_GAP_MS
        runSteps := 0
    runSteps += 1
    lastStepTime := now
    lastStepDir := dir
    return runSteps
}

; "send <keys> x<n>" で今回 keys を送る回数。倍率の端数はためて次に回す
SendTimes(trigger, maxFactor)
{
    global sendCarry

    count := StepCount(A_TickCount, trigger)
    if count = 1
        sendCarry := 0
    factor := ScrubFactor(count, maxFactor)
    sendCarry += factor
    n := Floor(sendCarry)
    sendCarry -= n
    if factor > 1
        Log("accel steps=" count " factor=" Round(factor, 2) " times=" n)
    return n
}

Scrub(px, maxFactor := 1)
{
    global acc, dragging, lastInput, dragStartX, dragStartY, dragMoved

    if !dragging
    {
        MouseGetPos(&dragStartX, &dragStartY)
        dragMoved := 0
        ; 手がマウスに触れてドラッグがずれたり、途中で終わったりしないようにする
        if BLOCK_MOUSE
            BlockInput("MouseMove")
        Click "Down"
        dragging := true
        Log("drag start at " dragStartX "," dragStartY)
    }

    count := StepCount(A_TickCount, px > 0 ? 1 : -1)
    factor := ScrubFactor(count, maxFactor)
    if factor > 1
        Log("accel steps=" count " factor=" Round(factor, 2))

    acc += Round(px * factor)
    lastInput := A_TickCount

    SetTimer(FlushScrub, -1)
    SetTimer(CheckRelease, 20)
}

FlushScrub()
{
    global acc, dragMoved

    ; CheckRelease が移動と dragMoved の更新の間に割り込むと、ユーザーの移動と誤認する
    Critical
    if acc = 0
        return

    MouseMove(acc, 0, 0, "R")
    dragMoved += acc
    acc := 0
}

; 押し離しを短い間隔で繰り返すとダブルクリックとみなされ、数値欄が編集状態になる。
; そのため、離してから次に押すまでが必ずダブルクリック時間を超えるようにする。
ReleaseDelay() => Max(RELEASE_MS, DllCall("GetDoubleClickTime", "UInt") + 50)

CheckRelease()
{
    global dragging, lastInput

    if !dragging
        return

    ; ボタンを押したままの間にユーザーがマウスを動かしたら、すぐ離してそのままにする
    ; （BlockMouse=1 なら動かせないので、ノブを止めたときだけ離す）
    MouseGetPos(&x, &y)
    userMoved := Abs(x - (dragStartX + dragMoved)) > 2 || Abs(y - dragStartY) > 2

    if userMoved || (A_TickCount - lastInput > ReleaseDelay())
    {
        Click "Up"
        dragging := false
        SetTimer(CheckRelease, 0)

        ; スクラブで動いた分を戻し、カーソルが数値欄から外れていかないようにする
        if !userMoved
            MouseMove(dragStartX, dragStartY, 0)
        if BLOCK_MOUSE
            BlockInput("MouseMoveOff")
        Log("drag end moved=" dragMoved " cursor was at " x "," y (userMoved ? " (moved by user)" : ""))
    }
}

GetCursorHandle()
{
    ci := Buffer(24, 0)
    NumPut("UInt", 24, ci)

    if !DllCall("GetCursorInfo", "Ptr", ci)
        return 0

    return NumGet(ci, 8, "Ptr")
}

; ホットスポットと画像の CRC から作る、起動し直しても変わらない識別子
GetCursorSignature(h := GetCursorHandle())
{
    if !h
        return ""

    ii := Buffer(32, 0) ; ICONINFO
    if !DllCall("GetIconInfo", "Ptr", h, "Ptr", ii)
        return ""

    hotX := NumGet(ii, 4, "UInt")
    hotY := NumGet(ii, 8, "UInt")
    hbmMask := NumGet(ii, 16, "Ptr")
    hbmColor := NumGet(ii, 24, "Ptr")

    sig := hotX "," hotY "_" BitmapCrc(hbmMask) "_" BitmapCrc(hbmColor)

    ; GetIconInfo が作ったビットマップは呼び出し側で解放する
    if hbmMask
        DllCall("DeleteObject", "Ptr", hbmMask)
    if hbmColor
        DllCall("DeleteObject", "Ptr", hbmColor)

    return sig
}

BitmapCrc(hbm)
{
    if !hbm
        return "none"

    bm := Buffer(32, 0) ; BITMAP
    if !DllCall("GetObject", "Ptr", hbm, "Int", bm.Size, "Ptr", bm)
        return "none"

    w := NumGet(bm, 4, "Int")
    h := NumGet(bm, 8, "Int")

    ; 内部形式はコピーされると変わりうるので、32bit トップダウンに揃えてから比べる
    bi := Buffer(44, 0) ; BITMAPINFOHEADER
    NumPut("UInt", 40, bi, 0)
    NumPut("Int", w, bi, 4)
    NumPut("Int", -h, bi, 8)
    NumPut("UShort", 1, bi, 12)
    NumPut("UShort", 32, bi, 14)

    bits := Buffer(w * h * 4, 0)
    hdc := DllCall("GetDC", "Ptr", 0, "Ptr")
    lines := DllCall("GetDIBits", "Ptr", hdc, "Ptr", hbm, "UInt", 0, "UInt", h, "Ptr", bits, "Ptr", bi, "UInt", 0)
    DllCall("ReleaseDC", "Ptr", 0, "Ptr", hdc)
    if !lines
        return "none"

    crc := DllCall("ntdll\RtlComputeCrc32", "UInt", 0, "Ptr", bits, "Int", bits.Size, "UInt")
    return Format("{}x{}-{:08X}", w, h, crc)
}
