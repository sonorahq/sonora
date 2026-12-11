members-title = 成員
members-empty = 發起或加入一起聽，即可看到誰在和你一起收聽
members-picked = 將正在播放的歌曲加入了播放佇列
members-listens-on = { $name }，正在用 { $service } 聆聽

# login
login-restoring = 正在檢查已儲存的工作階段…
login-authorizing = 正在瀏覽器中等待授權…
login-browser-confirmed = 登入完成。你可以返回 Sonora 了。
login-signed-in = 已登入為 { $name }
login-failed-title = 登入失敗
login-window-title = 登入 { $provider }
challenge-window-title = 向 { $provider } 證明你不是機器人
login-problem-region = Spotify 不會從你所在的國家/地區開啟工作階段。請從你的居住國家/地區登入，或更改 Spotify 帳號上的國家/地區。
login-problem-credentials = 你為此服務儲存的工作階段已失效。請重新登入以繼續。
login-problem-password = 伺服器不接受該使用者名稱和密碼。請檢查後重試。
login-problem-network = Sonora 無法連線到音樂服務。請檢查網路連線並重試。
login-problem-blocked = 音樂服務拒絕來自你所在網路的連線。如果你在使用 VPN，請嘗試更換伺服器或將其關閉。
login-problem-cancelled = 登入未在瀏覽器中獲得批准，或已逾時。請重新開始以完成登入。
login-problem-refused = Spotify 拒絕了登入請求。請稍等片刻後重試。
login-problem-premium = Sonora 透過 Spotify Premium 串流，而此帳號沒有 Premium。請使用 Premium 帳號登入以繼續。
login-problem-subscription = 此 Apple ID 沒有有效的訂閱。
login-subscription-check = 檢視 Apple Music
login-sign-in = 使用 { $provider } 登入
login-connect-cookies = 手動貼上 Cookies
login-cookie-open = 開啟 { $provider }
login-cookie-submit = 繼續
login-cookie-hint = 在此貼上 Cookie 請求標頭
login-cookie-step-1 = 開啟 music.youtube.com 並確保你已登入。使用無痕視窗效果最好。
login-cookie-step-2 = 按 F12，開啟網路（Network）標籤頁並重新整理頁面。
login-cookie-step-3 = 選擇任意名為「browse」或「next」的請求。
login-cookie-step-4 = 在標頭（Headers）中，找到請求標頭（Request Headers）下的 Cookie，右鍵點選並複製其值。
login-cookie-step-note = 請確保貼上完整值，包括 SAPISID 和 __Secure-3PAPISID。
login-cookie-header-title = 貼上你的 { $provider } Cookies 以完成登入
login-cookie-apple-step-3 = 選擇任意發往 { $site } 的請求。
login-cookie-apple-note = 請確保貼上完整值，包括 { $cookie }。
login-cookie-named-title = 貼上你的 { $provider } Cookie 以完成登入
login-cookie-named-hint = 在此貼上 Cookie 值
login-cookie-named-step-1 = 開啟 { $site } 並確保你已登入。
login-cookie-named-step-2 = 按 F12，在 Firefox 中開啟儲存空間（Storage）分頁，或在 Chrome 中開啟應用程式（Application）分頁。
login-cookie-named-step-3 = 展開 Cookies，選擇 { $site }，然後找到名為 { $cookie } 的 Cookie。
login-cookie-named-step-4 = 按兩下其值並複製。
login-cookie-named-note = 只需 { $cookie } 的值即可。從網路（Network）標籤頁複製的完整 Cookie 請求標頭也可以。
login-guest-title = 訪客模式
login-guest-use = 使用訪客模式
login-usage-consent = 幫助我們估算有多少人使用 Sonora。
login-device-code = 在 { $url } 輸入此代碼
login-server-title = 連線到你的 Subsonic 伺服器
login-server-detail = Navidrome、Gonic 或任意 OpenSubsonic 伺服器。
login-subsonic-hint = 適用於 Navidrome、Gonic 及其他 OpenSubsonic 伺服器。
login-server-hint = https://music.example.com
login-jellyfin-title = 連線到 Jellyfin
login-jellyfin-detail = 使用你的 Jellyfin 帳號登入。
login-quick-connect = 使用快速連線登入
login-username-hint = 使用者名稱
login-password-hint = 密碼
login-server-submit = 登入
login-account-title = 選擇一個帳號
login-account-detail = 此工作階段登入了多個 Google 帳號。請選擇 Sonora 應使用的帳號。
login-profile-title = 選擇個人資料
login-profile-detail = 此帳號有多個個人資料。請選擇 Sonora 應使用的個人資料。
login-server-pick-title = 選擇伺服器
login-server-pick-detail = 此 Plex 帳號可以使用多臺伺服器。請選擇 Sonora 應從中播放的伺服器。
login-library-title = 選擇音樂資料庫
login-library-detail = 此伺服器有多個音樂資料庫。請選擇 Sonora 應顯示的音樂資料庫。
login-choose-title = 登入 { $provider }
login-choose-detail = 選擇登入 { $provider } 的方式。
login-providers = 音樂服務
login-welcome-title = 歡迎使用 Sonora
login-welcome-detail = 你之後可以在設定中新增更多服務。
login-or = 或
login-offline-title = 離線
login-offline-use = 離線繼續
folder-empty = 這個資料夾是空的
folder-missing = 這個資料夾已不在你的音樂庫中

