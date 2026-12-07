# track menu
menu-new-playlist = Nový playlist
menu-import-playlist = Importovat playlist…
menu-playlist-from-folder = Playlist ze složky…
menu-no-playlists = Žádné playlisty
menu-search-playlists = Hledat playlist
menu-save-library = Knihovna
menu-add-to-library = Přidat do oblíbených
menu-remove-from-library = Odebrat z oblíbených
menu-remove-tracks-from-playlist = { $count ->
    [one] Odebrat { $count } skladbu z playlistu
    [few] Odebrat { $count } skladby z playlistu
   *[other] Odebrat { $count } skladeb z playlistu
}
menu-remove-tracks-from-history = { $count ->
    [one] Odebrat { $count } skladbu z historie
    [few] Odebrat { $count } skladby z historie
   *[other] Odebrat { $count } skladeb z historie
}
menu-download = Stáhnout
menu-remove-download = Odebrat ze stažených
menu-downloading = Stahuje se. Kliknutím zastavíš
menu-start-radio = Spustit rádio
menu-go-to-album = Přejít na album
menu-go-to-artist = Přejít na interpreta
menu-go-to-playlist = Přejít na playlist
menu-view-details = Zobrazit podrobnosti
menu-copy-link = Kopírovat odkaz
menu-select-all = Vybrat vše
menu-remove-from-queue = Odebrat z fronty
menu-export-playlist = Exportovat playlist…
menu-add-playlist-to-library = Přidat do knihovny
menu-remove-playlist-from-library = Odebrat z knihovny
menu-make-playlist-public = Nastavit jako veřejný
menu-make-playlist-private = Nastavit jako soukromý
menu-play-artist = Přehrát interpreta

# playlist editor
menu-copy-link-none = Tady není žádný odkaz ke sdílení
menu-copy-link-local = Místní interpreti a playlisty nemají odkaz
menu-play-next = { $count ->
    [1] Přehrát jako další
    [one] Přehrát { $count } skladbu jako další
    [few] Přehrát { $count } skladby jako další
   *[other] Přehrát { $count } skladeb jako další
}
menu-add-to-queue = { $count ->
    [1] Přidat do fronty
    [one] Přidat { $count } skladbu do fronty
    [few] Přidat { $count } skladby do fronty
   *[other] Přidat { $count } skladeb do fronty
}
menu-play-last = { $count ->
    [1] Přehrát jako poslední
    [one] Přehrát { $count } skladbu jako poslední
    [few] Přehrát { $count } skladby jako poslední
   *[other] Přehrát { $count } skladeb jako poslední
}
menu-delete-track-files = { $count ->
    [1] Smazat soubor skladby
    [one] Smazat { $count } soubor skladby
    [few] Smazat { $count } soubory skladeb
   *[other] Smazat { $count } souborů skladeb
}
menu-add-to-playlist = { $count ->
    [1] Přidat do playlistu
    [one] Přidat { $count } skladbu do playlistu
    [few] Přidat { $count } skladby do playlistu
    [many] Přidat { $count } skladby do playlistu
   *[other] Přidat { $count } skladeb do playlistu
}

# smart rules
smart-rules-create-title = Nový chytrý playlist
smart-rules-edit-title = Chytrá pravidla
smart-rules-loading = Načítají se pravidla ze serveru…
smart-rules-saving = Ukládá se…
smart-rules-failed-title = Pravidla se nepodařilo načíst
smart-rules-match-all = Splňuje všechna
smart-rules-match-any = Splňuje některé
smart-rules-match-toggle = Splnit všechna tato pravidla, nebo kterékoli z nich
smart-rules-of-following = z následujících
smart-rules-add-condition = Přidat podmínku
smart-rules-add-group = Přidat skupinu
smart-rules-remove-group = Odebrat tuto skupinu
smart-rules-remove-condition = Odebrat toto pravidlo
smart-rules-empty-group = Zatím tu nejsou žádná pravidla
smart-rules-field = Pole
smart-rules-operator = Operátor
smart-rules-value-placeholder = Hodnota
smart-rules-range-and = a
smart-rules-true = Ano
smart-rules-false = Ne
smart-rules-unknown-note = Ponecháno tak, jak to poslal server
smart-rules-synced-title = Tento playlist se synchronizuje ze souboru
smart-rules-synced-message = Příští prohledání může přepsat úpravy provedené tady.
smart-rules-sort-label = Řadit podle
smart-rules-sort-placeholder = title, dateloved, random…
smart-rules-order-none = Bez směru
smart-rules-order-asc = Vzestupně
smart-rules-order-desc = Sestupně
smart-rules-order-toggle = Směr řazení
smart-rules-limit-label = Limit
smart-rules-limit-placeholder = Všechny shody
smart-rules-problem-empty-group = Skupina neobsahuje žádná pravidla
smart-rules-problem-missing-field = Podmínka neuvádí žádné pole
smart-rules-problem-range = Rozsah potřebuje dolní a horní mez
smart-rules-problem-days = Počet dní musí být číslo
smart-rules-problem-playlist = Pravidlo playlistu potřebuje playlist
smart-rules-problem-truth = Pravidlo potřebuje pravdivostní hodnotu
smart-rules-problem-compared = Hodnota neodpovídá pravidlu
smart-rules-problem-boolean = Logické pole potřebuje pravdivostní hodnotu
smart-rules-problem-bad-order = Směr je asc nebo desc

