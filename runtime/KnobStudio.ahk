; Knob Studio の AutoHotkey ランタイム（ノブルール・HTTP ブリッジ・ShuttleXpress ブリッジ）。
;
; 単体起動（推奨・knob-studio の「起動」ボタンもこれを使う）:
;   AutoHotkey64.exe KnobStudio.ahk "C:\path\to\knob_rules.ini"
;   （引数を省くと、このスクリプトと同じフォルダーの knob_rules.ini を使う）
;
; 個人の main.ahk に同居させる場合:
;   global RULES_FILE := A_ScriptDir "\knob_rules.ini"
;   #Include <この KnobStudio.ahk のパス>

#Requires AutoHotkey v2

#Include "%A_LineFile%\..\ResolveKnob.ahk"
#Include "%A_LineFile%\..\HttpBridge.ahk"
#Include "%A_LineFile%\..\ShuttleBridge.ahk"
