members-title = Anggota
members-empty = Mulai atau bergabung dengan Sesi untuk melihat siapa saja yang sedang mendengarkan bersama Anda
members-picked = Mengantrekan lagu yang sedang diputar

# login
login-restoring = Memeriksa sesi yang tersimpan…
login-authorizing = Menunggu otorisasi di peramban…
login-browser-confirmed = Berhasil masuk. Anda dapat kembali ke Sonora.
login-signed-in = Masuk sebagai { $name }
login-failed-title = Gagal masuk
login-window-title = Masuk ke { $provider }
login-problem-region = Spotify tidak mendukung sesi dari wilayah tempat Anda berada saat ini. Masuk dari negara asal Anda, atau ubah pengaturan negara di akun Spotify Anda.
login-problem-credentials = Sesi tersimpan untuk layanan ini sudah tidak berlaku. Masuk kembali untuk melanjutkan.
login-problem-password = Server tidak menerima nama pengguna dan kata sandi tersebut. Periksa kembali dan coba lagi.
login-problem-network = Sonora tidak dapat terhubung ke layanan musik. Periksa koneksi internet Anda dan coba lagi.
login-problem-blocked = Layanan musik menolak koneksi dari jaringan Anda. Jika Anda memakai VPN, coba server lain atau matikan VPN.
login-problem-cancelled = Proses masuk tidak disetujui di peramban, atau waktunya habis. Mulai lagi untuk menyelesaikan.
login-problem-refused = Spotify menolak permintaan masuk. Tunggu beberapa saat dan coba lagi.
login-problem-premium = Sonora memerlukan akun Spotify Premium untuk streaming. Akun ini tidak memiliki langganan Premium. Masuk dengan akun Premium untuk melanjutkan.
login-problem-subscription = Tidak ada langganan aktif pada Apple ID ini.
login-subscription-check = Periksa Apple Music
login-sign-in = Masuk dengan { $provider }
login-connect-cookies = Tempel cookie manual
login-cookie-open = Buka { $provider }
login-cookie-submit = Lanjutkan
login-cookie-hint = Tempel header Cookie permintaan di sini
login-cookie-step-1 = Buka music.youtube.com dan pastikan Anda sudah masuk. Jendela penyamaran (incognito) paling baik digunakan.
login-cookie-step-2 = Tekan F12, buka tab Network, lalu muat ulang halaman.
login-cookie-step-3 = Pilih permintaan apa pun yang bernama "browse" atau "next".
login-cookie-step-4 = Di bagian Headers, cari Cookie di bawah Request Headers, klik kanan, lalu salin nilainya.
login-cookie-step-note = Pastikan untuk menyalin seluruh isinya, termasuk SAPISID dan __Secure-3PAPISID.
login-cookie-header-title = Tempel cookie { $provider } Anda untuk menyelesaikan proses masuk
login-cookie-apple-step-3 = Pilih permintaan apa pun ke { $site }.
login-cookie-apple-note = Pastikan untuk menempel seluruh nilainya, termasuk { $cookie }.
login-cookie-named-title = Tempel cookie { $provider } Anda untuk menyelesaikan proses masuk
login-cookie-named-hint = Tempel nilai cookie di sini
login-cookie-named-step-1 = Buka { $site } dan pastikan Anda sudah masuk.
login-cookie-named-step-2 = Tekan F12, lalu buka tab Storage di Firefox atau tab Application di Chrome.
login-cookie-named-step-3 = Buka Cookies, pilih { $site }, lalu cari cookie bernama { $cookie }.
login-cookie-named-step-4 = Klik dua kali nilainya, lalu salin.
login-cookie-named-note = Nilai { $cookie } saja sudah cukup. Seluruh header Cookie yang disalin dari tab Network juga bisa digunakan.
login-guest-title = Mode Tamu
login-guest-use = Gunakan Mode Tamu
login-usage-consent = Bantu kami memperkirakan jumlah pengguna aktif Sonora.
login-device-code = Masukkan kode ini di { $url }
login-server-title = Hubungkan ke server Subsonic Anda
login-server-detail = Navidrome, Gonic, atau server OpenSubsonic apa pun.
login-server-hint = https://music.contoh.com
login-jellyfin-title = Hubungkan ke Jellyfin
login-jellyfin-detail = Masuk dengan akun Jellyfin Anda.
login-quick-connect = Masuk dengan Quick Connect
login-username-hint = Nama pengguna
login-password-hint = Kata sandi
login-server-submit = Masuk
login-account-title = Pilih akun
login-account-detail = Sesi ini terhubung ke lebih dari satu akun Google. Pilih akun yang ingin digunakan Sonora.
login-profile-title = Pilih profil
login-profile-detail = Akun ini memiliki lebih dari satu profil. Pilih profil yang akan digunakan Sonora.
login-server-pick-title = Pilih server
login-server-pick-detail = Akun Plex ini dapat memakai lebih dari satu server. Pilih server yang akan diputar Sonora.
login-library-title = Pilih pustaka musik
login-library-detail = Server ini memiliki lebih dari satu pustaka musik. Pilih pustaka yang akan ditampilkan Sonora.
login-choose-title = Masuk ke { $provider }
login-choose-detail = Pilih cara untuk Masuk ke { $provider }.
login-providers = Layanan musik
login-welcome-title = Selamat datang di Sonora
login-welcome-detail = Anda dapat menambahkan layanan lain nanti di Pengaturan.
login-or = atau
login-offline-title = Offline
login-offline-use = Lanjutkan offline

