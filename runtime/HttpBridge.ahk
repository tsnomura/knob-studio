#Requires AutoHotkey v2

; LAN から HTTP で来たアクションを、knob_rules.ini のトリガー http:<名前> のルールとして実行する。
;
;   [Http]   Port=8765 / Token=...（knob-studio で設定。Token が空なら何もしない）
;            MdnsName=hoso-ahk（任意）→ <名前>.local をこの PC の IPv4 アドレスとして LAN に知らせる
;   [Rules]  12=http:mute|*|send {Volume_Mute}   → POST http://<PC>:8765/action/mute
;            13=http:split+shuttle:jogR|*|...     → http:split を押している間のジョグ
;
; /action/<名前> は押してすぐ離す。/action/<名前>/down と /up で押す・離すを分けて送れるので、
; hold や組み合わせの前半にも使える。押している間は down を送り直してもらい（ボタンパネルは
; 0.5 秒ごと）、HTTP_HOLD_TIMEOUT_MS 届かなければ離した扱いにする（up が届かなかったとき用）。
;
; MdnsName は Android のため。Windows 標準の mDNS は <PC名>.local に答えるが、Android の
; 問い合わせ（5353 以外のポートから送り、そこへの直接の返事を待つ）には答えない。Bonjour は
; 答えるので、Bonjour に付いている dns-sd.exe で別名を登録する（<PC名> と同じ名前は衝突する）。
; 登録は dns-sd.exe が動いている間だけ有効で、ahk-http と一緒に起動・終了させる。
;
; 受け口は ahk-http.exe（knob-studio に同梱、または PATH に置く）。このスクリプトが起動・終了させ、
; アクション名を WM_COPYDATA で受け取る。コンテキスト（今のカーソル）とアプリ（アクティブウィンドウ）は
; 通常のルールと同じく決まる。[Rules.<アプリ名>] や [Default] にも書ける。
;
; ResolveKnob.ahk の後に #Include する。ResolveKnob.ahk の RULES_FILE / RULES_DIR / RULES / HELD /
; VIRTUAL_DOWN / HandleTrigger / HandleTriggerUp を使う。

; ahk-http.exe はこのタイトルのウィンドウを探す
global httpGui := Gui(, "ahk-http bridge")
global HTTP_MAGIC := 0x41484B48
global httpPid := 0
global mdnsPid := 0
; dns-sd.exe の登録のサービス名。再読み込み前のものを見分けるのにも使う
global MDNS_SERVICE := "ahk-http"
global HTTP_HOLD_TIMEOUT_MS := 1500
; 受けたがまだ処理していない [op, トリガー]（op は tap / down / up）
global httpEvents := []
; 押しているトリガー → 最後に down が届いた時刻
global httpSeen := Map()

OnMessage(0x4A, OnHttpCopyData)
StartHttpServer()
OnExit(StopHttpServer)

FindAhkHttpExe()
{
    SplitPath(A_LineFile, , &runtimeDir)
    for candidate in [runtimeDir "\..\ahk-http.exe", runtimeDir "\ahk-http.exe"]
        if FileExist(candidate)
            return candidate
    return "ahk-http.exe"
}

StartHttpServer()
{
    global httpPid, mdnsPid

    ; 再読み込み前のものが残っていれば止める（ポートやトークンが変わっているかもしれない）
    Loop 5
        if !ProcessClose("ahk-http.exe")
            break
    CloseOldMdns()

    if IniRead(RULES_FILE, "Http", "Token", "") = ""
        return
    workDir := IsSet(RULES_DIR) ? RULES_DIR : A_ScriptDir
    try
        Run('"' FindAhkHttpExe() '" "' RULES_FILE '"', workDir, "Hide", &httpPid)
    catch as e
        TrayTip("ahk-http.exe を起動できません", e.Message)

    name := RegExReplace(Trim(IniRead(RULES_FILE, "Http", "MdnsName", "")), "i)\.local$")
    if name = ""
        return
    ip := LanAddress()
    if ip = ""
    {
        TrayTip("MdnsName", "LAN の IPv4 アドレスが見つかりません")
        return
    }
    port := IniRead(RULES_FILE, "Http", "Port", 8765)
    try
        Run(Format('dns-sd.exe -P {} _http._tcp local {} {}.local {}', MDNS_SERVICE, port, name, ip), , "Hide", &mdnsPid)
    catch as e
        TrayTip("dns-sd.exe を起動できません（Bonjour が必要）", e.Message)
}

