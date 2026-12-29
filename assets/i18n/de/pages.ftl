members-title = Mitglieder
members-empty = Starte eine Session oder tritt einer bei, um zu sehen, wer mit dir hört
members-picked = Hat den laufenden Song eingereiht

# login
login-restoring = Gespeicherte Sitzung wird geprüft…
login-authorizing = Warten auf die Bestätigung im Browser…
login-browser-confirmed = Anmeldung abgeschlossen. Du kannst zu Sonora zurückkehren.
login-signed-in = Angemeldet als { $name }
login-failed-title = Anmeldung fehlgeschlagen
login-window-title = Bei { $provider } anmelden
login-problem-region = Spotify öffnet keine Sitzung aus dem Land, in dem du dich befindest. Melde dich aus deinem Heimatland an oder ändere das Land in deinem Spotify-Konto.
login-problem-credentials = Deine gespeicherte Sitzung für diesen Dienst ist nicht mehr gültig. Melde dich erneut an, um fortzufahren.
login-problem-password = Der Server hat diesen Benutzernamen und dieses Passwort nicht akzeptiert. Prüfe sie und versuche es erneut.
login-problem-network = Sonora konnte den Musikdienst nicht erreichen. Prüfe deine Internetverbindung und versuche es erneut.
login-problem-blocked = Der Musikdienst lehnt Verbindungen aus deinem Netzwerk ab. Wenn du ein VPN nutzt, versuche einen anderen Server oder schalte es aus.
login-problem-cancelled = Die Anmeldung wurde im Browser nicht bestätigt oder die Zeit ist abgelaufen. Fang noch einmal an, um sie abzuschließen.
login-problem-refused = Spotify hat die Anmeldung abgelehnt. Warte einen Moment und versuche es erneut.
login-problem-premium = Sonora streamt über Spotify Premium, und dieses Konto hat es nicht. Melde dich mit einem Premium-Konto an, um fortzufahren.
login-problem-subscription = Diese Apple-ID hat kein aktives Abo.
login-subscription-check = Apple Music prüfen
login-sign-in = Mit { $provider } anmelden
login-connect-cookies = Cookies manuell einfügen
login-cookie-open = { $provider } öffnen
login-cookie-submit = Weiter
login-cookie-hint = Füge hier den Cookie-Request-Header ein
login-cookie-step-1 = Öffne music.youtube.com und stelle sicher, dass du angemeldet bist. Am besten funktioniert ein Inkognitofenster.
login-cookie-step-2 = Drücke F12, öffne den Tab „Netzwerkanalyse“ und lade die Seite neu.
login-cookie-step-3 = Wähle eine Anfrage namens „browse“ oder „next“.
login-cookie-step-4 = Suche unter „Kopfzeilen“ bei den Anfrage-Headern den Eintrag „Cookie“, klicke ihn mit der rechten Maustaste an und kopiere seinen Wert.
login-cookie-step-note = Füge den vollständigen Wert unten ein: die Cookie-Ansicht der Anfrage reicht nicht, weil der Wert SAPISID und __Secure-3PAPISID enthalten muss.
login-cookie-header-title = Füge deine { $provider }-Cookies ein, um die Anmeldung abzuschließen
login-cookie-apple-step-3 = Wähle eine beliebige Anfrage an { $site }.
login-cookie-apple-note = Füge unbedingt den ganzen Wert ein, einschließlich { $cookie }.
login-cookie-named-title = Füge dein { $provider }-Cookie ein, um die Anmeldung abzuschließen
login-cookie-named-hint = Cookie-Wert hier einfügen
login-cookie-named-step-1 = Öffne { $site } und stelle sicher, dass du angemeldet bist.
login-cookie-named-step-2 = Drücke F12 und öffne in Firefox den Tab „Web-Speicher“ oder in Chrome den Tab „Anwendung“.
login-cookie-named-step-3 = Klappe „Cookies“ auf, wähle { $site } und suche das Cookie namens { $cookie }.
login-cookie-named-step-4 = Doppelklicke auf seinen Wert und kopiere ihn.
login-cookie-named-note = Der Wert von { $cookie } allein genügt. Ein ganzer Cookie-Header aus dem Netzwerk-Tab funktioniert auch.
login-guest-title = Gastmodus
login-guest-use = Gastmodus verwenden
login-usage-consent = Hilf uns zu schätzen, wie viele Menschen Sonora nutzen.
login-device-code = Gib diesen Code auf { $url } ein
login-server-title = Mit deinem Subsonic-Server verbinden
login-server-detail = Navidrome, Gonic oder ein anderer OpenSubsonic-Server.
login-server-hint = https://music.example.com
login-jellyfin-title = Mit Jellyfin verbinden
login-jellyfin-detail = Melde dich mit deinem Jellyfin-Konto an.
login-quick-connect = Mit Quick Connect anmelden
login-username-hint = Benutzername
login-password-hint = Passwort
login-server-submit = Anmelden
login-account-title = Konto auswählen
login-account-detail = Diese Sitzung ist bei mehreren Google-Konten angemeldet. Wähle das Konto, das Sonora verwenden soll.
login-profile-title = Profil auswählen
login-profile-detail = Dieses Konto hat mehrere Profile. Wähle das, das Sonora verwenden soll.
login-server-pick-title = Server auswählen
login-server-pick-detail = Dieses Plex-Konto kann mehrere Server nutzen. Wähle den, von dem Sonora abspielen soll.
login-library-title = Musikbibliothek auswählen
login-library-detail = Dieser Server hat mehrere Musikbibliotheken. Wähle die, die Sonora anzeigen soll.
login-choose-title = Bei { $provider } anmelden
login-choose-detail = Wähle, wie du dich bei { $provider } anmeldest.
login-providers = Musikdienste
login-welcome-title = Willkommen bei Sonora
login-welcome-detail = Weitere Dienste kannst du später in den Einstellungen hinzufügen.
login-or = oder
login-offline-title = Offline
login-offline-use = Offline fortfahren

