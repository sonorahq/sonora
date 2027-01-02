members-title = Ahli
members-empty = Mulakan atau sertai Sesi untuk melihat siapa yang sedang mendengar bersama anda
members-picked = Memasukkan lagu yang sedang dimainkan ke dalam giliran

# login
login-restoring = Menyemak sesi yang disimpan…
login-authorizing = Menunggu pengesahan dalam pelayar anda…
login-browser-confirmed = Log masuk berjaya. Anda boleh kembali ke Sonora.
login-signed-in = Dilog masuk sebagai { $name }
login-failed-title = Log masuk gagal
login-window-title = Log masuk ke { $provider }
login-problem-region = Spotify tidak menyokong sesi dari wilayah tempat anda berada sekarang. Log masuk dari negara asal anda, atau tukar tetapan negara pada akaun Spotify anda.
login-problem-credentials = Sesi yang disimpan untuk perkhidmatan ini tidak lagi sah. Log masuk semula untuk meneruskan.
login-problem-password = Pelayan tidak menerima nama pengguna dan kata laluan tersebut. Semak semula dan cuba lagi.
login-problem-network = Sonora tidak dapat menghubungi perkhidmatan muzik. Semak sambungan internet anda dan cuba lagi.
login-problem-blocked = Perkhidmatan muzik menolak sambungan daripada rangkaian anda. Jika anda menggunakan VPN, cuba pelayan lain atau matikan VPN.
login-problem-cancelled = Proses log masuk tidak diluluskan dalam pelayar, atau telah tamat masa. Mulakan semula untuk menyelesaikannya.
login-problem-refused = Spotify menolak permintaan log masuk. Tunggu sebentar dan cuba lagi.
login-problem-premium = Sonora memerlukan akaun Spotify Premium untuk penstriman. Akaun ini tidak mempunyai langganan Premium. Log masuk dengan akaun Premium untuk meneruskan.
login-problem-subscription = Tiada langganan aktif pada Apple ID ini.
login-subscription-check = Semak Apple Music
login-sign-in = Log masuk dengan { $provider }
login-connect-cookies = Tampal kuki secara manual
login-cookie-open = Buka { $provider }
login-cookie-submit = Teruskan
login-cookie-hint = Tampal pengepala permintaan Cookie di sini
login-cookie-step-1 = Buka music.youtube.com dan pastikan anda sudah log masuk. Tetingkap inkognito adalah paling sesuai.
login-cookie-step-2 = Tekan F12, buka tab Network, kemudian muat semula halaman.
login-cookie-step-3 = Pilih mana-mana permintaan yang bernama "browse" atau "next".
login-cookie-step-4 = Dalam bahagian Headers, cari Cookie di bawah Request Headers, klik kanan, kemudian salin nilainya.
login-cookie-step-note = Pastikan anda menyalin keseluruhan nilainya, termasuk SAPISID dan __Secure-3PAPISID.
login-cookie-header-title = Tampal kuki { $provider } anda untuk melengkapkan log masuk
login-cookie-apple-step-3 = Pilih mana-mana permintaan ke { $site }.
login-cookie-apple-note = Pastikan anda menampal keseluruhan nilainya, termasuk { $cookie }.
login-cookie-named-title = Tampal kuki { $provider } anda untuk melengkapkan log masuk
login-cookie-named-hint = Tampal nilai kuki di sini
login-cookie-named-step-1 = Buka { $site } dan pastikan anda sudah log masuk.
login-cookie-named-step-2 = Tekan F12, kemudian buka tab Storage dalam Firefox atau tab Application dalam Chrome.
login-cookie-named-step-3 = Kembangkan Cookies, pilih { $site }, kemudian cari kuki bernama { $cookie }.
login-cookie-named-step-4 = Klik dua kali nilainya, kemudian salin.
login-cookie-named-note = Nilai { $cookie } sahaja sudah mencukupi. Keseluruhan pengepala Cookie yang disalin daripada tab Network juga boleh digunakan.
login-guest-title = Mod Tetamu
login-guest-use = Gunakan Mod Tetamu
login-usage-consent = Bantu kami menganggarkan jumlah pengguna aktif Sonora.
login-device-code = Masukkan kod ini di { $url }
login-server-title = Sambungkan ke pelayan Subsonic anda
login-server-detail = Navidrome, Gonic atau mana-mana pelayan OpenSubsonic.
login-server-hint = https://music.contoh.com
login-jellyfin-title = Sambungkan ke Jellyfin
login-jellyfin-detail = Log masuk dengan akaun Jellyfin anda.
login-quick-connect = Log masuk dengan Quick Connect
login-username-hint = Nama pengguna
login-password-hint = Kata laluan
login-server-submit = Log masuk
login-account-title = Pilih akaun
login-account-detail = Sesi ini disambungkan ke lebih daripada satu akaun Google. Pilih akaun yang ingin digunakan oleh Sonora.
login-profile-title = Pilih profil
login-profile-detail = Akaun ini mempunyai lebih daripada satu profil. Pilih profil yang akan digunakan oleh Sonora.
login-server-pick-title = Pilih pelayan
login-server-pick-detail = Akaun Plex ini boleh menggunakan lebih daripada satu pelayan. Pilih pelayan yang akan dimainkan oleh Sonora.
login-library-title = Pilih pustaka muzik
login-library-detail = Pelayan ini mempunyai lebih daripada satu pustaka muzik. Pilih pustaka yang akan dipaparkan oleh Sonora.
login-choose-title = Log masuk ke { $provider }
login-choose-detail = Pilih cara untuk log masuk ke { $provider }.
login-providers = Perkhidmatan muzik
login-welcome-title = Selamat datang ke Sonora
login-welcome-detail = Anda boleh menambah perkhidmatan lain kemudian dalam Tetapan.
login-or = atau
login-offline-title = Luar talian
login-offline-use = Teruskan luar talian

