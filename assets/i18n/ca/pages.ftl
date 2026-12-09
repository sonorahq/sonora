members-title = Membres
members-empty = Inicia una sessió o uneix-t'hi per veure qui escolta música amb tu
members-picked = S'ha afegit a la cua la cançó que sona ara

# login
login-restoring = S'està comprovant la sessió desada…
login-authorizing = S'està esperant l'autorització al navegador…
login-browser-confirmed = Ja has iniciat la sessió. Pots tornar a Sonora.
login-signed-in = Has iniciat la sessió com a { $name }
login-failed-title = No s'ha pogut iniciar la sessió
login-window-title = Inicia la sessió a { $provider }
login-problem-region = Spotify no pot obrir cap sessió des del país on ets. Inicia la sessió des del teu país o canvia el país del compte de Spotify.
login-problem-credentials = La sessió desada d'aquest servei ja no és vàlida. Torna a iniciar la sessió per continuar.
login-problem-password = El servidor no ha acceptat aquest nom d'usuari i contrasenya. Comprova'ls i torna-ho a provar.
login-problem-network = Sonora no s'ha pogut connectar al servei de música. Comprova la connexió a Internet i torna-ho a provar.
login-problem-blocked = El servei de música rebutja les connexions des de la teva xarxa. Si fas servir una VPN, prova un altre servidor o desactiva-la.
login-problem-cancelled = No s'ha aprovat l'inici de sessió al navegador o s'ha esgotat el temps d'espera. Torna a començar per completar-lo.
login-problem-refused = Spotify ha rebutjat l'inici de sessió. Espera un moment i torna-ho a provar.
login-problem-premium = Sonora reprodueix música amb Spotify Premium i aquest compte no en disposa. Inicia la sessió amb un compte Premium per continuar.
login-problem-subscription = Aquest ID d'Apple no té cap subscripció activa.
login-subscription-check = Comprova Apple Music
login-sign-in = Inicia la sessió amb { $provider }
login-connect-cookies = Enganxa les galetes manualment
login-cookie-open = Obre { $provider }
login-cookie-submit = Continua
login-cookie-hint = Enganxa aquí la capçalera Cookie de la sol·licitud
login-cookie-step-1 = Obre music.youtube.com i assegura't que hi has iniciat la sessió. És millor fer servir una finestra d'incògnit.
login-cookie-step-2 = Prem F12, obre la pestanya de xarxa («Network») i torna a carregar la pàgina.
login-cookie-step-3 = Selecciona qualsevol sol·licitud que es digui «browse» o «next».
login-cookie-step-4 = A la secció de capçaleres («Headers»), cerca Cookie a les capçaleres de sol·licitud («Request Headers»), fes-hi clic amb el botó dret i copia'n el valor.
login-cookie-step-note = Assegura't d'enganxar el valor sencer, inclosos SAPISID i __Secure-3PAPISID.
login-cookie-header-title = Enganxa les galetes de { $provider } per acabar d'iniciar la sessió
login-cookie-apple-step-3 = Selecciona qualsevol sol·licitud a { $site }.
login-cookie-apple-note = Assegura't d'enganxar el valor sencer, inclòs { $cookie }.
login-cookie-named-title = Enganxa la galeta de { $provider } per acabar d'iniciar la sessió
login-cookie-named-hint = Enganxa aquí el valor de la galeta
login-cookie-named-step-1 = Obre { $site } i assegura't que hi has iniciat la sessió.
login-cookie-named-step-2 = Prem F12 i obre la pestanya d'emmagatzematge («Storage») al Firefox o la d'aplicació («Application») al Chrome.
login-cookie-named-step-3 = Desplega la secció de galetes («Cookies»), selecciona { $site } i cerca la galeta { $cookie }.
login-cookie-named-step-4 = Fes doble clic al valor i copia'l.
login-cookie-named-note = N'hi ha prou amb el valor de { $cookie }. També pots copiar la capçalera Cookie sencera des de la pestanya de xarxa.
login-guest-title = Mode de convidat
login-guest-use = Fes servir el mode de convidat
login-usage-consent = Ajuda'ns a estimar quantes persones fan servir Sonora.
login-device-code = Introdueix aquest codi a { $url }
login-server-title = Connecta't al teu servidor Subsonic
login-server-detail = Navidrome, Gonic o qualsevol servidor OpenSubsonic.
login-server-hint = https://music.example.com
login-jellyfin-title = Connecta't a Jellyfin
login-jellyfin-detail = Inicia la sessió amb el teu compte de Jellyfin.
login-quick-connect = Inicia la sessió amb Quick Connect
login-username-hint = Nom d'usuari
login-password-hint = Contrasenya
login-server-submit = Inicia la sessió
login-account-title = Tria un compte
login-account-detail = En aquesta sessió hi ha més d'un compte de Google actiu. Tria quin vols que faci servir Sonora.
login-profile-title = Tria un perfil
login-profile-detail = Aquest compte té més d'un perfil. Tria quin vols que faci servir Sonora.
login-server-pick-title = Tria un servidor
login-server-pick-detail = Aquest compte de Plex pot fer servir més d'un servidor. Tria des de quin vols que Sonora reprodueixi la música.
login-library-title = Tria una biblioteca musical
login-library-detail = Aquest servidor té més d'una biblioteca musical. Tria quina vols que mostri Sonora.
login-choose-title = Inicia la sessió a { $provider }
login-choose-detail = Tria com vols iniciar la sessió a { $provider }.
login-providers = Serveis de música
login-welcome-title = Et donem la benvinguda a Sonora
login-welcome-detail = Pots afegir més serveis després a Configuració.
login-or = o
login-offline-title = Fora de línia
login-offline-use = Continua fora de línia

