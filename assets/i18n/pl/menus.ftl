# track menu
menu-new-playlist = Nowa playlista
menu-import-playlist = Importuj playlistę…
menu-no-playlists = Brak playlist
menu-search-playlists = Szukaj playlisty
menu-save-library = Biblioteka
menu-add-to-library = Dodaj do ulubionych
menu-remove-from-library = Usuń z ulubionych
menu-remove-tracks-from-playlist = { $count ->
    [one] Usuń { $count } utwór z playlisty
    [few] Usuń { $count } utwory z playlisty
   *[other] Usuń { $count } utworów z playlisty
}
menu-remove-tracks-from-history = { $count ->
    [one] Usuń { $count } utwór z historii
    [few] Usuń { $count } utwory z historii
   *[other] Usuń { $count } utworów z historii
}
menu-download = Pobierz
menu-remove-download = Usuń z pobranych
menu-downloading = Pobieranie. Kliknij, aby zatrzymać
menu-start-radio = Uruchom radio
menu-go-to-album = Przejdź do albumu
menu-go-to-artist = Przejdź do wykonawcy
menu-go-to-playlist = Przejdź do playlisty
menu-view-details = Szczegóły
menu-copy-link = Kopiuj link
menu-select-all = Zaznacz wszystko
menu-remove-from-queue = Usuń z kolejki
menu-export-playlist = Eksportuj playlistę…
menu-add-playlist-to-library = Dodaj do biblioteki
menu-remove-playlist-from-library = Usuń z biblioteki
menu-make-playlist-public = Ustaw jako publiczną
menu-make-playlist-private = Ustaw jako prywatną
menu-play-artist = Odtwórz wykonawcę

# playlist editor
menu-copy-link-none = Brak linku do udostępnienia
menu-copy-link-local = Lokalni wykonawcy i playlisty nie mają linków
menu-play-next = { $count ->
    [1] Odtwórz jako następny
    [one] Odtwórz { $count } utwór jako następny
    [few] Odtwórz { $count } utwory jako następne
   *[other] Odtwórz { $count } utworów jako następne
}
menu-add-to-queue = { $count ->
    [1] Dodaj do kolejki
    [one] Dodaj { $count } utwór do kolejki
    [few] Dodaj { $count } utwory do kolejki
   *[other] Dodaj { $count } utworów do kolejki
}
menu-play-last = { $count ->
    [1] Odtwórz na końcu
    [one] Odtwórz { $count } utwór na końcu
    [few] Odtwórz { $count } utwory na końcu
   *[other] Odtwórz { $count } utworów na końcu
}
menu-delete-track-files = { $count ->
    [1] Usuń plik utworu
   *[other] Usuń pliki utworów ({ $count })
}
menu-add-to-playlist = { $count ->
    [1] Dodaj do playlisty
    [one] Dodaj { $count } utwór do playlisty
    [few] Dodaj { $count } utwory do playlisty
    [many] Dodaj { $count } utworów do playlisty
   *[other] Dodaj { $count } utworów do playlisty
}

