members-title = Účastníci
members-empty = Spusť Relaci nebo se k nějaké připoj a uvidíš, kdo poslouchá s tebou
members-picked = Zařadil skladbu, která teď hraje

# login
login-restoring = Kontroluji uloženou relaci…
login-authorizing = Čekám na autorizaci v prohlížeči…
login-browser-confirmed = Přihlášení je dokončeno. Můžeš se vrátit do Sonory.
login-signed-in = Přihlášeno jako { $name }
login-failed-title = Přihlášení se nezdařilo
login-window-title = Přihlásit se k { $provider }
login-problem-region = Spotify neotevře relaci ze země, ve které právě jsi. Přihlas se ze své domovské země, nebo změň zemi na svém účtu Spotify.
login-problem-credentials = Tvoje uložená relace pro tuto službu už není platná. Pro pokračování se přihlas znovu.
login-problem-password = Server nepřijal toto uživatelské jméno a heslo. Zkontroluj je a zkus to znovu.
login-problem-network = Sonora se nedostala k hudební službě. Zkontroluj připojení k internetu a zkus to znovu.
login-problem-blocked = Hudební služba odmítá připojení z tvé sítě. Pokud používáš VPN, zkus jiný server nebo ji vypni.
login-problem-cancelled = Přihlášení nebylo v prohlížeči schváleno, nebo vypršel čas. Začni znovu, aby se přihlášení dokončilo.
login-problem-refused = Spotify přihlášení odmítla. Počkej chvíli a zkus to znovu.
login-problem-premium = Sonora streamuje přes Spotify Premium a tento účet ho nemá. Pro pokračování se přihlas účtem s Premium.
login-problem-subscription = Toto Apple ID nemá aktivní předplatné.
login-subscription-check = Zkontrolovat Apple Music
login-sign-in = Přihlásit se přes { $provider }
login-connect-cookies = Vložit cookies ručně
login-cookie-open = Otevřít { $provider }
login-cookie-submit = Pokračovat
login-cookie-hint = Sem vlož hlavičku Cookie z požadavku
login-cookie-step-1 = Otevři music.youtube.com a ujisti se, že jsi přihlášen. Nejlépe funguje anonymní okno.
login-cookie-step-2 = Stiskni F12, otevři kartu Network a obnov stránku.
login-cookie-step-3 = Vyber jakýkoli požadavek s názvem „browse“ nebo „next“.
login-cookie-step-4 = V kartě Headers najdi Cookie v části Request Headers, klikni na něj pravým tlačítkem a zkopíruj jeho hodnotu.
login-cookie-step-note = Vlož celou hodnotu včetně SAPISID a __Secure-3PAPISID.
login-cookie-header-title = Vlož své cookies { $provider } a dokonči přihlášení
login-cookie-apple-step-3 = Vyber jakýkoli požadavek na { $site }.
login-cookie-apple-note = Vlož celou hodnotu včetně { $cookie }.
login-cookie-named-title = Vlož cookie { $provider } a dokonči přihlášení
login-cookie-named-hint = Sem vlož hodnotu cookie
login-cookie-named-step-1 = Otevři { $site } a ujisti se, že jsi přihlášen.
login-cookie-named-step-2 = Stiskni F12 a ve Firefoxu otevři kartu Storage, v Chromu kartu Application.
login-cookie-named-step-3 = Rozbal Cookies, vyber { $site } a najdi cookie s názvem { $cookie }.
login-cookie-named-step-4 = Dvojklikni na jeho hodnotu a zkopíruj ji.
login-cookie-named-note = Stačí samotná hodnota { $cookie }. Funguje i celá hlavička Cookie zkopírovaná z karty Network.
login-guest-title = Režim hosta
login-guest-use = Použít režim hosta
login-usage-consent = Pomoz nám odhadnout, kolik lidí používá Sonoru.
login-device-code = Zadej tento kód na { $url }
login-server-title = Připojit se k tvému serveru Subsonic
login-server-detail = Navidrome, Gonic nebo jakýkoli server OpenSubsonic.
login-server-hint = https://music.example.com
login-jellyfin-title = Připojit se k Jellyfin
login-jellyfin-detail = Přihlas se svým účtem Jellyfin.
login-quick-connect = Přihlásit se přes Quick Connect
login-username-hint = Uživatelské jméno
login-password-hint = Heslo
login-server-submit = Přihlásit se
login-account-title = Vyber účet
login-account-detail = Tato relace je přihlášena k více účtům Google. Vyber ten, který má Sonora používat.
login-profile-title = Vyber profil
login-profile-detail = Tento účet má víc než jeden profil. Vyber ten, který má Sonora používat.
login-server-pick-title = Vyber server
login-server-pick-detail = Tento účet Plex může používat víc než jeden server. Vyber ten, ze kterého má Sonora přehrávat.
login-library-title = Vyber hudební knihovnu
login-library-detail = Tento server má víc než jednu hudební knihovnu. Vyber tu, kterou má Sonora zobrazovat.
login-choose-title = Přihlásit se k { $provider }
login-choose-detail = Vyber způsob přihlášení k { $provider }.
login-providers = Hudební služby
login-welcome-title = Vítej v Sonoře
login-welcome-detail = Další služby můžeš přidat později v Nastavení.
login-or = nebo
login-offline-title = Offline
login-offline-use = Pokračovat offline