# playlist editor
playlist-name-placeholder = Název playlistu
playlist-create-title = Vytvořit playlist
playlist-create-shelf = Uložit do
playlist-edit-title = Upravit playlist
playlist-cover-choose = Vybrat obrázek
playlist-cover-remove = Odebrat obal
playlist-cover-unopenable = Sonora tento soubor nedokáže otevřít
playlist-cover-too-large = Tento obrázek je větší než 40 MB
playlist-cover-not-a-picture = Tento soubor není obrázek JPEG, PNG ani WebP

# cover viewer
playlist-delete-title = Smazat playlist
playlist-again-title = Přidat znovu?
playlist-again-confirm = Tato skladba už je v playlistu „{ $name }“. Přidat další kopii?
playlist-again-add = Přidat znovu
station-create = Nová stanice
station-create-title = Nová rádiová stanice
station-edit-title = Upravit rádiovou stanici
station-delete-title = Odebrat rádiovou stanici
station-name = Název
station-name-placeholder = Název stanice
station-name-missing = Pojmenuj stanici
station-address = Adresa streamu
station-address-placeholder = https://example.com/stream.mp3
station-address-wrong = Zadej adresu začínající na http:// nebo https://
station-homepage = Web
station-homepage-placeholder = Nepovinné
station-cover = Logo
station-cover-placeholder = Adresa obrázku, nepovinné
station-cover-choose = Vybrat obrázek
station-play = Přehrát
station-website = Otevřít web
station-copy-address = Kopírovat adresu streamu
station-edit = Upravit
station-remove = Odebrat
stations-import = Importovat stanice
stations-export = Exportovat stanice
menu-import-stations = Importovat stanice…
menu-export-stations = Exportovat stanice…

# confirm

# cover viewer
cover-view = Zobrazit obal
cover-zoom-in = Přiblížit
cover-zoom-out = Oddálit
cover-zoom-fit = Přizpůsobit oknu

# confirm
confirm-delete-track-files-title = Smazat soubory skladeb?
confirm-delete-track-files = { $count ->
    [one] Soubor bude trvale smazán z disku. Tuto akci nelze vzít zpět.
    [few] { $count } soubory budou trvale smazány z disku. Tuto akci nelze vzít zpět.
    [many] { $count } souboru bude trvale smazáno z disku. Tuto akci nelze vzít zpět.
   *[other] { $count } souborů bude trvale smazáno z disku. Tuto akci nelze vzít zpět.
    }
confirm-uninstall-widevine-title = Odinstalovat modul Widevine?
confirm-uninstall-widevine = Sonora smaže kopii, kterou stáhla od Googlu. Skladby Apple Music přestanou přehrávat, dokud se znovu nestáhne.
confirm-remove-soloist-title = Odebrat Soloist?
confirm-remove-soloist = Sonora smaže program Soloist, tvůj API klíč a jeho přihlášení. Spotify se vrátí k vestavěnému přehrávači.
confirm-remove-downloads-title = Odebrat všechny stažené skladby?
confirm-remove-downloads = Všechny skladby, které jsi stáhl, se smažou z tohoto počítače, ze všech služeb. Budou se znovu streamovat, dokud je opět nestáhneš.
confirm-delete-named = Smazat „{ $name }“? Tuto akci nelze vzít zpět.
confirm-open-website-title = Otevřít web?
confirm-open-website = { $url } se otevře v prohlížeči.
confirm-continue = Pokračovat
