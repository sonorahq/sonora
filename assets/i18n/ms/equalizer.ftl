equalizer-advanced = Lanjutan
equalizer-simple = Ringkas
equalizer-sound = Bunyi
equalizer-profile-default = Lalai
equalizer-profile-new = Profil { $number }
equalizer-profile-pasted = Profil ditampal
equalizer-profile-name-hint = Nama profil
equalizer-save-as = Simpan sebagai profil
equalizer-rename = Nama semula profil
equalizer-delete = Padam profil
equalizer-bass = Bes
equalizer-treble = Trebel
equalizer-tone-reset = Tetapkan semula ke 0 dB
equalizer-preamp = Prapenguat
equalizer-preamp-auto = Automatik
equalizer-preamp-manual = Manual
equalizer-decibels = dB
equalizer-hertz = Hz
equalizer-q = Q
equalizer-octaves = okt
equalizer-no-gain = —
equalizer-filters = Penapis
equalizer-no-filters = Belum ada penapis. Tambah satu, pilih praset di atas, atau import profil.
equalizer-add-filter = Tambah penapis
equalizer-remove-filter = Buang penapis
equalizer-filter = Penapis { $number }
equalizer-filter-kind = Jenis penapis { $number }
equalizer-kind-peak = Peak
equalizer-kind-low-shelf = Low shelf
equalizer-kind-high-shelf = High shelf
equalizer-kind-low-pass = Low pass
equalizer-kind-high-pass = High pass
equalizer-kind-notch = Notch
equalizer-kind-band-pass = Band pass
equalizer-kind-all-pass = All pass
equalizer-transfer = Import dan eksport
equalizer-import = Import
equalizer-export = Eksport
equalizer-import-file = Import fail…
equalizer-export-file = Eksport fail…
equalizer-imported = { $name } diimport
equalizer-imported-skipped = { $name } diimport tanpa { $count ->
        [one] satu baris
       *[other] { $count } baris
    }
equalizer-import-nothing = Tiada tetapan penyama ditemui untuk diimport
equalizer-import-too-many = Tidak diimport: { $count ->
        [one] ada satu penapis
       *[other] ada { $count } penapis
    }, melebihi kapasiti profil
equalizer-import-too-large = Tidak diimport: teks melebihi 1 MB, terlalu besar untuk profil penyama
equalizer-filter-limit = Satu profil boleh memuatkan sehingga { $max } penapis.
equalizer-paste-empty = Papan keratan tidak mengandungi teks
equalizer-copied = Profil disalin sebagai teks Equalizer APO
equalizer-exported = Profil dieksport
equalizer-file-unreadable = Fail tidak dapat dibaca
equalizer-file-unwritable = Fail tidak dapat ditulis
equalizer-value-refused = Nilai sebelumnya dikekalkan
equalizer-skipped-line = Baris { $line }: { $reason }
equalizer-skipped-more = dan { $count ->
        [one] satu lagi
       *[other] { $count } lagi
    }
equalizer-skip-unknown-type = jenis penapis { $name } tidak dikenali
equalizer-skip-unreadable = bukan penapis yang dapat dibaca Sonora
equalizer-skip-no-frequency = tiada frekuensi
equalizer-skip-no-gain = tiada gandaan
equalizer-skip-no-width = tiada Q atau lebar jalur
equalizer-skip-expression = nilai ditulis sebagai ungkapan
equalizer-skip-no-preamp = prapenguat bukan nombor
equalizer-skip-unsupported = { $name } tidak disokong
equalizer-rules = Peraturan peranti
equalizer-rule-other = Peranti lain
equalizer-rule-playing = Sedang dimainkan
equalizer-rule-replaces = Menggantikan peraturannya
equalizer-rule-choose-device = Pilih peranti
equalizer-mode = Mod
equalizer-preamp-level = Tahap prapenguat
equalizer-no-gain-spoken = Tiada gandaan
equalizer-filter-frequency = Frekuensi penapis { $number }
equalizer-filter-gain = Gandaan penapis { $number }
equalizer-filter-width = Lebar penapis { $number }
equalizer-graph = Tindak balas frekuensi
equalizer-graph-detail = { $count ->
    [0] Tiada penapis
    [one] satu penapis
   *[other] { $count } penapis
    }, prapenguat pada { $db } dB
equalizer-rule-device = Peranti
equalizer-rule-choose-sound = Pilih bunyi
equalizer-rule-add = Tambah peraturan
equalizer-rule-remove = Buang peraturan
equalizer-output-port = { $device } · { $port }
equalizer-invalid-frequency = Frekuensi mestilah antara { $low } dan { $high } Hz
equalizer-invalid-gain = Gandaan mestilah antara { $low } dan { $high } dB
equalizer-invalid-q = Q mestilah antara { $low } dan { $high }
equalizer-invalid-octaves = Lebar jalur mestilah antara { $low } dan { $high } oktaf
equalizer-invalid-shelf-octaves = Penapis shelf menggunakan Q, bukan lebar jalur
equalizer-invalid-preamp = Prapenguat mestilah antara { $low } dan { $high } dB
equalizer-overload = Keratan sebanyak { $db } dB
equalizer-overload-slight = Keratan di bawah 0.1 dB
equalizer-lower-preamp = Turunkan prapenguat
equalizer-level = Tahap
equalizer-status-bit-perfect = Bit-perfect
equalizer-status-bit-perfect-detail = Bit-perfect daripada Sonora
equalizer-status-server = Pelayan bunyi kemudian menukarnya kepada { $khz } kHz
equalizer-status-altered = Tidak bit-perfect kerana:
equalizer-status-separator = {", "}
equalizer-status-equalized = EQ
equalizer-status-volume = Kelantangan
equalizer-status-normalized = Dinormalkan
equalizer-status-direct = Dimainkan oleh Soloist, melangkau Sonora
equalizer-status-rate = { $from } → { $to } kHz
equalizer-status-bits = { $from } → { $to } bit
equalizer-status-float = Float → { $to } bit
equalizer-status-channels = { $from ->
    [1] Mono
    [2] Stereo
   *[other] { $from } sal
} → { $to ->
    [1] mono
    [2] stereo
   *[other] { $to } sal
}

# Frequency response graph
response-graph-readout = { $frequency } · { $direction ->
        [up] +{ $gain }
        [down] -{ $gain }
       *[flat] { $gain }
    } dB

equalizer-limiter = Limiter

equalizer-limiter-detail = Merendahkan puncak melebihi skala penuh daripada membiarkannya terpotong, supaya rangsangan dimainkan tanpa menurunkan preamp. Berfungsi semasa penyama dihidupkan.
