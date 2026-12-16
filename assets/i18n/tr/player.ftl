# queue panel
queue-title = Sıra
queue-history = Geçmiş
queue-now-playing = Şimdi çalıyor
queue-from = Kaynak
queue-from-radio = { $name } radyosu
queue-next-in-queue = Sıradaki
queue-up-next = Sırada
queue-reset = Sıfırla
queue-clear = Temizle
queue-added-by = Ekleyen: { $name }
queue-empty = Sıran boş
queue-similar = Benzer parçalar
queue-radio = Benzer parçaları kendiliğinden çal
queue-recommended = Akıllı karıştırma önerdi
queue-return-playing = Çalana geri dön

# player bar
player-nothing-playing = Çalan bir şey yok
player-shuffle = Karıştır
player-repeat = Tekrarla
player-repeat-all = Tümünü tekrarla
player-repeat-one = Birini tekrarla
player-mute = Sesi kapat
player-unmute = Sesi aç
player-previous = Önceki parça
player-next = Sonraki parça
player-previous-station = Önceki istasyon
player-next-station = Sonraki istasyon
player-fullscreen = Şimdi çalıyor
player-fullscreen-leave = Şimdi çalıyor ekranından çık
player-time-left = -{ $time }
player-time-left-spoken = { $time } kaldı
devices-this-computer = Bu bilgisayar
devices-connecting = Bağlanılıyor…
devices-jam-join = Jam'e katıl…
devices-jam-join-title = Jam'e katıl
devices-jam-join-detail = Bir arkadaşının paylaştığı bağlantıyı yapıştır
devices-jam-link-hint = Jam bağlantısı
devices-jam-start = Jam başlat
devices-jam-copy = Jam bağlantısını kopyala
devices-jam-code-menu = QR kodunu göster
devices-jam-code-title = { $host } ile Jam'e katılmak için tara
devices-jam-code-title-anonymous = Jam'e katılmak için tara
devices-jam-code-close = Kapat
devices-jam-leave = Jam'den ayrıl
devices-jam-end = Jam'i bitir
devices-jam-host = Ev sahibi
devices-jam-you = Sen
devices-jam-remove = Çıkar
devices-jam-people = { $count ->
    [one] Bu Jam'de { $count } kişi var
   *[other] Bu Jam'de { $count } kişi var
    }
devices-jam-remove-member = { $name } adlı üyeyi çıkar
devices-jam-invite-title = { $host } ile Jam'e katılmak ister misin?
devices-jam-invite-title-anonymous = Bu Jam'e katılmak ister misin?
devices-jam-invite-detail = { $count ->
   *[other] Bu Jam'de zaten { $count } kişi var.
}
devices-jam-invite-join = Katıl
player-sessions = Oturumlar
devices-spotify-jams = Spotify Jam'leri
devices-session-start = Oturum başlat
devices-session-join = Oturuma katıl…
devices-session-join-title = Oturuma katıl
devices-session-join-detail = Bir arkadaşının paylaştığı kodu gir
devices-session-join-confirm = Katıl
player-session-looking = { $name } kullandığın serviste aranıyor
player-session-held = Oturumda { $name } sonrasındaki şarkıya geçilmesi bekleniyor
devices-session-code = Oturum kodu
devices-session-code-menu = Oturum kodunu göster
devices-session-code-title = Oturum kodun
devices-session-code-detail = { $provider } hesabında oturum açmış herkes bu kodla katılabilir
devices-session-code-detail-any = Hangi servisten dinlerse dinlesin herkes bu kodla katılabilir
devices-session-code-close = Bitti
devices-session-copy = Kodu kopyala
devices-session-leave = Oturumdan ayrıl
devices-session-end = Oturumu bitir
devices-session-reconnecting = Yeniden bağlanılıyor…
devices-session-people = { $count ->
    [one] Bu oturumda { $count } kişi var
   *[other] Bu oturumda { $count } kişi var
    }