# album and playlist pages

# artist page
artist-eyebrow = Artis
artist-monthly-listeners = { $count ->
   *[other] { $value } pendengar bulanan
}
artist-followers = { $count ->
   *[other] { $value } pengikut
}
artist-popular = Popular
artist-popular-empty = Belum ada lagu yang tersedia daripada artis ini
artist-favorite-songs = Lagu kegemaran anda
artist-favorite-songs-count = { $count ->
   *[other] { $count } lagu dalam Kegemaran anda
}
artist-releases = Keluaran
artist-filter-all = Semua
artist-filter-singles = Single
artist-filter-eps = EP
artist-appears-on = Muncul dalam
album-also-like = Anda mungkin juga suka
album-label = ℗ { $label }

# user profile page
user-eyebrow = Profil
user-followers = { $count ->
   *[other] { $value } pengikut
}
user-following = { $count ->
   *[other] { $value } mengikuti
}

# home page
home-quick-picks = Pilihan pantas
home-quick-picks-empty = Sukai beberapa lagu dan syor akan muncul di sini
home-recently-added = Baru ditambah
home-newest-releases = Keluaran terbaharu
home-recently-played = Baru dimainkan
home-most-played = Paling kerap dimainkan
home-favorite-albums = Album kegemaran
home-artists = Artis
home-collection-albums = Album daripada koleksi anda

# powerbar (quick search)
powerbar-title = Carian pantas
powerbar-open = Buka
powerbar-song = Buka lagu

# search page
search-placeholder = Apa yang ingin anda dengarkan?
search-browse = Teroka
search-submit = Cari
search-open-link = Buka pautan dalam Sonora
search-recent = Carian terkini
search-forget = Buang daripada sejarah
genre-empty = Belum ada apa-apa untuk dipaparkan di sini
search-best-match = Padanan terbaik
search-no-matches = Tiada hasil yang sepadan
search-results = Hasil carian
search-artists = Artis
search-tag = { $kind } ·
search-saved = { $count ->
   *[other] { $count } lagu dalam Koleksi
}

