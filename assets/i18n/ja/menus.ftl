# track menu
menu-new-playlist = 新しいプレイリスト
menu-new-playlist-more = その他の作成
menu-new-folder = 新しいフォルダ
menu-import-playlist = プレイリストをインポート…
menu-playlist-from-folder = フォルダからプレイリストを作成…
menu-no-playlists = プレイリストがありません
menu-search-playlists = プレイリストを検索
menu-search-folders = フォルダを検索
menu-save-library = ライブラリ
menu-add-to-library = お気に入りに追加
menu-remove-from-library = お気に入りから削除
menu-remove-tracks-from-playlist = { $count }曲をプレイリストから削除
menu-remove-tracks-from-history = { $count }曲を履歴から削除
menu-download = ダウンロード
menu-remove-download = ダウンロードを削除
menu-downloading = ダウンロード中。クリックで停止
menu-start-radio = ラジオを開始
menu-repost = リポスト
menu-unrepost = リポストを取り消す
menu-go-to-album = アルバムを表示
menu-go-to-artist = アーティストを表示
menu-go-to-folder = フォルダを表示
menu-move-to-folder = フォルダへ移動
menu-folder-top = フォルダなし
menu-view-details = 詳細を表示
menu-copy-link = リンクをコピー
menu-copy-link-universal = sono.rs
menu-copy-link-universal-hint = どのサービスでも開けます
menu-copy-local-path = ローカルのパス
menu-select-all = すべて選択
menu-remove-from-queue = 再生キューから削除
menu-export-playlist = プレイリストをエクスポート…
menu-add-playlist-to-library = ライブラリに追加
menu-remove-playlist-from-library = ライブラリから削除
menu-make-playlist-public = 公開する
menu-make-playlist-private = 非公開にする
menu-play-artist = アーティストを再生

menu-play-album = アルバムを再生
menu-play-playlist = プレイリストを再生
menu-play-station = ステーションを再生
# playlist editor
menu-copy-link-none = 共有できるリンクがありません
menu-copy-link-local = ローカルのアーティストとプレイリストにはリンクがありません
menu-play-next = { $count ->
    [1] 次に再生
   *[other] { $count }曲を次に再生
}
menu-add-to-queue = { $count ->
    [1] 再生キューに追加
   *[other] { $count }曲を再生キューに追加
}
menu-play-last = { $count ->
    [1] 最後に再生
   *[other] { $count }曲を最後に再生
}
menu-delete-track-files = { $count ->
    [1] 曲ファイルを削除
   *[other] { $count }個の曲ファイルを削除
}
menu-add-to-playlist = { $count ->
    [1] プレイリストに追加
   *[other] { $count }曲をプレイリストに追加
}

# smart rules
smart-rules-create-title = 新しいスマートプレイリスト
smart-rules-edit-title = スマートルール
smart-rules-loading = サーバーからルールを読み込んでいます…
smart-rules-saving = 保存中…
smart-rules-failed-title = ルールを読み込めませんでした
smart-rules-match-all = すべての条件
smart-rules-match-any = いずれかの条件
smart-rules-match-toggle = これらのルールすべてに一致させるか、いずれかに一致させるか
smart-rules-of-following = に一致
smart-rules-add-condition = 条件を追加
smart-rules-add-group = グループを追加
smart-rules-remove-group = このグループを削除
smart-rules-remove-condition = このルールを削除
smart-rules-empty-group = ルールはまだありません
smart-rules-field = 項目
smart-rules-custom-field = カスタム項目
smart-rules-custom-field-pick = カスタム項目…
smart-rules-custom-field-placeholder = タグ名
smart-rules-operator = 演算子
smart-rules-value-placeholder = 値
smart-rules-range-and = ～
smart-rules-true = はい
smart-rules-false = いいえ
smart-rules-unknown-note = サーバーから届いたまま保持しています
smart-rules-synced-title = このプレイリストはファイルから同期されます
smart-rules-synced-message = ここで加えた変更は、次回のスキャンで上書きされることがあります。
smart-rules-sort-label = 並べ替え
smart-rules-sort-placeholder = title、dateloved、random…
smart-rules-order-none = 指定なし
smart-rules-order-asc = 昇順
smart-rules-order-desc = 降順
smart-rules-order-toggle = 並べ替えの方向
smart-rules-limit-label = 上限
smart-rules-limit-placeholder = 一致するものすべて
smart-rules-problem-empty-group = グループにルールがありません
smart-rules-problem-missing-field = 条件に項目が指定されていません
smart-rules-problem-range = 範囲には下限と上限が必要です
smart-rules-problem-days = 日数には数値が必要です
smart-rules-problem-playlist = プレイリストのルールにはプレイリストが必要です
smart-rules-problem-truth = このルールには真偽値が必要です
smart-rules-problem-compared = 値がルールに合いません
smart-rules-problem-boolean = 真偽値の項目には真偽値が必要です
smart-rules-problem-bad-order = 順序は asc か desc です

