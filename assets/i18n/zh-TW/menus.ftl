# track menu
menu-new-playlist = 新增播放清單
menu-new-folder = 新增資料夾
menu-import-playlist = 匯入播放清單…
menu-no-playlists = 沒有播放清單
menu-search-playlists = 搜尋播放清單
menu-search-folders = 搜尋資料夾
menu-save-library = 音樂資料庫
menu-add-to-library = 新增到收藏
menu-remove-from-library = 從收藏中移除
menu-remove-tracks-from-playlist = { $count ->
    [one] 從播放清單中移除 { $count } 首歌曲
   *[other] 從播放清單中移除 { $count } 首歌曲
}
menu-remove-tracks-from-history = { $count ->
    [one] 從歷史紀錄中移除 { $count } 首歌曲
   *[other] 從歷史紀錄中移除 { $count } 首歌曲
}
menu-download = 下載
menu-remove-download = 移除下載
menu-downloading = 正在下載。點選停止
menu-start-radio = 開啟電台
menu-repost = 轉發
menu-unrepost = 取消轉發
menu-go-to-album = 前往專輯
menu-go-to-artist = 前往藝人
menu-go-to-folder = 前往資料夾
menu-move-to-folder = 移至資料夾
menu-folder-top = 不放入資料夾
menu-view-details = 檢視詳情
menu-copy-link = 複製連結
menu-select-all = 全選
menu-remove-from-queue = 從播放佇列中移除
menu-export-playlist = 匯出播放清單…
menu-add-playlist-to-library = 新增到音樂資料庫
menu-remove-playlist-from-library = 從音樂資料庫中移除
menu-make-playlist-public = 設為公開
menu-make-playlist-private = 設為私密
menu-play-artist = 播放藝人
menu-play-album = 播放專輯
menu-play-playlist = 播放播放清單

# playlist editor
menu-copy-link-none = 此項沒有可分享的連結
menu-copy-link-local = 本機藝人和播放清單沒有連結
menu-play-next = { $count ->
    [1] 下一首播放
    [one] 下一首播放 { $count } 首歌曲
   *[other] 下一首播放 { $count } 首歌曲
}
menu-add-to-queue = { $count ->
    [1] 新增到播放佇列
    [one] 將 { $count } 首歌曲新增到播放佇列
   *[other] 將 { $count } 首歌曲新增到播放佇列
}
menu-play-last = { $count ->
    [1] 最後播放
    [one] 最後播放 { $count } 首歌曲
   *[other] 最後播放 { $count } 首歌曲
}
menu-delete-track-files = { $count ->
    [1] 刪除歌曲檔案
   *[other] 刪除 { $count } 個歌曲檔案
}
menu-add-to-playlist = { $count ->
    [1] 新增到播放清單
   *[other] 將 { $count } 首歌曲新增到播放清單
}

# smart rules
smart-rules-create-title = 新增智慧播放清單
smart-rules-edit-title = 智慧規則
smart-rules-loading = 正在從伺服器讀取規則…
smart-rules-saving = 正在儲存…
smart-rules-failed-title = 無法讀取規則
smart-rules-match-all = 滿足全部
smart-rules-match-any = 滿足任一
smart-rules-match-toggle = 滿足以下全部規則，或其中任一規則
smart-rules-of-following = 以下條件
smart-rules-add-condition = 新增條件
smart-rules-add-group = 新增群組
smart-rules-remove-group = 移除此群組
smart-rules-remove-condition = 移除此規則
smart-rules-empty-group = 這裡還沒有規則
smart-rules-field = 欄位
smart-rules-custom-field = 自訂欄位
smart-rules-custom-field-pick = 自訂欄位…
smart-rules-custom-field-placeholder = 標籤名稱
smart-rules-operator = 運算子
smart-rules-value-placeholder = 值
smart-rules-range-and = 至
smart-rules-true = 是
smart-rules-false = 否
smart-rules-unknown-note = 按伺服器傳送的原樣保留
smart-rules-synced-title = 此播放清單從檔案同步
smart-rules-synced-message = 下次掃描可能會覆蓋在此處所做的修改。
smart-rules-sort-label = 排序依據
smart-rules-sort-placeholder = title、dateloved、random…
smart-rules-order-none = 不指定方向
smart-rules-order-asc = 遞增
smart-rules-order-desc = 遞減
smart-rules-order-toggle = 排序方向
smart-rules-limit-label = 數量上限
smart-rules-limit-placeholder = 全部符合項
smart-rules-problem-empty-group = 該群組中沒有規則
smart-rules-problem-missing-field = 該條件未指定欄位
smart-rules-problem-range = 範圍需要下限和上限
smart-rules-problem-days = 天數需要填寫數字
smart-rules-problem-playlist = 播放清單規則需要選擇播放清單
smart-rules-problem-truth = 該規則需要一個真假值
smart-rules-problem-compared = 該值不符合此規則
smart-rules-problem-boolean = 布林欄位需要一個真假值
smart-rules-problem-bad-order = 排序方向只能是 asc 或 desc

