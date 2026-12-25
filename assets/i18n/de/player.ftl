# queue panel
queue-title = Warteschlange
queue-history = Verlauf
queue-now-playing = Läuft gerade
queue-from = Aus
queue-from-radio = { $name }-Radio
queue-next-in-queue = Als Nächstes in der Warteschlange
queue-up-next = Als Nächstes
queue-reset = Zurücksetzen
queue-clear = Leeren
queue-added-by = Hinzugefügt von { $name }
queue-empty = Deine Warteschlange ist leer
queue-similar = Ähnliche Titel
queue-radio = Ähnliche Titel automatisch abspielen
queue-recommended = Von Smart Shuffle empfohlen
queue-return-playing = Zurück zur Wiedergabe

# player bar
player-nothing-playing = Nichts wird abgespielt
player-shuffle = Zufallswiedergabe
player-shuffle-on = Zufallswiedergabe an
player-shuffle-smart = Intelligente Zufallswiedergabe
player-repeat = Wiederholen
player-repeat-all = Alle wiederholen
player-repeat-one = Titel wiederholen
player-mute = Stummschalten
player-unmute = Ton einschalten
player-previous = Vorheriger Titel
player-next = Nächster Titel
player-previous-station = Vorheriger Sender
player-next-station = Nächster Sender
player-fullscreen = Läuft gerade
player-fullscreen-leave = „Läuft gerade“ verlassen
player-time-left = -{ $time }
player-time-left-spoken = Noch { $time }
devices-this-computer = Dieser Computer
devices-connecting = Wird verbunden…
devices-jam-join = Einer Jam beitreten…
devices-jam-join-title = Einer Jam beitreten
devices-jam-join-detail = Füge den Link ein, den dir jemand geschickt hat
devices-jam-link-hint = Jam-Link
devices-jam-start = Jam starten
devices-jam-copy = Jam-Link kopieren
devices-jam-code-menu = QR-Code anzeigen
devices-jam-code-title = Scannen, um der Jam von { $host } beizutreten
devices-jam-code-title-anonymous = Scannen, um der Jam beizutreten
devices-jam-code-close = Schließen
devices-jam-leave = Jam verlassen
devices-jam-end = Jam beenden
devices-jam-host = Host
devices-jam-you = Du
devices-jam-remove = Entfernen
devices-jam-people = { $count ->
    [one] { $count } Person in dieser Jam
   *[other] { $count } Personen in dieser Jam
    }
devices-jam-remove-member = { $name } entfernen
devices-jam-invite-title = Der Jam von { $host } beitreten?
devices-jam-invite-title-anonymous = Dieser Jam beitreten?
devices-jam-invite-detail = { $count ->
    [one] { $count } Person ist schon in dieser Jam.
   *[other] { $count } Personen sind schon in dieser Jam.
}
devices-jam-invite-join = Beitreten
player-sessions = Sessions
devices-spotify-jams = Spotify Jams
devices-session-start = Session starten
devices-session-join = Einer Session beitreten…
devices-session-join-title = Einer Session beitreten
devices-session-join-detail = Gib den Code ein, den dir jemand geschickt hat
devices-session-join-confirm = Beitreten
player-session-looking = { $name } wird in deinem Dienst gesucht
player-session-held = Es wird gewartet, bis die Session über { $name } hinausgeht
devices-session-code = Session-Code
devices-session-code-menu = Session-Code anzeigen
devices-session-code-title = Dein Session-Code
devices-session-code-detail = Alle, die bei { $provider } angemeldet sind, können mit diesem Code beitreten
devices-session-code-detail-any = Jeder kann mit diesem Code beitreten, egal welchen Dienst er nutzt
devices-session-code-close = Fertig
devices-session-copy = Code kopieren
devices-session-leave = Session verlassen
devices-session-end = Session beenden
devices-session-reconnecting = Verbindung wird wiederhergestellt…
devices-session-people = { $count ->
    [one] { $count } Person in dieser Session
   *[other] { $count } Personen in dieser Session
    }
fullscreen-artwork = Cover
fullscreen-panels = Ansichten von „Läuft gerade“