# playlist editor
playlist-name-placeholder = プレイリスト名
playlist-create-title = プレイリストを作成
playlist-create-shelf = 保存先
playlist-edit-title = プレイリストを編集
playlist-cover-choose = 画像を選択
playlist-cover-remove = カバーを削除
playlist-cover-unopenable = このファイルを開けません
playlist-cover-too-large = この画像は 40 MB を超えています
playlist-cover-not-a-picture = このファイルは JPEG、PNG、WebP の画像ではありません

# cover viewer
playlist-delete-title = プレイリストを削除
folder-name-placeholder = フォルダ名
folder-create-title = フォルダを作成
folder-rename-title = フォルダ名を変更
folder-delete-title = フォルダを削除
folder-delete-confirm = 「{ $name }」を削除しますか？中のプレイリストはライブラリに残ります。
playlist-again-title = もう一度追加しますか？
playlist-again-confirm = この曲は既に「{ $name }」にあります。もう一度追加しますか？
playlist-again-add = 再度追加

station-create = 新しいステーション
station-create-title = 新しいステーション
station-edit-title = ステーションを編集
station-delete-title = ステーションを削除
station-name = 名前
station-name-placeholder = ステーション名
station-name-missing = ステーションに名前を付けてください
station-address = ストリームアドレス
station-address-placeholder = https://example.com/stream.mp3
station-address-wrong = http:// または https:// で始まるアドレスを入力してください
station-homepage = ウェブサイト
station-homepage-placeholder = 任意
station-cover = ロゴ
station-cover-placeholder = 画像アドレス（任意）
station-cover-choose = 画像を選択
station-play = 再生
station-website = ウェブサイトを開く
station-copy-address = ストリームアドレスをコピー
station-edit = 編集
station-remove = 削除
stations-import = ステーションをインポート
stations-export = ステーションをエクスポート
menu-import-stations = ステーションをインポート…
menu-export-stations = ステーションをエクスポート…
# confirm

# cover viewer
cover-view = カバーを表示
cover-zoom-in = 拡大
cover-zoom-out = 縮小
cover-zoom-fit = ウインドウに合わせる

cover-copy-address = 画像アドレスをコピー
# confirm
confirm-delete-track-files-title = 曲ファイルを削除しますか？
confirm-delete-track-files = { $count ->
    [1] ファイルはディスクから完全に削除されます。この操作は取り消せません。
   *[other] { $count }個のファイルはディスクから完全に削除されます。この操作は取り消せません。
    }
confirm-uninstall-widevine-title = Widevine モジュールをアンインストールしますか？
confirm-uninstall-widevine = Google からダウンロードしたコピーを削除します。再度ダウンロードするまで Apple Music の曲は再生できません。
confirm-remove-soloist-title = Soloist を削除しますか？
confirm-remove-soloist = Soloist のプログラム、API キー、サインイン情報を削除します。Spotify は内蔵プレイヤーでの再生に戻ります。
confirm-remove-downloads-title = すべてのダウンロードを削除しますか？
confirm-remove-downloads = ダウンロードした曲は、どのサービスのものもすべてこのコンピューターから削除されます。もう一度ダウンロードするまではストリーミングで再生されます。
confirm-delete-named = 「{ $name }」を削除しますか？この操作は取り消せません。
confirm-delete-comment-title = このコメントを削除しますか？
confirm-delete-comment = すべてのユーザーに対して曲から削除され、この操作は取り消せません。
confirm-remove-friend-title = { $name } とのフレンドを解除しますか？
confirm-remove-friend = あなたと { $name } はフレンドに表示されなくなります。公開プロフィールは誰でも見ることができます。再びフレンドになるには、どちらかが新しいリクエストを送る必要があります。
confirm-open-website-title = ウェブサイトを開きますか？
confirm-open-website = { $url } をブラウザで開きます。
confirm-continue = 続ける
