-- DaVinci Resolve で、再生ヘッドのクリップのプロパティを少しずつ変える（ボタンパネルのキーを押しながらシャトル）。
--
--   fuscript.exe -l lua tools\Resolve-Adjust.lua Tilt 10          一番上の映像クリップを 10 上へ
--   fuscript.exe -l lua tools\Resolve-Adjust.lua AudioVolume -1   再生ヘッドの音声クリップをすべて 1 dB 下げる
--
-- Pan / Tilt は、ズームした分だけ（画面の外に黒が出ない範囲）に収める。
-- 素早く続けて実行すると、読んでから書くまでの間に重なって、いくつか足されないことがある。

local property = arg and arg[1]
local delta = tonumber(arg and arg[2])

local function fail(msg)
    io.stderr:write("adjust: " .. msg .. "\n")
    os.exit(1)
end

if not property or not delta then fail("使い方: Resolve-Adjust.lua <プロパティ> <変化量>") end

local resolve = Resolve()
if not resolve then fail("Resolve に接続できない") end
local project = resolve:GetProjectManager():GetCurrentProject()
local timeline = project and project:GetCurrentTimeline()
if not timeline then fail("タイムラインが開いていない") end

local function adjust(item, limit)
    local value = (tonumber(item:GetProperty(property)) or 0) + delta
    if limit then value = math.max(-limit, math.min(limit, value)) end
    item:SetProperty(property, value)
    return value
end

if property:find("^Audio") then
    -- 再生ヘッドにある音声クリップ（どのトラックでも）
    local fps = tonumber(timeline:GetSetting("timelineFrameRate"))
    local base = math.floor(fps + 0.5)
    local h, m, s, f = timeline:GetCurrentTimecode():match("(%d+)%D(%d+)%D(%d+)%D(%d+)")
    local playhead = ((h * 60 + m) * 60 + s) * base + f
    if timeline:GetSetting("timelineDropFrameTimecode") == "1" then
        local minutes = h * 60 + m
        playhead = playhead - math.floor(base / 15) * (minutes - math.floor(minutes / 10))
    end
    local n = 0
    for t = 1, timeline:GetTrackCount("audio") do
        -- リストには __flags（数値）も入っている
        for _, item in pairs(timeline:GetItemListInTrack("audio", t) or {}) do
            if type(item) == "userdata" and item:GetStart() <= playhead and item:GetEnd() > playhead then
                print(string.format("A%d %s=%s", t, property, adjust(item)))
                n = n + 1
            end
        end
    end
    if n == 0 then fail("再生ヘッドに音声クリップがない") end
else
    -- 一番上の映像クリップ
    local item = timeline:GetCurrentVideoItem()
    if not item then fail("再生ヘッドに映像クリップがない") end
    local limit
    if property == "Pan" or property == "Tilt" then
        local zoom = tonumber(item:GetProperty(property == "Pan" and "ZoomX" or "ZoomY")) or 1
        local size = tonumber(timeline:GetSetting(property == "Pan" and "timelineResolutionWidth" or "timelineResolutionHeight"))
        limit = math.max(0, (zoom - 1) * size / 2)
    end
    print(string.format("%s=%s", property, adjust(item, limit)))
end