# artist page
artist-eyebrow = Artista
artist-monthly-listeners = { $count ->
    [one] { $value } oient mensual
   *[other] { $value } oients mensuals
}
artist-followers = { $count ->
    [one] { $value } seguidor
   *[other] { $value } seguidors
}
artist-popular = Cançons populars
artist-popular-empty = Encara no hi ha res per reproduir d'aquest artista
artist-favorite-songs = Les teves cançons preferides
artist-favorite-songs-count = { $count ->
    [one] { $count } cançó als preferits
   *[other] { $count } cançons als preferits
}
artist-releases = Publicacions
release-countdown-heading = Compte enrere per al llançament
release-countdown-left =
    Es publica d'aquí a { $days ->
        [one] { $days } dia
       *[other] { $days } dies
    }, { $hours ->
        [one] { $hours } hora
       *[other] { $hours } hores
    }, { $minutes ->
        [one] { $minutes } minut
       *[other] { $minutes } minuts
    } i { $seconds ->
        [one] { $seconds } segon
       *[other] { $seconds } segons
    }
release-countdown-days = { $count ->
        [one] Dia
       *[other] Dies
    }
release-countdown-hours = { $count ->
        [one] Hora
       *[other] Hores
    }
release-countdown-minutes = { $count ->
        [one] Minut
       *[other] Minuts
    }
release-countdown-seconds = { $count ->
        [one] Segon
       *[other] Segons
    }
artist-filter-all = Tot
artist-filter-singles = Senzills
artist-filter-eps = EP
artist-appears-on = Apareix a
album-also-like = També et pot agradar
album-label = ℗ { $label }
album-disc = Disc { $number }

# user profile page
user-eyebrow = Perfil
user-followers = { $count ->
    [one] { $value } seguidor
   *[other] { $value } seguidors
}
user-following = { $count ->
   *[other] En segueix { $value }
}
user-playlists = Llistes de reproducció públiques
user-playlists-empty = Encara no hi ha cap llista de reproducció pública

