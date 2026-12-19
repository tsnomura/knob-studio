#Requires AutoHotkey v2

; トリガー名の定義は src/ahk.rs と一致していることを cargo test で検証する。

global SHUTTLE_BUTTONS := ["shuttle:b1", "shuttle:b2", "shuttle:b3", "shuttle:b4", "shuttle:b5"]
global SHUTTLE_JOG_R := "shuttle:jogR"
global SHUTTLE_JOG_L := "shuttle:jogL"
global SHUTTLE_RING_R := "shuttle:ringR"
global SHUTTLE_RING_L := "shuttle:ringL"
global SHUTTLE_RING_0 := "shuttle:ring0"
global SHUTTLE_RING_R_POSITIONS := ["shuttle:ringR1", "shuttle:ringR2", "shuttle:ringR3", "shuttle:ringR4", "shuttle:ringR5", "shuttle:ringR6", "shuttle:ringR7"]
global SHUTTLE_RING_L_POSITIONS := ["shuttle:ringL1", "shuttle:ringL2", "shuttle:ringL3", "shuttle:ringL4", "shuttle:ringL5", "shuttle:ringL6", "shuttle:ringL7"]

; Contour ShuttleXpress（VID 0B33 / PID 0020）の操作を、knob_rules.ini のトリガーとして実行する。
; Raw Input で直接読むので、純正ソフト（Contour Multimedia Controller）は入れない。
;
;   shuttle:b1 〜 shuttle:b5      ボタン（左から）。押す・離すがあるので hold も使える
;   shuttle:jogR / shuttle:jogL   ジョグ（内側のダイヤル）を右 / 左に 1 クリック
;   shuttle:ringR / shuttle:ringL シャトル（外側のリング）を右 / 左に傾けている間くり返す。
;                                 傾けるほど速い（1 段目 ShuttleSlowMs 〜 7 段目 ShuttleFastMs 間隔）
;   shuttle:ringR1 〜 ringR7, shuttle:ringL1 〜 ringL7
;                                 リングがその位置にある間、押している扱い（hold も使える）
;   shuttle:ring0                 リングが中央に戻ったとき
;
;   [Settings] ShuttleSlowMs=400 / ShuttleFastMs=30
;   [Rules]    20=shuttle:jogR|scrub|scrub 5 x4
;              21=shuttle:b1+shuttle:jogR|*|send {Right}
;
; jog / ringR / ringL / ring0 には離す合図がないので、hold は押してすぐ離すだけになる。
; ringR と ringR3 のように両方にルールがあれば、両方とも実行する。
; ボタン（または HTTP のキー）を押している間は、リングの位置（ringR1〜7, ringL1〜7）は
; その組み合わせのルールにだけ使う（ボタン＋リングでトリム、リングだけで再生、のように分けられる）。
; ring0 は止めるのに使うので常に送る。
;
; ResolveKnob.ahk の後に #Include する。ResolveKnob.ahk の RULES_FILE / HELD / VIRTUAL_DOWN /
; HandleTrigger / HandleTriggerUp を使う。
;
; レポートは 6 バイト（Windows が先頭にレポート ID 0 を付ける）:
;   [1] リング -7〜+7（符号付き）  [2] ジョグ 0〜255 の回転カウンター
;   [4] ボタン 1〜4 = 0x10〜0x80   [5] ボタン 5 = 0x01

global SHUTTLE_SLOW_MS := Integer(IniRead(RULES_FILE, "Settings", "ShuttleSlowMs", 400))
global SHUTTLE_FAST_MS := Integer(IniRead(RULES_FILE, "Settings", "ShuttleFastMs", 30))
; リングの位置のルールで送るキーの間隔
global SHUTTLE_KEY_DELAY_MS := Integer(IniRead(RULES_FILE, "Settings", "ShuttleKeyDelayMs", 40))