# album and playlist pages

# artist page
artist-eyebrow = Artis
artist-monthly-listeners = { $count ->
   *[other] { $value } pendengar bulanan
}
artist-followers = { $count ->
   *[other] { $value } pengikut
}
artist-popular = Populer
artist-popular-empty = Belum ada lagu yang tersedia dari artis ini
artist-favorite-songs = Lagu-lagu favorit Anda
artist-favorite-songs-count = { $count ->
   *[other] { $count } lagu di Favorit Anda
}
artist-releases = Rilisan
artist-filter-all = Semua
artist-filter-singles = Single
artist-filter-eps = EP
artist-appears-on = Muncul di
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
home-quick-picks = Pilihan cepat
home-quick-picks-empty = Sukai beberapa lagu dan rekomendasinya akan muncul di sini
home-recently-added = Baru ditambahkan
home-newest-releases = Rilisan terbaru
home-recently-played = Baru diputar
home-most-played = Paling sering diputar
home-favorite-albums = Album favorit
home-artists = Artis
home-collection-albums = Album dari koleksi Anda

# powerbar (quick search)
powerbar-title = Pencarian cepat
powerbar-open = Buka
powerbar-song = Buka lagu

# search page
search-placeholder = Apa yang ingin Anda dengarkan?
search-browse = Jelajahi
search-submit = Cari
search-open-link = Buka tautan di Sonora
search-recent = Pencarian terbaru
search-forget = Hapus dari riwayat
genre-empty = Belum ada yang bisa ditampilkan di sini
search-best-match = Hasil teratas
search-no-matches = Tidak ada hasil yang cocok
search-results = Hasil pencarian
search-artists = Artis
search-tag = { $kind } ·
search-saved = { $count ->
   *[other] { $count } lagu di Koleksi
}

# song page
song-eyebrow = Lagu
song-view-album = Lihat album
song-album-artist = Artis album
song-position = Posisi
song-label = Label
song-credits = Kredit
song-performed-by = Dibawakan oleh
song-tempo = Tempo
song-language = Bahasa
song-explicit = Eksplisit
song-local = File lokal
artist-about = Tentang artis
artist-about-fallback = Jelajahi lagu populer dan rilisan dari artis ini.
artist-about-open = Buka profil artis
song-copyright = © { $notice }
track-row-name = { $title } oleh { $artists }

# tags
tags-edit-title = Edit tag
tags-sheet-song = Lagu
tags-sheet-album = Album
tags-sheet-details = Detail
tags-title = Judul
tags-artist = Artis
tags-artists = Artis
tags-add-artist = Tambah artis
tags-remove-artist = Hapus artis ini
tags-track = Nomor trek
tags-track-total = Jumlah trek dalam rilisan
tags-disc = Nomor disk
tags-disc-total = Jumlah disk dalam rilisan
tags-album = Album
tags-album-artist = Artis album
tags-year = Tahun
tags-genre = Genre
tags-composer = Komposer
tags-publisher = Penerbit
tags-isrc = ISRC
tags-comment = Komentar
tags-keep-dates = Pertahankan tanggal file

album-disc = Disk { $number }
powerbar-queue = Antrekan
tags-album-artists = Artis album

login-subsonic-hint = Untuk Navidrome, Gonic, dan server OpenSubsonic lainnya.
folder-empty = Folder ini kosong
folder-missing = Folder ini tidak lagi ada di koleksi Anda
release-countdown-heading = Hitung mundur rilisan
release-countdown-left =
    Rilis dalam { $days ->
        [one] { $days } hari
       *[other] { $days } hari
    }, { $hours ->
        [one] { $hours } jam
       *[other] { $hours } jam
    }, { $minutes ->
        [one] { $minutes } menit
       *[other] { $minutes } menit
    }, dan { $seconds ->
        [one] { $seconds } detik
       *[other] { $seconds } detik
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
        [one] Menit
       *[other] Menit
    }
release-countdown-seconds = { $count ->
        [one] Detik
       *[other] Detik
    }
