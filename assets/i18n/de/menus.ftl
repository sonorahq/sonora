# track menu
menu-new-playlist = Neue Playlist
menu-new-playlist-more = Weiteres erstellen
menu-new-folder = Neuer Ordner
menu-import-playlist = Playlist importieren…
menu-import-stations = Sender importieren…
menu-export-stations = Sender exportieren…
menu-no-playlists = Keine Playlists
menu-search-playlists = Playlist suchen
menu-search-folders = Ordner suchen
menu-save-library = Bibliothek
menu-add-to-library = Zu Favoriten hinzufügen
menu-remove-from-library = Aus Favoriten entfernen
menu-remove-tracks-from-playlist = { $count ->
    [one] { $count } Track aus Playlist entfernen
   *[other] { $count } Tracks aus Playlist entfernen
}
menu-remove-tracks-from-history = { $count ->
    [one] { $count } Track aus Verlauf entfernen
   *[other] { $count } Tracks aus Verlauf entfernen
}
menu-download = Herunterladen
menu-remove-download = Download entfernen
menu-downloading = Wird heruntergeladen. Zum Stoppen klicken
menu-start-radio = Radio starten
menu-go-to-album = Zum Album
menu-go-to-artist = Zum Künstler
menu-view-details = Details anzeigen
menu-copy-link = Link kopieren
menu-copy-link-universal = Sonora
menu-copy-link-universal-hint = Öffnet sich über sono.rs bei jedem Dienst
menu-copy-local-path = Lokaler Pfad
menu-select-all = Alle auswählen
menu-remove-from-queue = Aus der Warteschlange entfernen
menu-export-playlist = Playlist exportieren…
menu-add-playlist-to-library = Zur Bibliothek hinzufügen
menu-move-to-folder = In Ordner verschieben
menu-folder-top = Kein Ordner
menu-go-to-folder = Zum Ordner
menu-playlist-from-folder = Playlist aus Ordner…
menu-remove-playlist-from-library = Aus der Bibliothek entfernen
menu-make-playlist-public = Öffentlich machen
menu-make-playlist-private = Privat machen
menu-repost = Reposten
menu-unrepost = Repost entfernen
menu-play-artist = Künstler spielen
menu-play-album = Album abspielen
menu-play-playlist = Playlist abspielen
menu-play-station = Sender abspielen

# playlist editor
menu-copy-link-none = Hierfür gibt es keinen Link zum Teilen
menu-copy-link-local = Lokale Künstler und Playlists haben keinen Link
menu-play-next = { $count ->
    [1] Als Nächstes spielen
    [one] { $count } Track als Nächstes spielen
   *[other] { $count } Tracks als Nächstes spielen
}
menu-add-to-queue = { $count ->
    [1] Zur Warteschlange hinzufügen
    [one] { $count } Track zur Warteschlange hinzufügen
   *[other] { $count } Tracks zur Warteschlange hinzufügen
}
menu-play-last = { $count ->
    [1] Als Letztes spielen
    [one] { $count } Track als Letztes spielen
   *[other] { $count } Tracks als Letztes spielen
}
menu-delete-track-files = { $count ->
    [1] Titeldatei löschen
   *[other] { $count } Titeldateien löschen
}
menu-add-to-playlist = { $count ->
    [1] Zur Playlist hinzufügen
    [one] { $count } Track zur Playlist hinzufügen
   *[other] { $count } Tracks zur Playlist hinzufügen
}

# smart rules
smart-rules-create-title = Neue intelligente Playlist
smart-rules-edit-title = Intelligente Regeln
smart-rules-loading = Regeln werden vom Server gelesen…
smart-rules-saving = Wird gespeichert…
smart-rules-failed-title = Die Regeln konnten nicht gelesen werden
smart-rules-match-all = Alle
smart-rules-match-any = Eine
smart-rules-match-toggle = Alle diese Regeln erfüllen oder mindestens eine davon
smart-rules-of-following = der folgenden Regeln erfüllen
smart-rules-add-condition = Bedingung hinzufügen
smart-rules-add-group = Gruppe hinzufügen
smart-rules-remove-group = Diese Gruppe entfernen
smart-rules-remove-condition = Diese Regel entfernen
smart-rules-empty-group = Noch keine Regeln
smart-rules-field = Feld
smart-rules-operator = Operator
smart-rules-value-placeholder = Wert
smart-rules-range-and = und
smart-rules-true = Ja
smart-rules-false = Nein
smart-rules-unknown-note = So beibehalten, wie der Server es geschickt hat
smart-rules-synced-title = Diese Playlist wird aus einer Datei synchronisiert
smart-rules-synced-message = Der nächste Scan kann eine hier gemachte Änderung überschreiben.
smart-rules-sort-label = Sortieren nach
smart-rules-sort-placeholder = title, dateloved, random…
smart-rules-order-none = Keine Richtung
smart-rules-order-asc = Aufsteigend
smart-rules-order-desc = Absteigend
smart-rules-order-toggle = Sortierrichtung
smart-rules-limit-label = Limit
smart-rules-limit-placeholder = Alle Treffer
smart-rules-problem-empty-group = Die Gruppe enthält keine Regeln
smart-rules-problem-missing-field = Die Bedingung nennt kein Feld
smart-rules-problem-range = Ein Bereich braucht eine untere und eine obere Grenze
smart-rules-problem-days = Eine Anzahl von Tagen braucht eine Zahl
smart-rules-problem-playlist = Eine Playlist-Regel braucht eine Playlist
smart-rules-problem-truth = Die Regel braucht einen Wahrheitswert
smart-rules-problem-compared = Der Wert passt nicht zur Regel
smart-rules-problem-boolean = Ein boolesches Feld braucht einen Wahrheitswert
smart-rules-problem-bad-order = Die Reihenfolge ist asc oder desc