global shuttleGui := Gui(, "shuttle bridge")
; hDevice → ShuttleXpress かどうか
global shuttleDevices := Map()
; 受けたがまだ処理していないレポート [リング, ジョグ, ボタン]。ジョグ -1 は抜かれた
global shuttleReports := []
; 前回の状態（ジョグ -1 はまだ受けていない）
global shuttleJog := -1
global shuttleRing := 0
global shuttleButtons := 0

RegisterShuttle()

RegisterShuttle()
{
    ; Consumer Control（UsagePage 0x0C / Usage 0x01）を、前面でなくても受ける。
    ; RIDEV_INPUTSINK | RIDEV_DEVNOTIFY
    rid := Buffer(8 + A_PtrSize, 0)
    NumPut("UShort", 0x0C, "UShort", 0x01, "UInt", 0x2100, "Ptr", shuttleGui.Hwnd, rid)
    if !DllCall("RegisterRawInputDevices", "Ptr", rid, "UInt", 1, "UInt", rid.Size)
        TrayTip("ShuttleXpress", "Raw Input を登録できません (" A_LastError ")")
    OnMessage(0x00FF, OnShuttleInput)
    OnMessage(0x00FE, OnShuttleDeviceChange)
}

OnShuttleInput(wParam, lParam, msg, hwnd)
{
    if hwnd != shuttleGui.Hwnd
        return
    header := 8 + 2 * A_PtrSize
    size := 0
    DllCall("GetRawInputData", "Ptr", lParam, "UInt", 0x10000003, "Ptr", 0, "UInt*", &size, "UInt", header)
    buf := Buffer(size)
    if DllCall("GetRawInputData", "Ptr", lParam, "UInt", 0x10000003, "Ptr", buf, "UInt*", &size, "UInt", header) != size
        return
    ; RIM_TYPEHID
    if NumGet(buf, 0, "UInt") != 2 || !IsShuttle(NumGet(buf, 8, "Ptr"))
        return
    sizeHid := NumGet(buf, header, "UInt")
    if sizeHid < 6
        return
    Loop NumGet(buf, header + 4, "UInt")
    {
        p := header + 8 + (A_Index - 1) * sizeHid
        buttons := NumGet(buf, p + 4, "UChar") >> 4 | (NumGet(buf, p + 5, "UChar") & 1) << 4
        shuttleReports.Push([NumGet(buf, p + 1, "Char"), NumGet(buf, p + 2, "UChar"), buttons])
    }
    SetTimer(ProcessShuttleReports, -1)
}

; 抜かれたら、押していたボタンとリングを離した扱いにする
OnShuttleDeviceChange(wParam, lParam, msg, hwnd)
{
    ; GIDC_REMOVAL
    if hwnd != shuttleGui.Hwnd || wParam != 2 || !shuttleDevices.Has(lParam)
        return
    if shuttleDevices.Delete(lParam)
    {
        shuttleReports.Push([0, -1, 0])
        SetTimer(ProcessShuttleReports, -1)
    }
}

IsShuttle(hDev)
{
    if !shuttleDevices.Has(hDev)
    {
        ; RIDI_DEVICENAME
        n := 0
        DllCall("GetRawInputDeviceInfo", "Ptr", hDev, "UInt", 0x20000007, "Ptr", 0, "UInt*", &n)
        name := Buffer(n * 2 + 2, 0)
        DllCall("GetRawInputDeviceInfo", "Ptr", hDev, "UInt", 0x20000007, "Ptr", name, "UInt*", &n)
        shuttleDevices[hDev] := InStr(StrGet(name, "UTF-16"), "VID_0B33&PID_0020") > 0
    }
    return shuttleDevices[hDev]
}