# play button
play-pause = Pause
play-stop = Stopp
play-resume = Fortsetzen
signal-path-codec-alac = ALAC
signal-path-codec-pcm = PCM
signal-path-codec-other = Anderer Codec

# comments
comments-title = Kommentare
comments-nothing = Spiele etwas ab, um zu lesen, was Hörer dazu sagen
comments-unsupported = Der Dienst dieses Songs speichert keine Kommentare
comments-failed = Kommentare konnten nicht geladen werden
comments-empty = Zu diesem Song hat noch niemand einen Kommentar geschrieben
comments-closed = Kommentare sind für diesen Song deaktiviert
comments-loading = Weitere Kommentare werden geladen…
comments-row = { $name }: { $text }
comments-row-at = { $name } bei { $time }: { $text }
comments-play-from = Ab { $time } abspielen
comments-reply = Antworten
comments-delete = Löschen
comments-artist = Künstler
comments-liked-by = Gefällt { $name }
comments-replies = { $count ->
    [one] { $count } Antwort
   *[other] { $count } Antworten
}
comments-replies-hide = Antworten ausblenden
comments-replies-more = Weitere Antworten
comments-read-more = Mehr anzeigen
comments-loading-replies = Antworten werden geladen…
comments-like = Gefällt mir
comments-unlike = Gefällt mir entfernen
comments-likes = { $count ->
    [one] { $count } Like
   *[other] { $count } Likes
}
comments-count = { $count ->
    [one] { $count } Kommentar
   *[other] { $count } Kommentare
}
comments-reposts = { $count ->
    [one] { $count } Repost
   *[other] { $count } Reposts
}
comments-repost = Reposten
comments-unrepost = Repost entfernen
comments-count-thousands = { $value } Tsd.
comments-count-millions = { $value } Mio.
comments-write-hint = Schreib einen Kommentar
comments-reply-hint = Schreib eine Antwort
comments-replying = Antwort an { $name }
comments-reply-cancel = Antwort abbrechen
comments-send = Senden
comments-post-failed = Kommentar konnte nicht gepostet werden
comments-age-minutes = { $count ->
    [one] Vor einer Minute
   *[other] Vor { $count } Minuten
}
comments-age-hours = { $count ->
    [one] Vor einer Stunde
   *[other] Vor { $count } Stunden
}
comments-age-days = { $count ->
    [one] Vor einem Tag
   *[other] Vor { $count } Tagen
}
comments-age-weeks = { $count ->
    [one] Vor einer Woche
   *[other] Vor { $count } Wochen
}
comments-age-months = { $count ->
    [one] Vor einem Monat
   *[other] Vor { $count } Monaten
}
comments-age-years = { $count ->
    [one] Vor einem Jahr
   *[other] Vor { $count } Jahren
}

# lyrics
lyrics-title = Songtext
lyrics-idle = Spiele etwas ab, um den Songtext zu sehen
lyrics-loading = Songtext wird gesucht…
lyrics-missing = Kein Songtext gefunden, sorry!
lyrics-instrumental = Dieser Titel ist instrumental
lyrics-failed = Der Songtext-Dienst war nicht erreichbar
lyrics-follow = Dem Song wieder folgen
lyrics-copy = Songtext kopieren
lyrics-source = Songtext von { $source }
lyrics-source-local = Songtext aus der lokalen Datei
lyrics-writers = Geschrieben von { $writers }
lyrics-submitter = Eingereicht von { $name }
lyrics-instrumental-break = Instrumentalteil
likers-one = Gefällt { $first }
likers-two = Gefällt { $first } und { $second }
likers-more = Gefällt { $first }, { $second } und { $others ->
    [one] einer weiteren Person, der du folgst
   *[other] { $others } weiteren Personen, denen du folgst
}

mini-player-title = Sonora-Mini-Player
mini-player-new = Mini-Player öffnen
mini-player-main = Hauptfenster anzeigen

# the audio stream, as volume mixers list it
output-stream-track = Sonora · { $title } - { $artists }
output-stream-title = Sonora · { $title }