# album and playlist pages

# artist page
artist-eyebrow = Künstler
artist-monthly-listeners = { $count ->
    [one] { $value } monatlicher Hörer
   *[other] { $value } monatliche Hörer
}
artist-followers = { $count ->
    [one] { $value } Follower
   *[other] { $value } Follower
}
artist-popular = Beliebt
artist-popular-empty = Von diesem Künstler gibt es noch nichts zum Abspielen
artist-favorite-songs = Deine Lieblingssongs
artist-favorite-songs-count = { $count ->
    [one] { $count } Song in deinen Favoriten
   *[other] { $count } Songs in deinen Favoriten
}
artist-releases = Veröffentlichungen
artist-filter-all = Alle
artist-filter-singles = Singles
artist-filter-eps = EPs
artist-appears-on = Enthalten auf
album-also-like = Das könnte dir auch gefallen
album-label = ℗ { $label }

# account pages
user-eyebrow = Profil
user-handle = @{ $handle }
user-followers = { $count ->
    [one] { $value } Follower
   *[other] { $value } Follower
}
user-following = { $count ->
   *[other] Folgt { $value }
}
user-follow = Folgen
user-followed = Gefolgt
user-artist = Zum Künstler
user-about = Über dieses Konto
user-uploads = Uploads
user-top-tracks = Top-Songs
user-recent-tracks = Kürzlich gespielte Songs
user-liked-tracks = Lieblingssongs
user-reposts = Reposts
user-saved-playlists = Gespeicherte Playlists
user-top-playlists = Top-Playlists
user-top-albums = Top-Alben
user-recent-albums = Kürzlich gespielte Alben
user-top-artists = Top-Künstler
user-recent-artists = Kürzlich gespielte Künstler
user-empty = Noch nichts öffentlich
user-empty-detail = Dieses Konto teilt keine Songs oder Playlists.
user-empty-own = Hier erscheint, was dein Dienst in deinem Profil anzeigt.
people-sides = Personen rund um dieses Konto
people-followers = Follower
people-following = Folgt
people-followers-empty = Noch keine Follower
people-following-empty = Folgt noch niemandem