ProcessShuttleReports()
{
    global shuttleJog, shuttleButtons

    while shuttleReports.Length
    {
        report := shuttleReports.RemoveAt(1)
        ring := report[1], jog := report[2], buttons := report[3]
        gone := jog < 0
        changed := buttons ^ shuttleButtons

        ; 押したボタンを先に（hold で押す修飾を付けてからジョグを送る）
        Loop 5
            if (changed & buttons) >> (A_Index - 1) & 1
                ShuttleDown(SHUTTLE_BUTTONS[A_Index])

        if gone
            shuttleJog := -1
        else
        {
            if shuttleJog >= 0
            {
                ; カウンターは 255 と 0 の間で一周する
                d := Mod(jog - shuttleJog + 384, 256) - 128
                Loop Abs(d)
                    ShuttleTap(d > 0 ? SHUTTLE_JOG_R : SHUTTLE_JOG_L)
            }
            shuttleJog := jog
        }

        if ring != shuttleRing
            ShuttleRingChanged(ring, gone)

        Loop 5
            if (changed & shuttleButtons) >> (A_Index - 1) & 1
                ShuttleUp(SHUTTLE_BUTTONS[A_Index])
        shuttleButtons := buttons
    }
}

ShuttleRingChanged(ring, gone)
{
    global shuttleRing

    old := shuttleRing
    shuttleRing := ring
    if old != 0
        ShuttleUp(RingPosition(old))
    if ring = 0
    {
        SetTimer(RepeatShuttleRing, 0)
        if !gone
            ShuttleTap(SHUTTLE_RING_0)
        return
    }
    position := RingPosition(ring)
    ; 回している途中の位置は飛ばす（後ろにもう次の位置が届いている）
    fire := !RingMovesOn() && (!VirtualKeyDown() || HasComboRule(position))
    ; Resolve は L を一度に何回も送ると取りこぼすので、1 キーずつ間を空ける
    SendMode("Event")
    SetKeyDelay(SHUTTLE_KEY_DELAY_MS, 10)
    ShuttleDown(position, fire)
    SendMode("Input")
    ; 中央から出たときと向きが変わったときはすぐ 1 回。以後は位置に応じた間隔でくり返す
    if old = 0 || (old > 0) != (ring > 0)
        RepeatShuttleRing()
    SetTimer(RepeatShuttleRing, RingInterval(Abs(ring)))
}

RingPosition(ring) => (ring > 0 ? SHUTTLE_RING_R_POSITIONS : SHUTTLE_RING_L_POSITIONS)[Abs(ring)]

; 1 段目 SHUTTLE_SLOW_MS から 7 段目 SHUTTLE_FAST_MS まで等比で短くする
RingInterval(step) => Round(SHUTTLE_SLOW_MS * (SHUTTLE_FAST_MS / SHUTTLE_SLOW_MS) ** ((step - 1) / 6))

RepeatShuttleRing()
{
    if shuttleRing != 0
        ShuttleTap(shuttleRing > 0 ? SHUTTLE_RING_R : SHUTTLE_RING_L)
}

RingMovesOn()
{
    for report in shuttleReports
        if report[1] != shuttleRing
            return true
    return false
}

; ボタンか、HTTP のキー（http:split など）を押しているか。
; ここでは前の位置を離し、新しい位置はまだ押していないので、リングの位置は VIRTUAL_DOWN に無い
VirtualKeyDown() => VIRTUAL_DOWN.Count > 0

; 今押しているものとの組み合わせで trigger のルールがあるか
HasComboRule(trigger)
{
    for rule in RULES
        if rule.key = trigger && rule.prefixes.Length && PrefixesDown(rule.prefixes)
            return true
    return false
}

; fire が false なら、押している状態だけ記録する（組み合わせの前半には使える）
ShuttleDown(trigger, fire := true)
{
    VIRTUAL_DOWN[trigger] := true
    if fire
        HandleTrigger(trigger)
}

ShuttleUp(trigger)
{
    if VIRTUAL_DOWN.Has(trigger)
        VIRTUAL_DOWN.Delete(trigger)
    HandleTriggerUp(trigger)
}

; 離す合図のない操作。hold のルールなら押してすぐ離す
ShuttleTap(trigger)
{
    HandleTrigger(trigger)
    if HELD.Has(trigger)
        HandleTriggerUp(trigger)
}