StopHttpServer(*)
{
    if httpPid
        ProcessClose(httpPid)
    if mdnsPid
        ProcessClose(mdnsPid)
}

; このスクリプトが起動した dns-sd.exe（サービス名で見分ける）を止める
CloseOldMdns()
{
    try
    {
        for proc in ComObjGet("winmgmts:").ExecQuery("SELECT ProcessId, CommandLine FROM Win32_Process WHERE Name = 'dns-sd.exe'")
            if InStr(proc.CommandLine, " -P " MDNS_SERVICE " ")
                ProcessClose(proc.ProcessId)
    }
}

; リンクローカル（169.254.*、IP が取れていない / Bluetooth など）以外の最初の IPv4 アドレス
LanAddress()
{
    for ip in SysGetIPAddresses()
        if SubStr(ip, 1, 8) != "169.254." && SubStr(ip, 1, 4) != "127."
            return ip
    return ""
}

; "<op> <名前>"（op は tap / down / up。名前だけなら tap）。
; 1 = そのトリガーを使うルールがある（実行する）、0 = 無い。up は常に 1
OnHttpCopyData(wParam, lParam, msg, hwnd)
{
    if hwnd != httpGui.Hwnd || NumGet(lParam, 0, "UPtr") != HTTP_MAGIC
        return
    text := StrGet(NumGet(lParam, A_PtrSize * 2, "Ptr"), NumGet(lParam, A_PtrSize, "UInt") // 2, "UTF-16")
    parts := StrSplit(text, " ", , 2)
    op := parts.Length = 2 ? parts[1] : "tap"
    trigger := "http:" parts[parts.Length]

    if op != "up" && !HttpRuleExists(trigger)
        return 0
    if op = "down"
        httpSeen[trigger] := A_TickCount
    ; ahk-http は返事を待っているので、実行はメッセージ処理の後に回す。
    ; down と up の順が入れ替わらないよう、届いた順に処理する
    httpEvents.Push([op, trigger])
    SetTimer(ProcessHttpEvents, -1)
    return 1
}

; trigger そのもののルールか、組み合わせの前半に使うルールがあるか
HttpRuleExists(trigger)
{
    for rule in RULES
    {
        if rule.key = trigger
            return true
        for prefix in rule.prefixes
            if prefix = trigger
                return true
    }
    return false
}

ProcessHttpEvents()
{
    while httpEvents.Length
    {
        event := httpEvents.RemoveAt(1)
        trigger := event[2]
        switch event[1]
        {
            case "tap":
                HandleTrigger(trigger)
                if HELD.Has(trigger)
                    HandleTriggerUp(trigger)
            case "down":
                ; 押している間に送り直される down は、時刻を更新するだけ
                if VIRTUAL_DOWN.Has(trigger)
                    continue
                VIRTUAL_DOWN[trigger] := true
                HandleTrigger(trigger)
                SetTimer(CheckHttpHeld, 250)
            case "up":
                HttpUp(trigger)
        }
    }
}

HttpUp(trigger)
{
    if httpSeen.Has(trigger)
        httpSeen.Delete(trigger)
    if !VIRTUAL_DOWN.Has(trigger)
        return
    VIRTUAL_DOWN.Delete(trigger)
    HandleTriggerUp(trigger)
}

; down が途切れたもの（up が届かなかった）を離す
CheckHttpHeld()
{
    stale := []
    for trigger, seen in httpSeen
        if A_TickCount - seen > HTTP_HOLD_TIMEOUT_MS
            stale.Push(trigger)
    for trigger in stale
    {
        Log(trigger " timed out")
        HttpUp(trigger)
    }
    if !httpSeen.Count
        SetTimer(CheckHttpHeld, 0)
}
