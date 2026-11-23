#Requires AutoHotkey v2

; LAN から HTTP で来たアクションを、knob_rules.ini のトリガー http:<名前> のルールとして実行する。
;
;   [Http]   Port=8765 / Token=...（knob-studio で設定。Token が空なら何もしない）
;            MdnsName=hoso-ahk（任意）→ <名前>.local をこの PC の IPv4 アドレスとして LAN に知らせる
;   [Rules]  12=http:mute|*|send {Volume_Mute}   → POST http://<PC>:8765/action/mute
;
; MdnsName は Android のため。Windows 標準の mDNS は <PC名>.local に答えるが、Android の
; 問い合わせ（5353 以外のポートから送り、そこへの直接の返事を待つ）には答えない。Bonjour は
; 答えるので、Bonjour に付いている dns-sd.exe で別名を登録する（<PC名> と同じ名前は衝突する）。
; 登録は dns-sd.exe が動いている間だけ有効で、ahk-http と一緒に起動・終了させる。
;
; 受け口は ahk-http.exe（knob-studio に同梱、PATH に置く）。このスクリプトが起動・終了させ、
; アクション名を WM_COPYDATA で受け取る。コンテキスト（今のカーソル）とアプリ（アクティブウィンドウ）は
; 通常のルールと同じく決まる。[Rules.<アプリ名>] や [Default] にも書ける。
;
; ResolveKnob.ahk の後に #Include する。ResolveKnob.ahk の RULES_FILE / RULES / HandleTrigger を使う。
; ResolveKnob.ahk の LoadRules では、http: のトリガーをホットキーにしないこと:
;       triggers[key] := true
;   を
;       if InStr(key, "http:") != 1
;           triggers[key] := true
;   にする。

; ahk-http.exe はこのタイトルのウィンドウを探す
global httpGui := Gui(, "ahk-http bridge")
global HTTP_MAGIC := 0x41484B48
global httpPid := 0
global mdnsPid := 0
; dns-sd.exe の登録のサービス名。再読み込み前のものを見分けるのにも使う
global MDNS_SERVICE := "ahk-http"

OnMessage(0x4A, OnHttpCopyData)
StartHttpServer()
OnExit(StopHttpServer)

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
    try
        Run('ahk-http.exe "' RULES_FILE '"', A_ScriptDir, "Hide", &httpPid)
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

; 1 = ルールがある（実行する）、0 = 無い
OnHttpCopyData(wParam, lParam, msg, hwnd)
{
    if hwnd != httpGui.Hwnd || NumGet(lParam, 0, "UPtr") != HTTP_MAGIC
        return
    name := StrGet(NumGet(lParam, A_PtrSize * 2, "Ptr"), NumGet(lParam, A_PtrSize, "UInt") // 2, "UTF-16")
    trigger := "http:" name

    for rule in RULES
    {
        ; HTTP には離す合図がないので hold は実行しない
        if rule.key = trigger && rule.kind != "hold"
        {
            ; ahk-http は返事を待っているので、実行はメッセージ処理の後に回す
            SetTimer(() => HandleTrigger(trigger), -1)
            return 1
        }
    }
    return 0
}
