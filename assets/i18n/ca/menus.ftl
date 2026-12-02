# track menu
menu-new-playlist = Llista de reproducció nova
menu-import-playlist = Importa una llista…
menu-playlist-from-folder = Crea una llista a partir d'una carpeta…
menu-no-playlists = No hi ha cap llista de reproducció
menu-search-playlists = Cerca una llista de reproducció
menu-save-library = Biblioteca
menu-add-to-library = Afegeix als preferits
menu-remove-from-library = Treu dels preferits
menu-remove-tracks-from-playlist = { $count ->
    [one] Treu { $count } pista de la llista
   *[other] Treu { $count } pistes de la llista
}
menu-remove-tracks-from-history = { $count ->
    [one] Treu { $count } pista de l'historial
   *[other] Treu { $count } pistes de l'historial
}
menu-download = Baixa
menu-remove-download = Suprimeix la baixada
menu-downloading = S'està baixant. Fes-hi clic per aturar la baixada
menu-start-radio = Inicia la ràdio
menu-go-to-album = Ves a l'àlbum
menu-go-to-artist = Ves a l'artista
menu-go-to-playlist = Ves a la llista de reproducció
menu-view-details = Mostra els detalls
menu-copy-link = Copia l'enllaç
menu-select-all = Selecciona-ho tot
menu-remove-from-queue = Treu de la cua
menu-export-playlist = Exporta la llista de reproducció…
menu-add-playlist-to-library = Afegeix a la biblioteca
menu-remove-playlist-from-library = Treu de la biblioteca
menu-make-playlist-public = Fes-la pública
menu-make-playlist-private = Fes-la privada
menu-play-artist = Reprodueix l'artista

# playlist editor
menu-copy-link-none = No hi ha cap enllaç per compartir
menu-copy-link-local = Els artistes i les llistes de reproducció locals no tenen enllaç
menu-play-next = { $count ->
    [1] Reprodueix a continuació
    [one] Reprodueix { $count } pista a continuació
   *[other] Reprodueix { $count } pistes a continuació
}
menu-add-to-queue = { $count ->
    [1] Afegeix a la cua
    [one] Afegeix { $count } pista a la cua
   *[other] Afegeix { $count } pistes a la cua
}
menu-play-last = { $count ->
    [1] Reprodueix al final
    [one] Reprodueix { $count } pista al final
   *[other] Reprodueix { $count } pistes al final
}
menu-delete-track-files = { $count ->
    [1] Suprimeix el fitxer de la pista
    [one] Suprimeix el fitxer d'{ $count } pista
   *[other] Suprimeix els fitxers de { $count } pistes
}
menu-add-to-playlist = { $count ->
    [1] Afegeix a la llista
    [one] Afegeix { $count } pista a la llista
   *[other] Afegeix { $count } pistes a la llista
}

# smart rules
smart-rules-create-title = Llista de reproducció intel·ligent nova
smart-rules-edit-title = Regles intel·ligents
smart-rules-loading = S'estan llegint les regles del servidor…
smart-rules-saving = S'està desant…
smart-rules-failed-title = No s'han pogut llegir les regles
smart-rules-match-all = Compleix totes
smart-rules-match-any = Compleix alguna
smart-rules-match-toggle = Fes que es compleixin totes aquestes regles o només alguna
smart-rules-of-following = de les següents
smart-rules-add-condition = Afegeix una condició
smart-rules-add-group = Afegeix un grup
smart-rules-remove-group = Suprimeix aquest grup
smart-rules-remove-condition = Suprimeix aquesta regla
smart-rules-empty-group = Aquí encara no hi ha cap regla
smart-rules-field = Camp
smart-rules-operator = Operador
smart-rules-value-placeholder = Valor
smart-rules-range-and = i
smart-rules-true = Sí
smart-rules-false = No
smart-rules-unknown-note = Es conserva tal com ho ha enviat el servidor
smart-rules-synced-title = Aquesta llista se sincronitza a partir d'un fitxer
smart-rules-synced-message = La pròxima exploració pot sobreescriure els canvis que facis aquí.
smart-rules-sort-label = Ordena per
smart-rules-sort-placeholder = title, dateloved, random…
smart-rules-order-none = Sense sentit definit
smart-rules-order-asc = Ascendent
smart-rules-order-desc = Descendent
smart-rules-order-toggle = Sentit de l'ordre
smart-rules-limit-label = Límit
smart-rules-limit-placeholder = Totes les coincidències
smart-rules-problem-empty-group = El grup no conté cap regla
smart-rules-problem-missing-field = La condició no especifica cap camp
smart-rules-problem-range = Un interval requereix un límit inferior i un de superior
smart-rules-problem-days = El nombre de dies ha de ser un número
smart-rules-problem-playlist = La regla requereix una llista de reproducció
smart-rules-problem-truth = La regla requereix un valor booleà
smart-rules-problem-compared = El valor no és vàlid per a la regla
smart-rules-problem-boolean = Un camp booleà requereix un valor booleà
smart-rules-problem-bad-order = L'ordre ha de ser asc o desc

# playlist editor
playlist-name-placeholder = Nom de la llista de reproducció
playlist-create-title = Crea una llista de reproducció
playlist-create-shelf = Desa a
playlist-edit-title = Edita la llista de reproducció
playlist-cover-choose = Tria una imatge
playlist-cover-remove = Treu la portada
playlist-cover-unopenable = Sonora no pot obrir aquest fitxer
playlist-cover-too-large = Aquesta imatge supera els 40 MB
playlist-cover-not-a-picture = El fitxer no és una imatge JPEG, PNG ni WebP

playlist-delete-title = Suprimeix la llista de reproducció
playlist-again-title = Vols tornar-la a afegir?
playlist-again-confirm = Aquesta pista ja és a «{ $name }». Vols afegir-ne una altra còpia?
playlist-again-add = Torna-la a afegir

# cover viewer
cover-view = Mostra la portada
cover-zoom-in = Amplia
cover-zoom-out = Redueix
cover-zoom-fit = Ajusta a la finestra

# confirm
confirm-delete-track-files-title = Vols suprimir els fitxers de les pistes?
confirm-delete-track-files = { $count ->
    [one] El fitxer se suprimirà del disc definitivament. Aquesta acció no es pot desfer.
   *[other] Els { $count } fitxers se suprimiran del disc definitivament. Aquesta acció no es pot desfer.
}
confirm-uninstall-widevine-title = Vols desinstal·lar el mòdul Widevine?
confirm-uninstall-widevine = Sonora suprimirà la còpia que ha baixat de Google. Les pistes d'Apple Music deixaran de reproduir-se fins que es torni a baixar.
confirm-remove-soloist-title = Vols eliminar Soloist?
confirm-remove-soloist = Sonora suprimirà el programa Soloist, la teva clau de l'API i la sessió iniciada a Soloist. Spotify tornarà a fer servir el reproductor integrat.
confirm-remove-downloads-title = Vols suprimir totes les baixades?
confirm-remove-downloads = Se suprimiran d'aquest ordinador totes les cançons que hagis baixat, de tots els serveis. Es tornaran a reproduir en línia fins que les tornis a baixar.
confirm-delete-named = Vols suprimir «{ $name }»? Aquesta acció no es pot desfer.
confirm-open-website-title = Vols obrir un lloc web?
confirm-open-website = S'obrirà { $url } al navegador.
confirm-continue = Continua
