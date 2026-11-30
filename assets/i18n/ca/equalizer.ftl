equalizer-advanced = Avançat
equalizer-simple = Senzill
equalizer-sound = So
equalizer-profile-default = Predeterminat
equalizer-profile-new = Perfil { $number }
equalizer-profile-pasted = Perfil enganxat
equalizer-profile-name-hint = Nom del perfil
equalizer-save-as = Desa com a perfil
equalizer-rename = Canvia el nom del perfil
equalizer-delete = Suprimeix el perfil
equalizer-bass = Greus
equalizer-treble = Aguts
equalizer-tone-reset = Restableix a 0 dB
equalizer-preamp = Preamplificador
equalizer-preamp-auto = Automàtic
equalizer-preamp-manual = Manual
equalizer-decibels = dB
equalizer-hertz = Hz
equalizer-q = Q
equalizer-octaves = oct.
equalizer-no-gain = —
equalizer-filters = Filtres
equalizer-no-filters = Encara no hi ha cap filtre. Afegeix-ne un, tria un ajust predefinit a dalt o importa un perfil.
equalizer-add-filter = Afegeix un filtre
equalizer-remove-filter = Suprimeix el filtre
equalizer-filter = Filtre { $number }
equalizer-filter-kind = Tipus del filtre { $number }
equalizer-kind-peak = De pic
equalizer-kind-low-shelf = De prestatge de greus
equalizer-kind-high-shelf = De prestatge d'aguts
equalizer-kind-low-pass = Passabaix
equalizer-kind-high-pass = Passaalt
equalizer-kind-notch = De rebuig de banda estreta
equalizer-kind-band-pass = Passabanda
equalizer-kind-all-pass = Passatot
equalizer-transfer = Importació i exportació
equalizer-import = Importa
equalizer-export = Exporta
equalizer-import-file = Importa un fitxer…
equalizer-export-file = Exporta a un fitxer…
equalizer-imported = S'ha importat { $name }
equalizer-imported-skipped = S'ha importat { $name } sense { $count ->
        [one] una línia
       *[other] { $count } línies
    }
equalizer-import-nothing = No s'ha trobat cap ajust de l'equalitzador per importar
equalizer-import-too-many = No s'ha pogut importar. { $count ->
        [one] Hi ha un filtre actiu
       *[other] Hi ha { $count } filtres actius
    }, més dels que admet un perfil
equalizer-import-too-large = No s'ha pogut importar. El text supera 1 MB, el màxim que admet un perfil d'equalització
equalizer-filter-limit = Un perfil admet fins a { $max } filtres.
equalizer-paste-empty = El porta-retalls no conté text
equalizer-copied = S'ha copiat el perfil com a text en format Equalizer APO
equalizer-exported = S'ha exportat el perfil
equalizer-file-unreadable = No s'ha pogut llegir el fitxer
equalizer-file-unwritable = No s'ha pogut escriure el fitxer
equalizer-value-refused = S'ha mantingut el valor anterior
equalizer-skipped-line = Línia { $line }: { $reason }
equalizer-skipped-more = i { $count ->
        [one] una més
       *[other] { $count } més
    }
equalizer-skip-unknown-type = tipus de filtre desconegut: { $name }
equalizer-skip-unreadable = Sonora no pot llegir aquest filtre
equalizer-skip-no-frequency = falta la freqüència
equalizer-skip-no-gain = falta el guany
equalizer-skip-no-width = falta el factor Q o l'amplada de banda
equalizer-skip-expression = el valor està escrit com una expressió
equalizer-skip-no-preamp = el guany del preamplificador no és un nombre
equalizer-skip-unsupported = { $name } no és compatible
equalizer-rules = Regles per dispositiu
equalizer-rule-other = Qualsevol altre dispositiu
equalizer-rule-playing = En reproducció
equalizer-rule-replaces = Substitueix la regla del dispositiu
equalizer-rule-choose-device = Tria un dispositiu
equalizer-mode = Mode
equalizer-preamp-level = Nivell del preamplificador
equalizer-no-gain-spoken = Sense guany
equalizer-filter-frequency = Freqüència del filtre { $number }
equalizer-filter-gain = Guany del filtre { $number }
equalizer-filter-width = Amplada del filtre { $number }
equalizer-graph = Resposta en freqüència
equalizer-graph-detail = { $count ->
    [0] Cap filtre
    [one] 1 filtre
   *[other] { $count } filtres
    }, amb el preamplificador a { $db } dB
equalizer-rule-device = Dispositiu
equalizer-rule-choose-sound = Tria un so
equalizer-rule-add = Afegeix una regla
equalizer-rule-remove = Suprimeix la regla
equalizer-output-port = { $device } · { $port }
equalizer-invalid-frequency = La freqüència ha d'estar entre { $low } i { $high } Hz
equalizer-invalid-gain = El guany ha d'estar entre { $low } i { $high } dB
equalizer-invalid-q = El factor Q ha d'estar entre { $low } i { $high }
equalizer-invalid-octaves = L'amplada de banda ha d'estar entre { $low } i { $high } octaves
equalizer-invalid-shelf-octaves = Els filtres de prestatge requereixen un factor Q en comptes d'una amplada de banda
equalizer-invalid-preamp = El guany del preamplificador ha d'estar entre { $low } i { $high } dB
equalizer-overload = Retall de { $db } dB per saturació
equalizer-overload-slight = Retall de menys de 0,1 dB per saturació
equalizer-lower-preamp = Redueix el guany del preamplificador
equalizer-level = Nivell
equalizer-status-bit-perfect = Bit a bit
equalizer-status-bit-perfect-detail = Sortida de Sonora idèntica bit a bit
equalizer-status-server = Després, el servidor de so la converteix a { $khz } kHz
equalizer-status-altered = La sortida no és idèntica bit a bit a causa de:
equalizer-status-separator = { ", " }
equalizer-status-equalized = Equalització
equalizer-status-volume = Volum
equalizer-status-normalized = Normalització
equalizer-status-direct = Reproducció directa amb Soloist, sense passar per Sonora
equalizer-status-rate = { $from } → { $to } kHz
equalizer-status-bits = { $from } → { $to } bits
equalizer-status-float = Coma flotant → { $to } bits
equalizer-status-channels = { $from ->
    [1] Mono
    [2] Estèreo
   *[other] { $from } canals
} → { $to ->
    [1] mono
    [2] estèreo
   *[other] { $to } canals
}

# Frequency response graph
response-graph-readout = { $frequency } · { $direction ->
        [up] +{ $gain }
        [down] -{ $gain }
       *[flat] { $gain }
    } dB