album-more-by = Lainnya dari { $artist }
album-similar-artists = Artis serupa
album-disc-work = Disk { $number } · { $work }
album-other-tracks = Lagu lainnya
genre-featured = Unggulan
song-credits-performance = Penampil
song-credits-writing = Komposisi & lirik
song-credits-production = Produksi & teknik suara
song-credits-sources = Sumber
song-role-main-artist = Artis utama
song-role-featured-artist = Artis tamu
song-role-performer = Penampil
song-role-remixer = Remixer
song-role-actor = Aktor
song-role-conductor = Konduktor
song-role-orchestra = Orkestra
song-role-composer = Komposer
song-role-lyricist = Penulis lirik
song-role-writer = Penulis
song-role-arranger = Pengaransemen
song-role-producer = Produser
song-role-co-producer = Ko-produser
song-role-mixing-engineer = Teknisi mixing
song-role-mastering-engineer = Teknisi mastering
song-role-recording-engineer = Teknisi rekaman
song-role-engineer = Teknisi suara
song-role-publisher = Penerbit
song-role-assistant-engineer = Asisten teknisi
song-role-executive-producer = Produser eksekutif
song-role-vocalist = Vokal
song-role-background-vocalist = Vokal latar
song-role-programmer = Pemrograman
song-role-soloist = Solois
song-role-choir = Paduan suara
song-role-chorus-master = Pemimpin paduan suara
song-role-concertmaster = Konsermaster
releases-eyebrow = Dari artis yang Anda ikuti
releases-checking = Memeriksa { $done } dari { $total } artis
releases-filters = Jenis rilisan
releases-filter-albums = Album
releases-filter-singles = Singel dan EP
releases-filter-compilations = Kompilasi
releases-filter-appears-on = Tampil di
releases-empty = Tidak ada rilisan dari artis yang Anda ikuti pada periode ini.
releases-no-artists = Ikuti artis untuk melihat rilisan baru mereka di sini.
releases-filtered = Tidak ada rilisan dengan jenis ini.
releases-not-loaded = Rilisan baru tidak dapat dimuat.
releases-load-more = Muat lebih banyak
releases-this-week = Minggu ini
releases-last-week = Minggu lalu
releases-month = { $month ->
    [1] Januari
    [2] Februari
    [3] Maret
    [4] April
    [5] Mei
    [6] Juni
    [7] Juli
    [8] Agustus
    [9] September
    [10] Oktober
    [11] November
   *[12] Desember
}
releases-month-year = { releases-month } { $year }
releases-unsupported = Layanan ini belum mendukung Rilisan Baru.
releases-guest = Rilisan Baru tidak tersedia dalam mode tamu. Tanpa akun yang masuk, Sonora tidak dapat melihat artis mana yang Anda ikuti.
releases-offline = Hubungkan kembali untuk menyelesaikan pemuatan rilisan baru.
releases-incomplete = Rilisan beberapa artis tidak dapat dimuat.

members-listens-on = { $name }, mendengarkan di { $service }

challenge-window-title = Tunjukkan ke { $provider } bahwa Anda bukan robot

artist-playlists = Daftar putar

song-on-album = Di { $album }

song-similar = Lainnya yang serupa

song-waveform = Bentuk gelombang

song-yours = Milik Anda

song-yours-plays = { $count ->
    [one] Diputar sekali
   *[other] Diputar { $count } kali
}

song-yours-liked = Disukai pada { $date }

song-yours-playlists = { $count ->
    [one] Di daftar putar Anda
   *[other] Di daftar putar Anda
}

song-show-in-folder = Tampilkan di folder

song-streams-count = { $count ->
    [one] { $shown } pemutaran
   *[other] { $shown } pemutaran
}

song-description = Deskripsi

song-fans = Penggemar

song-fans-boards = Papan penggemar

song-fans-top = Teratas

song-fans-first = Pertama

song-fans-top-caption = Paling sering memutarnya

song-fans-first-caption = Paling sering memutarnya dalam { $days ->
    [one] hari pertama
   *[other] { $days } hari pertama
}

song-fan-plays = { $count ->
    [one] { $shown } pemutaran
   *[other] { $shown } pemutaran
}

login-server-edit-title = Edit server

login-password-keep = Biarkan kosong untuk mempertahankan kata sandi saat ini.

login-connection-name = Nama

login-connection-name-hint = Server rumah

album-versions = Versi lainnya

user-handle = @{ $handle }

user-follow = Ikuti

user-followed = Mengikuti

user-artist = Buka artis

user-about = Tentang akun ini

user-uploads = Unggahan

user-top-tracks = Lagu teratas

user-recent-tracks = Lagu yang baru diputar

user-liked-tracks = Lagu yang disukai

user-reposts = Repost

user-saved-playlists = Daftar putar tersimpan

user-top-playlists = Daftar putar teratas

user-top-albums = Album teratas

user-recent-albums = Album yang baru diputar

user-top-artists = Artis teratas

user-recent-artists = Artis yang baru diputar

user-empty = Belum ada yang publik

user-empty-detail = Akun ini belum membagikan lagu atau daftar putar.

user-empty-own = Apa yang ditampilkan layanan di profil Anda akan muncul di sini.

people-sides = Orang di sekitar akun ini

people-followers = Pengikut

people-following = Mengikuti

people-followers-empty = Belum ada pengikut

people-following-empty = Belum mengikuti siapa pun

home-stations = Stasiun

search-stations = Stasiun radio
