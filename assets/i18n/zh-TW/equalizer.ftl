equalizer-advanced = 高階
equalizer-simple = 簡單
equalizer-sound = 音效
equalizer-profile-default = 預設
equalizer-profile-new = 設定檔 { $number }
equalizer-profile-pasted = 貼上的設定檔
equalizer-profile-name-hint = 設定檔名稱
equalizer-save-as = 另存為設定檔
equalizer-rename = 重新命名設定檔
equalizer-delete = 刪除設定檔
equalizer-bass = 低音
equalizer-treble = 高音
equalizer-tone-reset = 重設為 0 dB
equalizer-preamp = 前級放大
equalizer-preamp-auto = 自動
equalizer-preamp-manual = 手動
equalizer-decibels = dB
equalizer-hertz = Hz
equalizer-q = Q
equalizer-octaves = 倍頻程
equalizer-no-gain = —
equalizer-filters = 濾波器
equalizer-no-filters = 還沒有濾波器。新增一個、選擇上方的預設，或匯入設定檔。
equalizer-add-filter = 新增濾波器
equalizer-remove-filter = 移除濾波器
equalizer-filter = 濾波器 { $number }
equalizer-filter-kind = 濾波器 { $number } 型別
equalizer-kind-peak = 峰值
equalizer-kind-low-shelf = 低架
equalizer-kind-high-shelf = 高架
equalizer-kind-low-pass = 低通
equalizer-kind-high-pass = 高通
equalizer-kind-notch = 陷波
equalizer-kind-band-pass = 帶通
equalizer-kind-all-pass = 全通
equalizer-transfer = 匯入和匯出
equalizer-import = 匯入
equalizer-export = 匯出
equalizer-import-file = 匯入檔案…
equalizer-export-file = 匯出檔案…
equalizer-imported = 已匯入 { $name }
equalizer-imported-skipped = 已匯入 { $name }，跳過了 { $count ->
        [one] { $count } 行
       *[other] { $count } 行
    }
equalizer-import-nothing = 未找到可匯入的等化器設定
equalizer-import-too-many = 未匯入：啟用了 { $count ->
        [one] { $count } 個濾波器
       *[other] { $count } 個濾波器
    }，超出設定檔的上限
equalizer-import-too-large = 未匯入：文字超過 1 MB，對等化器設定檔來說太大
equalizer-filter-limit = 一個設定檔最多包含 { $max } 個濾波器。
equalizer-paste-empty = 剪貼簿中沒有文字
equalizer-copied = 已將設定檔複製為 Equalizer APO 文字
equalizer-exported = 已匯出設定檔
equalizer-file-unreadable = 無法讀取檔案
equalizer-file-unwritable = 無法寫入檔案
equalizer-value-refused = 已保留之前的值
equalizer-skipped-line = 第 { $line } 行：{ $reason }
equalizer-skipped-more = 以及另外 { $count ->
        [one] { $count } 行
       *[other] { $count } 行
    }
equalizer-skip-unknown-type = 未知的濾波器型別 { $name }
equalizer-skip-unreadable = 不是 Sonora 能讀取的濾波器
equalizer-skip-no-frequency = 缺少頻率
equalizer-skip-no-gain = 缺少增益
equalizer-skip-no-width = 缺少 Q 值或頻寬
equalizer-skip-expression = 數值以表示式形式書寫
equalizer-skip-no-preamp = 前級放大不是數字
equalizer-skip-unsupported = 不支援 { $name }
equalizer-rules = 裝置規則
equalizer-rule-other = 其他任意裝置
equalizer-rule-playing = 正在播放
equalizer-rule-replaces = 替換其規則
equalizer-rule-choose-device = 選擇裝置
equalizer-mode = 模式
equalizer-preamp-level = 前級放大電平
equalizer-no-gain-spoken = 無增益
equalizer-filter-frequency = 濾波器 { $number } 頻率
equalizer-filter-gain = 濾波器 { $number } 增益
equalizer-filter-width = 濾波器 { $number } 頻寬
equalizer-graph = 頻率回應
equalizer-graph-detail = { $count ->
    [0] 無濾波器
   *[other] { $count } 個濾波器
    }，前級放大 { $db } dB
equalizer-rule-device = 裝置
equalizer-rule-choose-sound = 選擇音效
equalizer-rule-add = 新增規則
equalizer-rule-remove = 移除規則
equalizer-output-port = { $device } · { $port }
equalizer-invalid-frequency = 頻率必須介於 { $low } 到 { $high } Hz 之間
equalizer-invalid-gain = 增益必須介於 { $low } 到 { $high } dB 之間
equalizer-invalid-q = Q 值必須介於 { $low } 到 { $high } 之間
equalizer-invalid-octaves = 頻寬必須介於 { $low } 到 { $high } 倍頻程之間
equalizer-invalid-shelf-octaves = 架式濾波器使用 Q 值，而非頻寬
equalizer-invalid-preamp = 前級放大必須介於 { $low } 到 { $high } dB 之間
equalizer-overload = 削波 { $db } dB
equalizer-overload-slight = 削波不足 0.1 dB
equalizer-lower-preamp = 降低前級放大
equalizer-level = 電平
equalizer-status-bit-perfect = 位元完美
equalizer-status-bit-perfect-detail = Sonora 輸出位元完美
equalizer-status-server = 隨後聲音伺服器會將其轉換為 { $khz } kHz
equalizer-status-altered = 非位元完美，原因：
equalizer-status-separator = {", "}
equalizer-status-equalized = EQ
equalizer-status-volume = 音量
equalizer-status-normalized = 響度標準化
equalizer-status-direct = 由 Soloist 播放，不經過 Sonora
equalizer-status-rate = { $from } → { $to } kHz
equalizer-status-bits = { $from } → { $to } 位元
equalizer-status-float = 浮點 → { $to } 位元
equalizer-status-channels = { $from ->
    [1] 單聲道
    [2] 立體聲
   *[other] { $from } 聲道
} → { $to ->
    [1] 單聲道
    [2] 立體聲
   *[other] { $to } 聲道
}

# Frequency response graph
response-graph-readout = { $frequency } · { $direction ->
        [up] +{ $gain }
        [down] -{ $gain }
       *[flat] { $gain }
    } dB
