#Requires AutoHotkey v2

; LAN から HTTP で来たアクションを、knob_rules.ini のトリガー http:<名前> のルールとして実行する。
;
;   [Http]   Port=8765 / Token=...（knob-studio で設定。Token が空なら何もしない）
;   [Rules]  12=http:mute|*|send {Volume_Mute}   → POST http://<PC>:8765/action/mute
;
; 受け口は ahk-http.exe（knob-studio に同梱、PATH に置く）。このスクリプトが起動・終了させ、
; アクション名を WM_COPYDATA で受け取る。コンテキストは通常のルールと同じく今のカーソルで決まる。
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

OnMessage(0x4A, OnHttpCopyData)
StartHttpServer()
OnExit(StopHttpServer)

StartHttpServer()
{
    global httpPid

    ; 再読み込み前のものが残っていれば止める（ポートやトークンが変わっているかもしれない）
    Loop 5
        if !ProcessClose("ahk-http.exe")
            break

    if IniRead(RULES_FILE, "Http", "Token", "") = ""
        return
    try
        Run('ahk-http.exe "' RULES_FILE '"', A_ScriptDir, "Hide", &httpPid)
    catch as e
        TrayTip("ahk-http.exe を起動できません", e.Message)
}

StopHttpServer(*)
{
    if httpPid
        ProcessClose(httpPid)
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
