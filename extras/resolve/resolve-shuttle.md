# ShuttleXpress で DaVinci Resolve のトリム（Edit ページ）

Speed Editor の「ボタンを押しながらジョグ」でトリムする操作を、Contour ShuttleXpress で行う。
入力は `ShuttleBridge.ahk` が読み、`knob_rules.ini` の `[Rules.resolve]` のルールで動く。
`ShuttleBridge.ahk` は knob-studio が `knob_rules.ini` を保存するときに、その隣に書き出す（git には入れない）。

## ボタン

Speed Editor の右側（SOURCE / TIMELINE とトリムのキー）に合わせている。
TRIM OUT と SLIDE はボタンパネル（ahk-http の `/panel`）にあり、同じキーを送る。

| ボタン | モード | Resolve のコマンド | キー |
|---|---|---|---|
| b1 | SOURCE（ジョグ・シャトルでソースビューアを動かす） | Source Viewer をアクティブに | `Ctrl+3`（既定） |
| b2 | ROLL | Select Nearest Edit to Roll | `Ctrl+Alt+Shift+F2` |
| b3 | TRIM IN（後ろのクリップの頭） | Select Nearest Edit to Ripple In | `Ctrl+Alt+Shift+F3` |
| b4 | SLIP | Select Nearest Clip to Slip | `Ctrl+Alt+Shift+F4` |
| b5 | TIMELINE（ジョグ・シャトルでタイムラインを動かす） | Timeline をアクティブに | `Ctrl+4`（既定） |
| パネル TRIM OUT | TRIM OUT（前のクリップの末尾） | Select Nearest Edit to Ripple Out | `Ctrl+Alt+Shift+F1` |
| パネル ROLL 2度押し | SLIDE | Select Nearest Clip to Slide | `Ctrl+Alt+Shift+F5` |

- b2〜b4（パネルのトリムのキー）を押す: 再生ヘッドに一番近い編集点（クリップ）を選び、トリムモードにする
- 押したままジョグ: `.` / `,` で 1 フレーム
- 押したままリング: `Shift+.` / `Shift+,` をくり返す（傾けるほど速い）
- ボタンなしでジョグ: `Right` / `Left` でフレーム送り
- ボタンなしでリング（シャトル）: 傾けた位置で再生速度が決まる。位置 n で `k` のあと `l`（左は `j`）を n 回。
  中央に戻すと `k` で止まる。`L` は押すたびに速くなるので、毎回 `k` で止めてから押し直す。
  一度に送ると Resolve が取りこぼす（偶数段で止まる）ので、ShuttleBridge.ahk は 1 キーずつ
  `[Settings] ShuttleKeyDelayMs`（既定 40）空けて送り、回している途中で通り過ぎた段は送らない
- 離してもトリムモードのまま（選択モードは `A`）

ボタンを押している間、リングの位置（`ringR1`〜`ringR7` / `ringL1`〜`ringL7`）は ShuttleBridge.ahk が
ボタンとの組み合わせのルールにだけ使うので、トリム中に再生が始まることはない。

`T`→`V`→`U` や `S` でも同じことはできるが、`V` は前回の編集点の種類を覚えていて、`U`（前の末尾→両方→後ろの頭）と
`S`（スリップ ⇄ スライド）は切り替え式なので、押す回数が状態で変わる。Select Nearest の各コマンドは状態に関係なく決まる
（マニュアル Chapter 51「Commands to Make Selections and Trim」）。

## Resolve の設定

これらのコマンドには既定のキーがない。Keyboard Customization（`Ctrl+Alt+K`）で上の表のキーを割り当てて保存する。
確認:

```powershell
powershell -ExecutionPolicy Bypass -File tools\Test-ResolveKeys.ps1
```

5 つとも OK なら揃っている。NG なら何をどこに割り当てるかを表示する（Resolve の設定は書き換えない）。
別の PC へは、Keyboard Customization の Export / Import Preset で持っていくこともできる。

## knob_rules.ini

```ini
[Apps]
resolve=Resolve.exe

[Rules.resolve]
1=shuttle:b1|*|send ^3
2=shuttle:b2|*|send ^!+{F2}
3=shuttle:b3|*|send ^!+{F3}
4=shuttle:b4|*|send ^!+{F4}
5=shuttle:b5|*|send ^4
6=shuttle:b2+shuttle:jogR|*|send .
7=shuttle:b2+shuttle:jogL|*|send ,
; b3, b4 も同じ（8〜11）
12=shuttle:b2+shuttle:ringR|*|send +.
13=shuttle:b2+shuttle:ringL|*|send +,
; b3, b4 も同じ（14〜17）
; パネルのトリムのキーも同じ（http:trimOut+shuttle:jogR など）
18=shuttle:jogR|*|send {Right}
19=shuttle:jogL|*|send {Left}
20=shuttle:ringR1|*|send kl
21=shuttle:ringR2|*|send kll
; ringR3〜ringR7 も同じ（l を位置の数だけ）、ringL1〜ringL7 は j
34=shuttle:ring0|*|send k
```

（実際のファイルでは、パネルの組み合わせのルールが `shuttle:jogR` の前に入るので番号はずれる。）

組み合わせのルールは、ボタンなしの `shuttle:jogR` より前に書く（上から最初に一致したものを使う）。