# playlist editor
playlist-name-placeholder = 播放清單名稱
playlist-create-title = 建立播放清單
playlist-create-shelf = 儲存到
playlist-edit-title = 編輯播放清單
playlist-cover-choose = 選擇圖片
playlist-cover-remove = 移除封面
playlist-cover-unopenable = Sonora 無法開啟此檔案
playlist-cover-too-large = 這張圖片超過 40 MB
playlist-cover-not-a-picture = 此檔案不是 JPEG、PNG 或 WebP 圖片

# cover viewer
playlist-delete-title = 刪除播放清單
folder-name-placeholder = 資料夾名稱
folder-create-title = 建立資料夾
folder-rename-title = 重新命名資料夾
folder-delete-title = 刪除資料夾
folder-delete-confirm = 要刪除「{ $name }」嗎？其中的播放清單會保留在你的音樂庫中。
playlist-again-title = 再次新增？
playlist-again-confirm = 這首歌曲已在「{ $name }」中。要再新增一份嗎？
playlist-again-add = 再次新增

# confirm

# cover viewer
cover-view = 檢視封面
cover-zoom-in = 放大
cover-zoom-out = 縮小
cover-zoom-fit = 適應視窗
cover-copy-address = 複製圖片位址

# confirm
confirm-delete-track-files-title = 刪除歌曲檔案？
confirm-delete-track-files = { $count ->
    [one] 檔案將從磁碟上永久刪除。此操作無法復原。
   *[other] 這 { $count } 個檔案將從磁碟上永久刪除。此操作無法復原。
    }
confirm-uninstall-widevine-title = 解除安裝 Widevine 模組？
confirm-uninstall-widevine = Sonora 將刪除從 Google 下載的副本。在重新下載之前，Apple Music 的歌曲將無法播放。
confirm-remove-soloist-title = 移除 Soloist？
confirm-remove-soloist = Sonora 將刪除 Soloist 程式、你的 API 金鑰及其登入資訊。Spotify 將改回使用內建播放器。
confirm-remove-downloads-title = 移除所有下載？
confirm-remove-downloads = 你從所有服務下載的歌曲都將從此電腦上刪除。在重新下載之前，它們將改為線上串流。
confirm-delete-named = 刪除「{ $name }」？此操作無法復原。
confirm-delete-comment-title = 要刪除這則留言嗎？
confirm-delete-comment = 所有人都將無法在這首歌底下看到它，且無法復原。
confirm-open-website-title = 開啟網站？
confirm-open-website = 將在瀏覽器中開啟 { $url }。
confirm-continue = 繼續

menu-playlist-from-folder = 從資料夾建立播放清單…

# station editor
station-create = 新增電台
station-create-title = 新增電台
station-edit-title = 編輯電台
station-delete-title = 移除電台
station-name = 名稱
station-name-placeholder = 電台名稱
station-name-missing = 請輸入電台名稱
station-address = 串流網址
station-address-placeholder = https://example.com/stream.mp3
station-address-wrong = 請輸入以 http:// 或 https:// 開頭的網址
station-homepage = 網站
station-homepage-placeholder = 選填
station-cover = 標誌
station-cover-placeholder = 圖片網址，選填
station-cover-choose = 選擇圖片
station-play = 播放
station-website = 開啟網站
station-copy-address = 複製串流網址
station-edit = 編輯
station-remove = 移除
stations-import = 匯入電台
stations-export = 匯出電台
menu-import-stations = 匯入電台…
menu-export-stations = 匯出電台…
