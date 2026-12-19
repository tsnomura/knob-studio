# DaVinci Resolve のキー割り当てに、ShuttleXpress のトリム用ルール（docs/resolve-shuttle.md）が
# 前提とするキーがあるかを調べる。Resolve の設定は読むだけで、書き換えない。
#
#   powershell -ExecutionPolicy Bypass -File tools\Test-ResolveKeys.ps1
#   powershell -ExecutionPolicy Bypass -File tools\Test-ResolveKeys.ps1 -Dump keys.tsv   # 全コマンドを書き出す
#
# 設定は %APPDATA%\Blackmagic Design\DaVinci Resolve\Preferences\keyboard.preset.xml の
# PresetListBA（16 進）。中身はビッグエンディアンで、
#   [1][1][名前] [?][?] [コマンド数] { [コマンド名] [キー数] { [押す数] { [キー] } } }
# 文字列は [バイト数][UTF-16BE]。キーは Qt の値（上位が修飾、下位がキーコード）。
# Resolve で Keyboard Customization を保存すると更新される。

param(
    [string]$Preset = "$env:APPDATA\Blackmagic Design\DaVinci Resolve\Preferences\keyboard.preset.xml",
    [string]$Dump
)

$Expected = [ordered]@{
    trimSelectNearestEditToRippleOut = 'Ctrl+Alt+Shift+F1'
    trimSelectNearestEditToRoll      = 'Ctrl+Alt+Shift+F2'
    trimSelectNearestEditToRippleIn  = 'Ctrl+Alt+Shift+F3'
    trimSelectNearestClipToSlip      = 'Ctrl+Alt+Shift+F4'
    trimSelectNearestClipToSlide     = 'Ctrl+Alt+Shift+F5'
}

$hex = ([xml](Get-Content $Preset -Raw -Encoding UTF8)).SmKeyboardPresetList.PresetListBA
$b = [byte[]]::new($hex.Length / 2)
for ($i = 0; $i -lt $b.Length; $i++) { $b[$i] = [Convert]::ToByte($hex.Substring($i * 2, 2), 16) }
$script:p = 0

function Read-U32 {
    $script:p += 4
    # バイトのままシフトすると 8 ビットで切れるので、先に uint32 にする
    [uint32](([uint32]$b[$p - 4] -shl 24) -bor ([uint32]$b[$p - 3] -shl 16) -bor ([uint32]$b[$p - 2] -shl 8) -bor [uint32]$b[$p - 1])
}

function Read-Str {
    $n = Read-U32
    $s = [Text.Encoding]::BigEndianUnicode.GetString($b, $p, $n)
    $script:p += $n
    $s
}

function Format-Key([uint32]$k) {
    $m = ''
    if ($k -band 0x04000000) { $m += 'Ctrl+' }
    if ($k -band 0x08000000) { $m += 'Alt+' }
    if ($k -band 0x02000000) { $m += 'Shift+' }
    if ($k -band 0x10000000) { $m += 'Meta+' }
    if ($k -band 0x20000000) { $m += 'Num' }
    $c = [int]($k -band 0x01FFFFFF)
    $names = @{
        0x01000000 = 'Esc'; 0x01000001 = 'Tab'; 0x01000003 = 'Backspace'; 0x01000004 = 'Enter'; 0x01000005 = 'Enter'
        0x01000006 = 'Ins'; 0x01000007 = 'Del'; 0x01000010 = 'Home'; 0x01000011 = 'End'; 0x01000012 = 'Left'
        0x01000013 = 'Up'; 0x01000014 = 'Right'; 0x01000015 = 'Down'; 0x01000016 = 'PgUp'; 0x01000017 = 'PgDn'; 0x20 = 'Space'
    }
    if ($names.ContainsKey($c)) { $n = $names[$c] }
    elseif ($c -ge 0x01000030 -and $c -le 0x01000052) { $n = 'F' + ($c - 0x0100002F) }
    elseif ($c -lt 0x80) { $n = [string][char]$c }
    else { $n = '0x{0:X}' -f $c }
    $m + $n
}

Read-U32 | Out-Null; Read-U32 | Out-Null
$presetName = Read-Str
Read-U32 | Out-Null; Read-U32 | Out-Null
$keys = @{}
$count = Read-U32
for ($e = 0; $e -lt $count; $e++) {
    $name = Read-Str
    $keys[$name] = @(for ($k = Read-U32; $k -gt 0; $k--) {
        $n = Read-U32
        (1..$n | ForEach-Object { Format-Key (Read-U32) }) -join ' '
    })
}

if ($Dump) {
    $keys.GetEnumerator() | Sort-Object Name | ForEach-Object { "{0}`t{1}" -f $_.Name, ($_.Value -join ' / ') } |
        Set-Content $Dump -Encoding UTF8
}

"プリセット: $presetName（$count コマンド）"
$ok = $true
foreach ($cmd in $Expected.Keys) {
    $want = $Expected[$cmd]
    $have = if ($keys.ContainsKey($cmd)) { $keys[$cmd] } else { @() }
    $users = @($keys.GetEnumerator() | Where-Object { $_.Name -ne $cmd -and $_.Value -contains $want } | ForEach-Object Name)
    if ($have -contains $want -and $users.Count -eq 0) {
        "  OK  $cmd = $want"
    } else {
        $ok = $false
        $note = if ($have) { "今は $($have -join ' / ')" } else { '割り当てなし' }
        if ($users) { $note += "、$want は $($users -join ', ') にも使われている" }
        "  NG  $cmd に $want を割り当てる（$note）"
    }
}
if (!$ok) {
    'Resolve の Keyboard Customization（Ctrl+Alt+K）で割り当てて保存し、もう一度実行してください。'
    exit 1
}