fullscreen-artwork = Kapak
fullscreen-panels = Şimdi çalıyor görünümleri

# play button
play-pause = Duraklat
play-stop = Durdur
play-resume = Sürdür
signal-path-codec-alac = ALAC
signal-path-codec-pcm = PCM
signal-path-codec-other = Diğer kodek

# comments
comments-title = Yorumlar
comments-nothing = Dinleyicilerin ne dediğini okumak için bir şey çal
comments-unsupported = Bu şarkının servisi yorum tutmuyor
comments-failed = Yorumlar yüklenemedi
comments-empty = Bu şarkıya henüz kimse yorum yapmadı
comments-closed = Bu şarkıda yorumlar kapalı
comments-loading = Daha fazla yorum yükleniyor…
comments-row = { $name }: { $text }
comments-row-at = { $name }, { $time }: { $text }
comments-play-from = { $time } anından çal
comments-reply = Yanıtla
comments-delete = Sil
comments-artist = Sanatçı
comments-liked-by = { $name } beğendi
comments-replies = { $count ->
    [one] { $count } yanıt
   *[other] { $count } yanıt
}
comments-replies-hide = Yanıtları gizle
comments-replies-more = Daha fazla yanıt
comments-read-more = Devamını oku
comments-loading-replies = Yanıtlar yükleniyor…
comments-like = Beğen
comments-unlike = Beğeniyi kaldır
comments-likes = { $count ->
    [one] { $count } beğeni
   *[other] { $count } beğeni
}
comments-count = { $count ->
    [one] { $count } yorum
   *[other] { $count } yorum
}
comments-reposts = { $count ->
    [one] { $count } yeniden paylaşım
   *[other] { $count } yeniden paylaşım
}
comments-repost = Yeniden paylaş
comments-unrepost = Yeniden paylaşımı kaldır
comments-count-thousands = { $value }B
comments-count-millions = { $value }Mn
comments-write-hint = Bir yorum yaz
comments-reply-hint = Bir yanıt yaz
comments-replying = { $name } kişisine yanıt veriliyor
comments-reply-cancel = Yanıttan vazgeç
comments-send = Gönder
comments-post-failed = Yorum gönderilemedi
comments-age-minutes = { $count ->
    [one] Bir dakika önce
   *[other] { $count } dakika önce
}
comments-age-hours = { $count ->
    [one] Bir saat önce
   *[other] { $count } saat önce
}
comments-age-days = { $count ->
    [one] Bir gün önce
   *[other] { $count } gün önce
}
comments-age-weeks = { $count ->
    [one] Bir hafta önce
   *[other] { $count } hafta önce
}
comments-age-months = { $count ->
    [one] Bir ay önce
   *[other] { $count } ay önce
}
comments-age-years = { $count ->
    [one] Bir yıl önce
   *[other] { $count } yıl önce
}

# lyrics
lyrics-title = Şarkı sözleri
lyrics-idle = Sözlerini görmek için bir şey çal
lyrics-loading = Şarkı sözleri aranıyor…
lyrics-missing = Şarkı sözü bulunamadı, üzgünüz!
lyrics-instrumental = Bu şarkı enstrümantal
lyrics-failed = Şarkı sözü servisine ulaşılamadı
lyrics-follow = Şarkıyı yeniden takip et
lyrics-copy = Şarkı sözlerini kopyala
lyrics-source = Şarkı sözleri kaynağı: { $source }
lyrics-source-local = Şarkı sözleri yerel dosyadan
lyrics-writers = Yazan: { $writers }
lyrics-submitter = { $name } gönderdi
lyrics-instrumental-break = Enstrümantal ara
likers-one = { $first } beğendi
likers-two = { $first } ve { $second } beğendi
likers-more = { $first }, { $second } ve takip ettiğin { $others ->
    [one] bir kişi daha
   *[other] { $others } kişi daha
} beğendi