# song page
song-eyebrow = Lagu
song-view-album = Lihat album
song-album-artist = Artis album
song-position = Kedudukan
song-label = Label
song-credits = Kredit
song-performed-by = Dipersembahkan oleh
song-tempo = Tempo
song-language = Bahasa
song-explicit = Eksplisit
song-local = Fail tempatan
artist-about = Mengenai artis
artist-about-fallback = Terokai lagu popular dan keluaran daripada artis ini.
artist-about-open = Buka profil artis
song-copyright = © { $notice }
track-row-name = { $title } oleh { $artists }

# tags
tags-edit-title = Sunting tag
tags-sheet-song = Lagu
tags-sheet-album = Album
tags-sheet-details = Butiran
tags-title = Tajuk
tags-artist = Artis
tags-artists = Artis
tags-add-artist = Tambah artis
tags-remove-artist = Buang artis ini
tags-track = Nombor trek
tags-track-total = Jumlah trek dalam keluaran
tags-disc = Nombor cakera
tags-disc-total = Jumlah cakera dalam keluaran
tags-album = Album
tags-album-artist = Artis album
tags-year = Tahun
tags-genre = Genre
tags-composer = Penggubah
tags-publisher = Penerbit
tags-isrc = ISRC
tags-comment = Komen
tags-keep-dates = Kekalkan tarikh fail

album-disc = Cakera { $number }
powerbar-queue = Masukkan ke giliran
tags-album-artists = Artis album

login-subsonic-hint = Untuk Navidrome, Gonic, dan pelayan OpenSubsonic lain.
folder-empty = Folder ini kosong
folder-missing = Folder ini tidak lagi wujud dalam koleksi anda
release-countdown-heading = Kiraan detik keluaran
release-countdown-left =
    Dikeluarkan dalam { $days ->
        [one] { $days } hari
       *[other] { $days } hari
    }, { $hours ->
        [one] { $hours } jam
       *[other] { $hours } jam
    }, { $minutes ->
        [one] { $minutes } minit
       *[other] { $minutes } minit
    }, dan { $seconds ->
        [one] { $seconds } saat
       *[other] { $seconds } saat
    }
release-countdown-days = { $count ->
        [one] Hari
       *[other] Hari
    }
release-countdown-hours = { $count ->
        [one] Jam
       *[other] Jam
    }
release-countdown-minutes = { $count ->
        [one] Minit
       *[other] Minit
    }
release-countdown-seconds = { $count ->
        [one] Saat
       *[other] Saat
    }
album-more-by = Lagi daripada { $artist }
album-similar-artists = Artis serupa
album-disc-work = Cakera { $number } · { $work }
album-other-tracks = Lagu lain
genre-featured = Pilihan
song-credits-performance = Penghibur
song-credits-writing = Gubahan & lirik
song-credits-production = Penerbitan & kejuruteraan bunyi
song-credits-sources = Sumber
song-role-main-artist = Artis utama
song-role-featured-artist = Artis jemputan
song-role-performer = Penghibur
song-role-remixer = Pengadun semula
song-role-actor = Pelakon
song-role-conductor = Konduktor
song-role-orchestra = Orkestra
song-role-composer = Penggubah
song-role-lyricist = Penulis lirik
song-role-writer = Penulis
song-role-arranger = Penyusun muzik
song-role-producer = Penerbit
song-role-co-producer = Penerbit bersama
song-role-mixing-engineer = Jurutera adunan
song-role-mastering-engineer = Jurutera mastering
song-role-recording-engineer = Jurutera rakaman
song-role-engineer = Jurutera bunyi
song-role-publisher = Penerbit
song-role-assistant-engineer = Penolong jurutera
song-role-executive-producer = Penerbit eksekutif
song-role-vocalist = Vokalis
song-role-background-vocalist = Vokal latar
song-role-programmer = Pengatur cara
song-role-soloist = Pemain solo
song-role-choir = Koir
song-role-chorus-master = Ketua koir
song-role-concertmaster = Ketua konsert
releases-eyebrow = Daripada artis yang anda ikuti
releases-checking = Menyemak { $done } daripada { $total } artis
releases-filters = Jenis keluaran
releases-filter-albums = Album
releases-filter-singles = Single dan EP
releases-filter-compilations = Kompilasi
releases-filter-appears-on = Muncul dalam
releases-empty = Tiada keluaran daripada artis yang anda ikuti dalam tempoh ini.
releases-no-artists = Ikuti artis untuk melihat keluaran baharu mereka di sini.
releases-filtered = Tiada keluaran bagi jenis ini.
releases-not-loaded = Keluaran baharu tidak dapat dimuatkan.
releases-load-more = Muatkan lagi
releases-this-week = Minggu ini
releases-last-week = Minggu lalu
releases-month = { $month ->
    [1] Januari
    [2] Februari
    [3] Mac
    [4] April
    [5] Mei
    [6] Jun
    [7] Julai
    [8] Ogos
    [9] September
    [10] Oktober
    [11] November
   *[12] Disember
}
releases-month-year = { releases-month } { $year }
releases-unsupported = Perkhidmatan ini belum menyokong Keluaran Baharu.
releases-guest = Keluaran Baharu tidak tersedia dalam mod tetamu. Tanpa akaun yang dilog masuk, Sonora tidak dapat melihat artis mana yang anda ikuti.
releases-offline = Sambung semula untuk menyelesaikan pemuatan keluaran baharu.
releases-incomplete = Keluaran beberapa artis tidak dapat dimuatkan.

