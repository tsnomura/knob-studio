-- DaVinci Resolve の Edit ページで、Speed Editor の CLOSE UP をまねる。
-- 再生ヘッドの映像クリップを、再生ヘッドから SECONDS 秒ぶん（映像だけ）すぐ上のトラックの同じ時刻に置き、
-- ZOOM 倍にする。上のトラックが空いていなければ、空いている上のトラックか、新しいトラックに置く。
--
--   "C:\Program Files\Blackmagic Design\DaVinci Resolve\fuscript.exe" -l lua tools\Resolve-CloseUp.lua [秒] [倍率]
--
-- Resolve Studio で、Preferences > System > General > External scripting using が Local のときに動く。

local SECONDS = tonumber(arg and arg[1]) or 5
local ZOOM = tonumber(arg and arg[2]) or 2

local function fail(msg)
    io.stderr:write("close up: " .. msg .. "\n")
    os.exit(1)
end

local resolve = Resolve()
if not resolve then fail("Resolve に接続できない") end
local project = resolve:GetProjectManager():GetCurrentProject()
local timeline = project and project:GetCurrentTimeline()
if not timeline then fail("タイムラインが開いていない") end

-- タイムコード → タイムラインのフレーム（ドロップフレームにも対応）
local fps = tonumber(timeline:GetSetting("timelineFrameRate"))
local base = math.floor(fps + 0.5)
local drop = timeline:GetSetting("timelineDropFrameTimecode") == "1"
local function frames(tc)
    local h, m, s, f = tc:match("(%d+)%D(%d+)%D(%d+)%D(%d+)")
    if not h then fail("タイムコードが読めない: " .. tostring(tc)) end
    h, m, s, f = tonumber(h), tonumber(m), tonumber(s), tonumber(f)
    local n = ((h * 60 + m) * 60 + s) * base + f
    if drop then
        local d = math.floor(base / 15) -- 29.97 なら 2、59.94 なら 4
        local minutes = h * 60 + m
        n = n - d * (minutes - math.floor(minutes / 10))
    end
    return n
end

local tc = timeline:GetCurrentTimecode()
local playhead = frames(tc)
local item = timeline:GetCurrentVideoItem()
if not item then fail("再生ヘッドに映像クリップがない") end
local media = item:GetMediaPoolItem()
if not media then fail("メディアプールのクリップでない（タイトルや生成クリップ）") end

-- 置く範囲（タイムライン）と、素材の範囲。素材の終わりで切る
local length = math.floor(SECONDS * fps + 0.5)
local source = item:GetLeftOffset() + (playhead - item:GetStart())
local sourceFrames = tonumber(media:GetClipProperty("Frames"))
if sourceFrames then length = math.min(length, sourceFrames - source) end
if length <= 0 then fail("素材の終わりにいる") end
local from, to = playhead, playhead + length

local function free(track)
    -- リストには __flags（数値）も入っている
    for _, other in pairs(timeline:GetItemListInTrack("video", track) or {}) do
        if type(other) == "userdata" and other:GetStart() < to and other:GetEnd() > from then return false end
    end
    return true
end

local track
local count = timeline:GetTrackCount("video")
for t = item:GetTrackTypeAndIndex()[2] + 1, count do
    if free(t) then track = t; break end
end
if not track then
    if not timeline:AddTrack("video") then fail("トラックを足せない") end
    track = count + 1
end

local placed = project:GetMediaPool():AppendToTimeline({ {
    mediaPoolItem = media,
    startFrame = source,
    endFrame = source + length, -- このフレームは含まない
    mediaType = 1, -- 映像だけ
    trackIndex = track,
    recordFrame = from,
} })
local close = placed and placed[1]
if not close then fail("置けない") end
close:SetProperty("ZoomX", ZOOM)
close:SetProperty("ZoomY", ZOOM)
-- 置くと再生ヘッドが動くことがあるので戻す
timeline:SetCurrentTimecode(tc)
print(string.format("close up: V%d %s %d frames x%s", track, tc, close:GetDuration(), ZOOM))