# home page
home-quick-picks = Selecció ràpida
home-quick-picks-empty = Marca algunes cançons com a preferides i apareixeran aquí
home-recently-added = Afegits recentment
home-newest-releases = Últimes novetats
home-recently-played = Reproduïts recentment
home-most-played = Més reproduïts
home-favorite-albums = Àlbums preferits
home-artists = Artistes
home-collection-albums = Àlbums de la teva col·lecció

# powerbar (quick search)
powerbar-title = Cerca ràpida
powerbar-open = Obre
powerbar-queue = Afegeix a la cua
powerbar-song = Ves a la cançó

# search page
search-placeholder = Què vols escoltar?
search-browse = Explora
search-submit = Cerca
search-open-link = Obre l'enllaç a Sonora
search-recent = Cerques recents
search-forget = Treu de l'historial
genre-empty = Encara no hi ha res per mostrar aquí
search-best-match = Millor coincidència
search-no-matches = No hi ha coincidències
search-results = Resultats
search-artists = Artistes
search-albums-playlists = Àlbums i llistes de reproducció
search-tag = { $kind } ·
search-saved =
    { $count ->
        [one] { $count } cançó a la biblioteca
       *[other] { $count } cançons a la biblioteca
    }

# song page
song-eyebrow = Cançó
song-view-album = Mostra l'àlbum
song-about = Sobre aquesta cançó
song-album = Àlbum
song-album-artist = Artista de l'àlbum
song-released = Data de publicació
song-streams = Reproduccions en línia
song-position = Posició
song-label = Segell discogràfic
song-popularity = Popularitat
song-disc-track = Disc { $disc }, pista { $track }
song-track = Pista { $track }
song-credits = Crèdits
song-performed-by = Interpretada per
song-details = Gèneres i detalls
song-genres = Gèneres
song-tempo = Tempo
song-moods = Estats d'ànim
song-tags = Etiquetes
song-language = Llengua
song-content = Contingut
song-explicit = Explícit
song-local = Fitxer local
song-clean = Sense contingut explícit
artist-about = Sobre l'artista
artist-about-fallback = Explora les cançons populars i les publicacions de l'artista.
artist-about-open = Ves a l'artista
song-copyright = © { $notice }
track-row-name = { $title }, de { $artists }

# tags
tags-edit-title = Edita les etiquetes
tags-sheet-song = Cançó
tags-sheet-album = Àlbum
tags-sheet-details = Detalls
tags-title = Títol
tags-artist = Artista
tags-artists = Artistes
tags-add-artist = Afegeix un artista
tags-remove-artist = Treu aquest artista
tags-track = Número de pista
tags-track-total = Nombre de pistes de la publicació
tags-disc = Número de disc
tags-disc-total = Nombre de discos de la publicació
tags-album = Àlbum
tags-album-artist = Artista de l'àlbum
tags-album-artists = Artistes de l'àlbum
tags-year = Any
tags-genre = Gènere
tags-composer = Compositor
tags-publisher = Editor
tags-isrc = ISRC
tags-comment = Comentari
tags-keep-dates = Conserva la data del fitxer

# Noves publicacions
releases-eyebrow = Dels artistes que segueixes
releases-checking = S'estan consultant { $done } de { $total } artistes
releases-filters = Tipus de publicació
releases-filter-albums = Àlbums
releases-filter-singles = Senzills i EP
releases-filter-compilations = Recopilacions
releases-filter-appears-on = Col·laboracions
releases-empty = No hi ha cap publicació dels artistes que segueixes en aquest període.
releases-no-artists = Segueix artistes per veure aquí les seves noves publicacions.
releases-filtered = No hi ha cap publicació dels tipus seleccionats.
releases-not-loaded = No s'han pogut carregar les noves publicacions.
releases-load-more = Carrega'n més
releases-unsupported = Aquest servei encara no admet les noves publicacions.
releases-guest = Les noves publicacions no estan disponibles en mode de convidat. Com que no has iniciat sessió, Sonora no pot saber quins artistes segueixes.
releases-offline = Torna a connectar-te per acabar de carregar les noves publicacions.
releases-incomplete = No s'han pogut carregar les publicacions d'alguns artistes.