# home page
home-quick-picks = Schnellauswahl
home-quick-picks-empty = Markiere ein paar Songs als Favoriten, dann erscheinen sie hier
home-stations = Sender
home-recently-added = Kürzlich hinzugefügt
home-newest-releases = Neueste Veröffentlichungen
home-recently-played = Kürzlich gespielt
home-most-played = Meistgespielt
home-favorite-albums = Lieblingsalben
home-artists = Künstler
home-collection-albums = Alben aus deiner Sammlung

# powerbar (quick search)
powerbar-title = Schnellsuche
powerbar-open = Öffnen
powerbar-song = Zum Song

# search page
search-placeholder = Was möchtest du hören?
search-browse = Entdecken
search-submit = Suchen
search-open-link = Link in Sonora öffnen
search-recent = Letzte Suchen
search-forget = Aus dem Verlauf entfernen
genre-empty = Hier gibt es noch nichts zu sehen
genre-featured = Im Fokus
search-best-match = Beste Übereinstimmung
search-no-matches = Keine Treffer
search-results = Ergebnisse
search-artists = Künstler
search-stations = Radiosender
search-tag = { $kind } ·
search-saved =
    { $count ->
        [one] { $count } Song in der Bibliothek
       *[other] { $count } Songs in der Bibliothek
    }

# song page
song-eyebrow = Song
song-view-album = Album anzeigen
song-album-artist = Album-Künstler
song-position = Position
song-label = Label
song-credits = Mitwirkende
song-performed-by = Interpretiert von
song-tempo = Tempo
song-language = Sprache
song-explicit = Explizit
song-local = Lokale Datei
artist-about = Über den Künstler
artist-about-fallback = Entdecke die beliebten Songs und Veröffentlichungen des Künstlers.
artist-about-open = Zum Künstler
song-copyright = © { $notice }
track-row-name = { $title } von { $artists }

# tags
tags-edit-title = Tags bearbeiten
tags-sheet-song = Titel
tags-sheet-album = Album
tags-sheet-details = Details
tags-title = Titel
tags-artist = Künstler
tags-artists = Künstler
tags-add-artist = Künstler hinzufügen
tags-remove-artist = Diesen Künstler entfernen
tags-track = Titelnummer
tags-track-total = Titel auf dem Release
tags-disc = CD-Nummer
tags-disc-total = CDs im Release
tags-album = Album
tags-album-artist = Album-Künstler
tags-year = Jahr
tags-genre = Genre
tags-composer = Komponist
tags-publisher = Label
tags-isrc = ISRC
tags-comment = Kommentar
tags-keep-dates = Dateidatum beibehalten

# New releases
releases-eyebrow = Von Künstlern, denen du folgst
releases-checking = Prüfe { $done } von { $total } Künstlern
releases-filters = Veröffentlichungsarten
releases-filter-albums = Alben
releases-filter-singles = Singles und EPs
releases-filter-compilations = Kompilationen
releases-filter-appears-on = Enthalten auf
releases-empty = Keine Veröffentlichungen deiner Künstler in diesem Zeitraum.
releases-no-artists = Folge Künstlern, um ihre Neuerscheinungen hier zu sehen.
releases-filtered = Keine Veröffentlichungen dieser Arten.
releases-not-loaded = Die Neuerscheinungen konnten nicht geladen werden.
releases-load-more = Mehr laden
releases-this-week = Diese Woche
releases-last-week = Letzte Woche
releases-month = { $month ->
    [1] Januar
    [2] Februar
    [3] März
    [4] April
    [5] Mai
    [6] Juni
    [7] Juli
    [8] August
    [9] September
    [10] Oktober
    [11] November
   *[12] Dezember
}
releases-month-year = { releases-month } { $year }
releases-unsupported = Dieser Dienst unterstützt Neuerscheinungen noch nicht.
releases-guest = Neuerscheinungen gibt es im Gastmodus nicht. Ohne angemeldetes Konto sieht Sonora nicht, welchen Künstlern du folgst.
releases-offline = Verbinde dich wieder, um die Neuerscheinungen fertig zu laden.
releases-incomplete = Die Veröffentlichungen einiger Künstler konnten nicht geladen werden.