# playlist editor
playlist-name-placeholder = Name der Playlist
playlist-create-title = Playlist erstellen
playlist-create-shelf = Speichern in
playlist-edit-title = Playlist bearbeiten
playlist-cover-choose = Bild auswählen
playlist-cover-remove = Cover entfernen
playlist-cover-unopenable = Sonora kann diese Datei nicht öffnen
playlist-cover-too-large = Dieses Bild ist größer als 40 MB
playlist-cover-not-a-picture = Diese Datei ist kein JPEG-, PNG- oder WebP-Bild

# cover viewer
playlist-delete-title = Playlist löschen
playlist-again-title = Noch einmal hinzufügen?
playlist-again-confirm = Dieser Titel ist schon in „{ $name }“. Noch ein Mal hinzufügen?
playlist-again-add = Erneut hinzufügen

# confirm

# cover viewer
cover-view = Cover anzeigen
cover-zoom-in = Vergrößern
cover-zoom-out = Verkleinern
cover-zoom-fit = An Fenster anpassen
cover-copy-address = Bildadresse kopieren

# confirm
confirm-delete-track-files-title = Titeldateien löschen?
confirm-delete-comment-title = Diesen Kommentar löschen?
confirm-delete-comment = Er wird für alle vom Song entfernt. Das lässt sich nicht rückgängig machen.
confirm-delete-track-files = { $count ->
    [one] Die Datei wird endgültig von der Festplatte gelöscht. Das lässt sich nicht rückgängig machen.
   *[other] Die { $count } Dateien werden endgültig von der Festplatte gelöscht. Das lässt sich nicht rückgängig machen.
    }
confirm-uninstall-widevine-title = Widevine-Modul deinstallieren?
confirm-uninstall-widevine = Sonora löscht die Kopie, die es von Google geladen hat. Apple-Music-Titel spielen erst wieder, wenn es erneut heruntergeladen ist.
confirm-remove-soloist-title = Soloist entfernen?
confirm-remove-soloist = Sonora löscht das Programm Soloist, deinen API-Schlüssel und seine Anmeldung. Spotify nutzt wieder den eingebauten Player.
confirm-remove-downloads-title = Alle Downloads entfernen?
confirm-remove-downloads = Alle heruntergeladenen Songs aller Dienste werden von diesem Computer gelöscht. Sie werden wieder gestreamt, bis du sie erneut herunterlädst.
confirm-delete-named = „{ $name }“ löschen? Das lässt sich nicht rückgängig machen.
confirm-open-website-title = Website öffnen?
confirm-open-website = { $url } wird in deinem Browser geöffnet.
confirm-continue = Weiter

# folders
folder-create-title = Ordner erstellen
folder-rename-title = Ordner umbenennen
folder-delete-title = Ordner löschen
folder-name-placeholder = Ordnername
folder-delete-confirm = „{ $name }“ löschen? Die Playlists darin bleiben in deiner Bibliothek.

# smart rules
smart-rules-custom-field = Eigenes Feld
smart-rules-custom-field-pick = Eigenes Feld…
smart-rules-custom-field-placeholder = Tag-Name

# stations
station-create = Neuer Sender
station-create-title = Neuer Radiosender
station-edit = Bearbeiten
station-edit-title = Radiosender bearbeiten
station-delete-title = Radiosender entfernen
station-play = Abspielen
station-remove = Entfernen
station-name = Name
station-name-placeholder = Sendername
station-name-missing = Gib dem Sender einen Namen
station-address = Stream-Adresse
station-address-placeholder = https://example.com/stream.mp3
station-address-wrong = Gib eine Adresse ein, die mit http:// oder https:// beginnt
station-copy-address = Stream-Adresse kopieren
station-homepage = Website
station-homepage-placeholder = Optional
station-website = Website öffnen
station-cover = Logo
station-cover-choose = Bild auswählen
station-cover-placeholder = Bildadresse, optional
stations-export = Sender exportieren
stations-import = Sender importieren