members-listens-on = { $name }, sedang mendengar di { $service }

challenge-window-title = Tunjukkan kepada { $provider } bahawa anda bukan robot

artist-playlists = Senarai main

song-on-album = Dalam { $album }

song-similar = Lagi yang serupa

song-waveform = Bentuk gelombang

song-yours = Milik anda

song-yours-plays = { $count ->
    [one] Dimainkan sekali
   *[other] Dimainkan { $count } kali
}

song-yours-liked = Disukai pada { $date }

song-yours-playlists = { $count ->
    [one] Dalam senarai main anda
   *[other] Dalam senarai main anda
}

song-show-in-folder = Tunjukkan dalam folder

song-streams-count = { $count ->
    [one] { $shown } strim
   *[other] { $shown } strim
}

song-description = Penerangan

song-fans = Peminat

song-fans-boards = Papan peminat

song-fans-top = Teratas

song-fans-first = Pertama

song-fans-top-caption = Paling kerap memainkannya

song-fans-first-caption = Paling kerap memainkannya dalam { $days ->
    [one] hari pertama
   *[other] { $days } hari pertama
}

song-fan-plays = { $count ->
    [one] { $shown } mainan
   *[other] { $shown } mainan
}

login-server-edit-title = Sunting pelayan

login-password-keep = Biarkan kosong untuk mengekalkan kata laluan semasa.

login-connection-name = Nama

login-connection-name-hint = Pelayan rumah

album-versions = Versi lain

user-handle = @{ $handle }

user-follow = Ikuti

user-followed = Mengikuti

user-artist = Pergi ke artis

user-about = Mengenai akaun ini

user-uploads = Muat naik

user-top-tracks = Lagu teratas

user-recent-tracks = Lagu yang baru dimainkan

user-liked-tracks = Lagu yang disukai

user-reposts = Repost

user-saved-playlists = Senarai main disimpan

user-top-playlists = Senarai main teratas

user-top-albums = Album teratas

user-recent-albums = Album yang baru dimainkan

user-top-artists = Artis teratas

user-recent-artists = Artis yang baru dimainkan

user-empty = Tiada yang umum lagi

user-empty-detail = Akaun ini belum berkongsi sebarang lagu atau senarai main.

user-empty-own = Apa yang dipaparkan perkhidmatan anda pada profil akan muncul di sini.

people-sides = Orang di sekitar akaun ini

people-followers = Pengikut

people-following = Mengikuti

people-followers-empty = Belum ada pengikut

people-following-empty = Belum mengikuti sesiapa

home-stations = Stesen

search-stations = Stesen radio