# album / artist / folder
album-disc = Disc { $number }
album-disc-work = Disc { $number } · { $work }
album-more-by = Mehr von { $artist }
album-other-tracks = Weitere Titel
album-similar-artists = Ähnliche Künstler
artist-playlists = Playlists
challenge-window-title = Zeige { $provider }, dass du kein Roboter bist
folder-empty = Dieser Ordner ist leer
folder-missing = Dieser Ordner ist nicht mehr in deiner Bibliothek

# login / members / queue
login-connection-name = Name
login-connection-name-hint = Heimserver
login-password-keep = Leer lassen, um das aktuelle Passwort zu behalten.
login-server-edit-title = Server bearbeiten
login-subsonic-hint = Für Navidrome, Gonic und jeden anderen OpenSubsonic-Server.
members-listens-on = { $name }, hört auf { $service }
powerbar-queue = Warteschlange

# release countdown
release-countdown-heading = Release-Countdown
release-countdown-days = { $count ->
        [one] Tag
       *[other] Tage
    }
release-countdown-hours = { $count ->
        [one] Stunde
       *[other] Stunden
    }
release-countdown-minutes = { $count ->
        [one] Minute
       *[other] Minuten
    }
release-countdown-seconds = { $count ->
        [one] Sekunde
       *[other] Sekunden
    }
release-countdown-left =
    Erscheint in { $days ->
        [one] { $days } Tag
       *[other] { $days } Tagen
    }, { $hours ->
        [one] { $hours } Stunde
       *[other] { $hours } Stunden
    }, { $minutes ->
        [one] { $minutes } Minute
       *[other] { $minutes } Minuten
    } und { $seconds ->
        [one] { $seconds } Sekunde
       *[other] { $seconds } Sekunden
    }

# song
song-credits-performance = Interpreten
song-credits-production = Produktion & Technik
song-credits-sources = Quellen
song-credits-writing = Komposition & Text
song-description = Beschreibung
song-fan-plays = { $count ->
    [one] { $shown } Wiedergabe
   *[other] { $shown } Wiedergaben
}
song-fans = Fans
song-fans-boards = Fan-Rangliste
song-fans-first = Erste
song-fans-first-caption = { $days ->
    [one] Am ersten Tag am häufigsten gespielt
   *[other] In den ersten { $days } Tagen am häufigsten gespielt
}
song-fans-top = Top
song-fans-top-caption = Am häufigsten gespielt
song-on-album = Auf { $album }
song-role-actor = Schauspieler
song-role-arranger = Arrangeur
song-role-assistant-engineer = Assistenz-Toningenieur
song-role-background-vocalist = Background-Gesang
song-role-choir = Chor
song-role-chorus-master = Chorleiter
song-role-co-producer = Co-Produzent
song-role-composer = Komponist
song-role-concertmaster = Konzertmeister
song-role-conductor = Dirigent
song-role-engineer = Toningenieur
song-role-executive-producer = Executive Producer
song-role-featured-artist = Featuring
song-role-lyricist = Texter
song-role-main-artist = Hauptkünstler
song-role-mastering-engineer = Mastering-Ingenieur
song-role-mixing-engineer = Mixing-Ingenieur
song-role-orchestra = Orchester
song-role-performer = Interpret
song-role-producer = Produzent
song-role-programmer = Programmierung
song-role-publisher = Verlag
song-role-recording-engineer = Aufnahmeingenieur
song-role-remixer = Remixer
song-role-soloist = Solist
song-role-vocalist = Gesang
song-role-writer = Autor
song-show-in-folder = Im Ordner anzeigen
song-similar = Mehr davon
song-streams-count = { $count ->
    [one] { $shown } Stream
   *[other] { $shown } Streams
}
song-waveform = Wellenform
song-yours = Deins
song-yours-liked = Am { $date } favorisiert
song-yours-playlists = { $count ->
    [one] In deiner Playlist
   *[other] In deinen Playlists
}
song-yours-plays = { $count ->
    [one] Einmal abgespielt
   *[other] { $count }-mal abgespielt
}
tags-album-artists = Album-Künstler