# album and playlist pages

# artist page
artist-eyebrow = 藝人
artist-monthly-listeners = { $count ->
    [one] { $value } 位每月聽眾
   *[other] { $value } 位每月聽眾
}
artist-followers = { $count ->
   *[other] { $value } 位追蹤者
}
artist-popular = 熱門
artist-popular-empty = 這位藝人暫無可播放內容
artist-favorite-songs = 你收藏的歌曲
artist-favorite-songs-count = { $count ->
   *[other] 收藏中有 { $count } 首歌曲
}
artist-releases = 發行作品
artist-filter-all = 全部
artist-filter-singles = 單曲
artist-filter-eps = EP
artist-playlists = 播放清單
artist-appears-on = 收錄於
album-also-like = 你可能也喜歡
album-label = ℗ { $label }

# user profile page
user-eyebrow = 個人資料
user-followers = { $count ->
    [one] { $value } 位追蹤者
   *[other] { $value } 位追蹤者
}
user-following = { $count ->
   *[other] 正在追蹤 { $value } 人
}
user-playlists = 公開播放清單
user-playlists-empty = 還沒有公開播放清單

# home page
home-quick-picks = 快速推薦
home-quick-picks-empty = 收藏幾首歌後，它們會顯示在這裡
home-recently-added = 最近新增
home-newest-releases = 最新發行
home-recently-played = 最近播放
home-most-played = 最常播放
home-favorite-albums = 收藏的專輯
home-artists = 藝人
home-collection-albums = 你音樂資料庫中的專輯

# powerbar (quick search)
powerbar-title = 快速搜尋
powerbar-open = 開啟
powerbar-song = 前往歌曲

# search page
search-placeholder = 你想聽什麼？
search-browse = 瀏覽
search-submit = 搜尋
search-open-link = 在 Sonora 中開啟連結
search-recent = 最近搜尋
search-forget = 從歷史紀錄中移除
genre-empty = 這裡暫時沒有可顯示的內容
genre-featured = 精選
search-best-match = 最相符的結果
search-no-matches = 沒有相符的結果
search-results = 結果
search-artists = 藝人
search-albums-playlists = 專輯和播放清單
search-tag = { $kind } ·
search-saved =
    { $count ->
        [one] 音樂資料庫中有 { $count } 首歌曲
       *[other] 音樂資料庫中有 { $count } 首歌曲
    }