# smart rules
smart-rules-create-title = Nowa inteligentna playlista
smart-rules-edit-title = Inteligentne reguły
smart-rules-loading = Odczytywanie reguł z serwera…
smart-rules-saving = Zapisywanie…
smart-rules-failed-title = Nie udało się odczytać reguł
smart-rules-match-all = Spełnia wszystkie
smart-rules-match-any = Spełnia dowolną
smart-rules-match-toggle = Spełnia wszystkie te reguły czy dowolną z nich
smart-rules-of-following = z poniższych
smart-rules-add-condition = Dodaj warunek
smart-rules-add-group = Dodaj grupę
smart-rules-remove-group = Usuń tę grupę
smart-rules-remove-condition = Usuń tę regułę
smart-rules-empty-group = Brak reguł w tej grupie
smart-rules-field = Pole
smart-rules-operator = Operator
smart-rules-value-placeholder = Wartość
smart-rules-range-and = i
smart-rules-true = Tak
smart-rules-false = Nie
smart-rules-unknown-note = Zachowane tak, jak przysłał je serwer
smart-rules-synced-title = Ta playlista synchronizuje się z pliku
smart-rules-synced-message = Następne skanowanie może nadpisać zmiany wprowadzone tutaj.
smart-rules-sort-label = Sortuj według
smart-rules-sort-placeholder = title, dateloved, random…
smart-rules-order-none = Bez kierunku
smart-rules-order-asc = Rosnąco
smart-rules-order-desc = Malejąco
smart-rules-order-toggle = Kierunek sortowania
smart-rules-limit-label = Limit
smart-rules-limit-placeholder = Wszystkie wyniki
smart-rules-problem-empty-group = Grupa nie zawiera reguł
smart-rules-problem-missing-field = Warunek nie wskazuje pola
smart-rules-problem-range = Zakres wymaga dolnej i górnej granicy
smart-rules-problem-days = Liczba dni musi być liczbą
smart-rules-problem-playlist = Reguła playlisty wymaga wskazania playlisty
smart-rules-problem-truth = Reguła wymaga wartości logicznej
smart-rules-problem-compared = Wartość nie pasuje do reguły
smart-rules-problem-boolean = Pole logiczne wymaga wartości logicznej
smart-rules-problem-bad-order = Kierunek to asc lub desc

# playlist editor
playlist-name-placeholder = Nazwa playlisty
playlist-create-title = Utwórz playlistę
playlist-create-shelf = Zapisz w
playlist-edit-title = Edytuj playlistę
playlist-cover-choose = Wybierz obraz
playlist-cover-remove = Usuń okładkę
playlist-cover-unopenable = Sonora nie może otworzyć tego pliku
playlist-cover-too-large = Ten obraz ma ponad 40 MB
playlist-cover-not-a-picture = Ten plik nie jest obrazem JPEG, PNG ani WebP

# cover viewer
playlist-delete-title = Usuń playlistę
playlist-again-title = Dodać ponownie?
playlist-again-confirm = Ten utwór jest już w „{ $name }”. Dodać kopię?
playlist-again-add = Dodaj ponownie

# confirm

# cover viewer
cover-view = Pokaż okładkę
cover-zoom-in = Powiększ
cover-zoom-out = Pomniejsz
cover-zoom-fit = Dopasuj do okna

# confirm
confirm-delete-track-files-title = Usunąć pliki utworów?
confirm-delete-track-files = { $count ->
    [one] Plik zostanie trwale usunięty z dysku. Nie można tego cofnąć.
    [few] { $count } pliki zostaną trwale usunięte z dysku. Nie można tego cofnąć.
    [many] { $count } plików zostanie trwale usuniętych z dysku. Nie można tego cofnąć.
   *[other] { $count } plików zostanie trwale usuniętych z dysku. Nie można tego cofnąć.
    }
confirm-uninstall-widevine-title = Odinstalować moduł Widevine?
confirm-uninstall-widevine = Sonora usunie kopię pobraną od Google. Utwory Apple Music przestaną grać, dopóki moduł nie zostanie pobrany ponownie.
confirm-remove-soloist-title = Usunąć Soloist?
confirm-remove-soloist = Sonora usunie program Soloist, twój klucz API i jego logowanie. Spotify wróci do wbudowanego odtwarzacza.
confirm-remove-downloads-title = Usunąć wszystkie pobrane?
confirm-remove-downloads = Wszystkie pobrane utwory ze wszystkich serwisów zostaną usunięte z tego komputera. Będą znów streamowane, dopóki ich ponownie nie pobierzesz.
confirm-delete-named = Usunąć „{ $name }”? Tej operacji nie można cofnąć.
confirm-open-website-title = Otworzyć stronę?
confirm-open-website = { $url } otworzy się w przeglądarce.
confirm-continue = Kontynuuj