# album and playlist pages

# artist page
artist-eyebrow = Interpret
artist-monthly-listeners = { $count ->
    [one] { $value } měsíční posluchač
    [few] { $value } měsíční posluchači
   *[other] { $value } měsíčních posluchačů
}
artist-followers = { $count ->
    [one] { $value } sledující
    [few] { $value } sledující
    [many] { $value } sledujícího
   *[other] { $value } sledujících
}
artist-popular = Populární
artist-popular-empty = Zatím tu není co přehrát
artist-favorite-songs = Tvoje oblíbené skladby
artist-favorite-songs-count = { $count ->
    [one] { $count } skladba v Oblíbených
    [few] { $count } skladby v Oblíbených
    [many] { $count } skladby v Oblíbených
   *[other] { $count } skladeb v Oblíbených
}
artist-releases = Vydání
release-countdown-heading = Odpočet do vydání
release-countdown-left =
    Vychází za { $days ->
        [one] { $days } den
        [few] { $days } dny
       *[other] { $days } dní
    }, { $hours ->
        [one] { $hours } hodinu
        [few] { $hours } hodiny
       *[other] { $hours } hodin
    }, { $minutes ->
        [one] { $minutes } minutu
        [few] { $minutes } minuty
       *[other] { $minutes } minut
    } a { $seconds ->
        [one] { $seconds } sekundu
        [few] { $seconds } sekundy
       *[other] { $seconds } sekund
    }
release-countdown-days = { $count ->
        [one] Den
        [few] Dny
       *[other] Dní
    }
release-countdown-hours = { $count ->
        [one] Hodina
        [few] Hodiny
       *[other] Hodin
    }
release-countdown-minutes = { $count ->
        [one] Minuta
        [few] Minuty
       *[other] Minut
    }
release-countdown-seconds = { $count ->
        [one] Sekunda
        [few] Sekundy
       *[other] Sekund
    }
artist-filter-all = Vše
artist-filter-singles = Singly
artist-filter-eps = EP
artist-appears-on = Objevuje se na
album-also-like = Možná se ti bude líbit
album-more-by = Další od { $artist }
album-similar-artists = Podobní interpreti
album-label = ℗ { $label }
album-disc = Disk { $number }

# user profile page
user-eyebrow = Profil
user-followers = { $count ->
    [one] { $value } sledující
    [few] { $value } sledující
   *[other] { $value } sledujících
}
user-following = { $count ->
    [one] { $value } sledovaný
    [few] { $value } sledovaní
   *[other] { $value } sledovaných
}
user-playlists = Veřejné playlisty
user-playlists-empty = Zatím žádné veřejné playlisty