# song page
song-eyebrow = 歌曲
song-view-album = 檢視專輯
song-about = 關於這首歌
song-album = 專輯
song-album-artist = 專輯藝人
song-released = 發行日期
song-streams = 播放次數
song-description = 說明
song-position = 位置
song-label = 唱片公司
song-popularity = 熱度
song-disc-track = 第 { $disc } 張碟，第 { $track } 首
song-track = 第 { $track } 首
song-credits = 製作人員
song-performed-by = 表演者
song-credits-performance = 演出者
song-credits-writing = 作曲與作詞
song-credits-production = 製作與工程
song-credits-sources = 來源
song-role-main-artist = 主要藝人
song-role-featured-artist = 客座藝人
song-role-performer = 演出者
song-role-remixer = 混音重製
song-role-actor = 演員
song-role-conductor = 指揮
song-role-orchestra = 管弦樂團
song-role-composer = 作曲
song-role-lyricist = 作詞
song-role-writer = 詞曲創作
song-role-arranger = 編曲
song-role-producer = 製作人
song-role-co-producer = 共同製作人
song-role-mixing-engineer = 混音工程師
song-role-mastering-engineer = 母帶後製工程師
song-role-recording-engineer = 錄音工程師
song-role-engineer = 工程師
song-role-publisher = 發行商
song-role-assistant-engineer = 助理工程師
song-role-executive-producer = 執行製作人
song-role-vocalist = 人聲
song-role-background-vocalist = 和聲
song-role-programmer = 編程
song-role-soloist = 獨奏／獨唱
song-role-choir = 合唱團
song-role-chorus-master = 合唱指導
song-role-concertmaster = 樂團首席
song-details = 流派和詳情
song-genres = 流派
song-tempo = 速度
song-moods = 情緒
song-tags = 標籤
song-language = 語言
song-content = 內容
song-explicit = 露骨內容
song-local = 本機檔案
song-clean = 乾淨版
artist-about = 關於藝人
artist-about-fallback = 探索這位藝人的熱門歌曲和發行作品。
artist-about-open = 前往藝人
song-copyright = © { $notice }
track-row-name = { $title }，{ $artists }

# tags
tags-edit-title = 編輯標籤
tags-sheet-song = 歌曲
tags-sheet-album = 專輯
tags-sheet-details = 詳情
tags-title = 標題
tags-artist = 藝人
tags-artists = 藝人
tags-add-artist = 新增藝人
tags-remove-artist = 移除此藝人
tags-track = 歌曲編號
tags-track-total = 發行歌曲總數
tags-disc = 碟片編號
tags-disc-total = 發行碟片總數
tags-album = 專輯
tags-album-artist = 專輯藝人
tags-year = 年份
tags-genre = 流派
tags-composer = 作曲家
tags-publisher = 發行商
tags-isrc = ISRC
tags-comment = 備註
tags-keep-dates = 保留檔案日期
# New releases and radio
release-countdown-heading = 發行倒數
release-countdown-left = 距離發行還有 { $days } 天 { $hours } 小時 { $minutes } 分 { $seconds } 秒
release-countdown-days = { $count ->
   *[other] 天
}
release-countdown-hours = { $count ->
   *[other] 小時
}
release-countdown-minutes = { $count ->
   *[other] 分
}
release-countdown-seconds = { $count ->
   *[other] 秒
}
album-more-by = 更多 { $artist } 的作品
album-similar-artists = 相似藝人
album-disc = 第 { $number } 張光碟
album-disc-work = 第 { $number } 張 · { $work }
album-other-tracks = 其他曲目
powerbar-queue = 播放佇列
search-songs-stations = 歌曲與電台
tags-album-artists = 專輯藝人
releases-eyebrow = 來自你追蹤的藝人
releases-checking = 正在檢查藝人…{ $done } / { $total }
releases-filters = 發行類型
releases-filter-albums = 專輯
releases-filter-singles = 單曲與 EP
releases-filter-compilations = 合輯
releases-filter-appears-on = 參與作品
releases-empty = 你追蹤的藝人在這段期間沒有發行作品。
releases-no-artists = 追蹤藝人，即可在此查看他們的最新作品。
releases-filtered = 沒有符合這些類型的作品。
releases-not-loaded = 無法載入最新發行作品。
releases-load-more = 載入更多
releases-this-week = 本週
releases-last-week = 上週
releases-month = { $month ->
    [1] 1 月
    [2] 2 月
    [3] 3 月
    [4] 4 月
    [5] 5 月
    [6] 6 月
    [7] 7 月
    [8] 8 月
    [9] 9 月
    [10] 10 月
    [11] 11 月
   *[12] 12 月
}
releases-month-year = { $year } 年 { releases-month }
releases-unsupported = 此服務尚未支援最新發行功能。
releases-guest = 訪客模式無法使用最新發行功能。請先登入，Sonora 才能得知你追蹤了哪些藝人。
releases-offline = 請重新連線以完成載入最新發行作品。
releases-incomplete = 無法載入部分藝人的作品。
song-fans = 粉絲
song-fans-boards = 粉絲排行榜
song-fans-top = 最常聽
song-fans-first = 初期最常聽
song-fans-top-caption = 播放次數最多
song-fans-first-caption = 發行後前 { $days ->
   *[other] { $days } 天
} 內播放次數最多
song-fan-plays = { $count ->
   *[other] { $shown } 次播放
}

