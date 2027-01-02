# queue panel
queue-title = 再生キュー
queue-history = 履歴
queue-now-playing = 再生中
queue-from = 再生元
queue-from-radio = { $name } のラジオ
queue-next-in-queue = 再生キュー内の次の曲
queue-up-next = 次に再生
queue-reset = リセット
queue-clear = クリア
queue-added-by = { $name } が追加
queue-empty = 再生キューは空です
queue-similar = 似ている曲
queue-radio = 似ている曲を自動再生
queue-recommended = スマートシャッフルのおすすめ
queue-return-playing = 再生中の曲に戻る

# player bar
player-nothing-playing = 再生中の曲はありません
player-shuffle = シャッフル
player-shuffle-on = シャッフルオン
player-shuffle-smart = スマートシャッフル
player-repeat = リピート
player-repeat-all = 全曲リピート
player-repeat-one = 1曲リピート
player-mute = ミュート
player-unmute = ミュート解除
player-previous = 前の曲
player-next = 次の曲
player-previous-station = 前のステーション
player-next-station = 次のステーション
player-fullscreen = 再生画面
player-fullscreen-leave = 再生画面を閉じる
player-time-left = -{ $time }
player-time-left-spoken = 残り { $time }
devices-this-computer = このコンピューター
devices-playing = このデバイスから再生中
devices-connecting = 接続中…
devices-sonora = Sonora
devices-signed-out = { $provider } にサインインしていません
devices-other-account = 別の { $provider } アカウント
devices-fixed = この曲は移動できません
devices-jam-join = Jam に参加…
devices-jam-join-title = Jam に参加
devices-jam-join-detail = フレンドから共有されたリンクを貼り付けてください
devices-jam-link-hint = Jam のリンク
devices-jam-start = Jam を開始
devices-jam-copy = Jam のリンクをコピー
devices-jam-code-menu = QR コードを表示
devices-jam-code-title = スキャンして { $host } の Jam に参加
devices-jam-code-title-anonymous = スキャンして Jam に参加
devices-jam-code-close = 閉じる
devices-jam-leave = Jam から退出
devices-jam-end = Jam を終了
devices-jam-host = ホスト
devices-jam-you = あなた
devices-jam-remove = 削除
devices-jam-people = { $count ->
   *[other] この Jam には{ $count }人が参加しています
    }
devices-jam-remove-member = { $name } を削除
devices-jam-invite-title = { $host } の Jam に参加しますか？
devices-jam-invite-title-anonymous = この Jam に参加しますか？
devices-jam-invite-detail = { $count ->
   *[other] この Jam にはすでに{ $count }人が参加しています。
}
devices-jam-invite-join = 参加
player-devices = デバイス
devices-spotify-jams = Spotify Jam
devices-session-start = セッションを開始
devices-session-join = セッションに参加…
devices-session-join-title = セッションに参加
devices-session-join-detail = フレンドから共有されたコードを入力してください
devices-session-join-confirm = 参加
player-session-looking = あなたのサービスで { $name } を探しています
player-session-held = セッションが { $name } から次へ進むまで待機中
devices-session-code = セッションコード
devices-session-code-menu = セッションコードを表示
devices-session-code-title = あなたのセッションコード
devices-session-code-detail = { $provider } にサインインしている人なら誰でもこのコードで参加できます
devices-session-code-detail-any = どのサービスで聴いていても、このコードで誰でも参加できます
devices-session-code-close = 完了
devices-session-copy = コードをコピー
devices-session-leave = セッションから退出
devices-session-end = セッションを終了
devices-session-reconnecting = 再接続中…
devices-session-people = { $count ->
   *[other] このセッションには{ $count }人が参加しています
    }
fullscreen-artwork = アートワーク
fullscreen-panels = 再生画面の表示

# play button
play-pause = 一時停止
play-stop = 停止
play-resume = 再開
signal-path-codec-alac = ALAC
signal-path-codec-pcm = PCM
signal-path-codec-other = その他のコーデック

comments-title = コメント
comments-nothing = 何か再生すると、リスナーのコメントを読めます
comments-unsupported = この曲のサービスにはコメントがありません
comments-failed = コメントを読み込めませんでした
comments-empty = この曲にはまだコメントがありません
comments-closed = この曲のコメントはオフになっています
comments-loading = コメントをさらに読み込み中…
comments-row = { $name }: { $text }
comments-row-at = { $name } { $time }: { $text }
comments-play-from = { $time } から再生
comments-reply = 返信
comments-delete = 削除
comments-artist = アーティスト
comments-liked-by = { $name } がお気に入り登録
comments-replies = { $count ->
   *[other] { $count }件の返信
    }
comments-replies-hide = 返信を隠す
comments-replies-more = 返信をもっと見る
comments-read-more = 続きを読む
comments-loading-replies = 返信を読み込み中…
comments-like = お気に入り
comments-unlike = お気に入りを取り消す
comments-likes = { $count ->
   *[other] お気に入り { $count }件
    }
comments-count = { $count ->
   *[other] { $count }件のコメント
    }
comments-reposts = { $count ->
   *[other] { $count }件のリポスト
    }
comments-repost = リポスト
comments-unrepost = リポストを取り消す
comments-count-thousands = { $value }K
comments-count-millions = { $value }M
comments-write-hint = コメントを書く
comments-reply-hint = 返信を書く
comments-replying = { $name } に返信中
comments-reply-cancel = 返信をキャンセル
comments-send = 送信
comments-post-failed = コメントを投稿できませんでした
comments-age-minutes = { $count ->
   *[other] { $count }分前
    }
comments-age-hours = { $count ->
   *[other] { $count }時間前
    }
comments-age-days = { $count ->
   *[other] { $count }日前
    }
comments-age-weeks = { $count ->
   *[other] { $count }週間前
    }
comments-age-months = { $count ->
   *[other] { $count }か月前
    }
comments-age-years = { $count ->
   *[other] { $count }年前
    }
# lyrics
lyrics-title = 歌詞
lyrics-idle = 何か再生すると歌詞が表示されます
lyrics-loading = 歌詞を探しています…
lyrics-missing = 歌詞が見つかりませんでした
lyrics-instrumental = この曲はインストゥルメンタルです
lyrics-failed = 歌詞サービスに接続できませんでした
lyrics-follow = 歌詞の自動スクロールを再開
lyrics-copy = 歌詞をコピー
lyrics-source = 歌詞の提供元: { $source }
lyrics-source-local = ローカルファイルの歌詞
lyrics-writers = 作詞: { $writers }
lyrics-submitter = { $name } が投稿
lyrics-instrumental-break = 間奏
likers-one = { $first } がお気に入り登録
likers-two = { $first } と { $second } がお気に入り登録
likers-more = { $first }、{ $second }、ほかフォロー中の { $others ->
   *[other] { $others }人
    } がお気に入り登録
mini-player-title = Sonora ミニプレイヤー
mini-player-new = ミニプレイヤーを開く
mini-player-main = メインウインドウを表示
output-stream-track = Sonora · { $title } - { $artists }
output-stream-title = Sonora · { $title }