# home page
home-quick-picks = Rychlý výběr
home-quick-picks-empty = Označ pár skladeb jako oblíbené a objeví se tady
home-recently-added = Nedávno přidané
home-newest-releases = Nejnovější vydání
home-recently-played = Nedávno přehrávané
home-most-played = Nejpřehrávanější
home-favorite-albums = Oblíbená alba
home-artists = Interpreti
home-collection-albums = Alba z tvé knihovny

# powerbar (quick search)
powerbar-title = Rychlé hledání
powerbar-open = Otevřít
powerbar-queue = Fronta
powerbar-song = Přejít na skladbu

# search page
search-placeholder = Co chceš poslouchat?
search-browse = Procházet
search-submit = Hledat
search-open-link = Otevřít odkaz v Sonoře
search-recent = Nedávná hledání
search-forget = Odebrat z historie
genre-empty = Tady zatím nic není
search-best-match = Nejlepší shoda
search-no-matches = Žádné výsledky
search-results = Výsledky
search-artists = Interpreti
search-albums-playlists = Alba a playlisty
search-songs-stations = Skladby a rádiové stanice
search-tag = { $kind } ·
search-saved =
    { $count ->
        [one] { $count } skladba v knihovně
        [few] { $count } skladby v knihovně
       *[other] { $count } skladeb v knihovně
    }

# song page
song-eyebrow = Skladba
song-view-album = Zobrazit album
song-about = O této skladbě
song-album = Album
song-album-artist = Interpret alba
song-released = Vydáno
song-streams = Přehrání
song-position = Pozice
song-label = Vydavatelství
song-popularity = Popularita
song-disc-track = Disk { $disc }, skladba { $track }
song-track = Skladba { $track }
song-credits = Autoři
song-performed-by = Účinkující
song-details = Žánry a podrobnosti
song-genres = Žánry
song-tempo = Tempo
song-moods = Nálady
song-tags = Štítky
song-language = Jazyk
song-content = Obsah
song-explicit = Explicitní
song-local = Místní soubor
song-clean = Bez vulgarismů
artist-about = O interpretu
artist-about-fallback = Prozkoumej populární skladby a vydání interpreta.
artist-about-open = Přejít na interpreta
song-copyright = © { $notice }
track-row-name = { $title }, interpret: { $artists }

# tags
tags-edit-title = Upravit tagy
tags-sheet-song = Skladba
tags-sheet-album = Album
tags-sheet-details = Podrobnosti
tags-title = Název
tags-artist = Interpret
tags-artists = Interpreti
tags-add-artist = Přidat interpreta
tags-remove-artist = Odebrat tohoto interpreta
tags-track = Číslo skladby
tags-track-total = Celkem skladeb
tags-disc = Číslo disku
tags-disc-total = Celkem disků
tags-album = Album
tags-album-artist = Interpret alba
tags-album-artists = Interpreti alba
tags-year = Rok
tags-genre = Žánr
tags-composer = Skladatel
tags-publisher = Vydavatel
tags-isrc = ISRC
tags-comment = Komentář
tags-keep-dates = Zachovat datum souboru
releases-eyebrow = Od interpretů, které sleduješ
releases-checking = Kontroluje se { $done } z { $total } interpretů
releases-filters = Typy vydání
releases-filter-albums = Alba
releases-filter-singles = Singly a EP
releases-filter-compilations = Kompilace
releases-filter-appears-on = Objevuje se na
releases-empty = Interpreti, které sleduješ, v tomto období nic nevydali.
releases-no-artists = Sleduj interprety a jejich nová vydání se zobrazí tady.
releases-filtered = Žádná vydání těchto typů.
releases-not-loaded = Nová vydání se nepodařilo načíst.
releases-load-more = Načíst další
releases-unsupported = Tahle služba zatím nová vydání nepodporuje.
releases-guest = Nová vydání nejsou v režimu hosta dostupná. Bez přihlášeného účtu Sonora nevidí, které interprety sleduješ.
releases-offline = Připoj se znovu k internetu, aby se dokončilo načítání nových vydání.
releases-incomplete = Vydání některých interpretů se nepodařilo načíst.
