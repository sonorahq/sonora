# track menu
menu-new-playlist = Nouvelle playlist
menu-import-playlist = Importer une playlist…
menu-no-playlists = Aucune playlist
menu-search-playlists = Rechercher une playlist
menu-save-library = Bibliothèque
menu-add-to-library = Ajouter aux favoris
menu-remove-from-library = Retirer des favoris
menu-remove-tracks-from-playlist = { $count ->
    [one] Retirer { $count } titre de la playlist
   *[other] Retirer { $count } titres de la playlist
}
menu-remove-tracks-from-history = { $count ->
    [one] Retirer { $count } titre de l'historique
   *[other] Retirer { $count } titres de l'historique
}
menu-download = Télécharger
menu-remove-download = Supprimer le téléchargement
menu-downloading = Téléchargement en cours. Cliquer pour arrêter
menu-start-radio = Lancer la radio
menu-go-to-album = Aller à l'album
menu-go-to-artist = Aller à l'artiste
menu-go-to-playlist = Aller à la playlist
menu-view-details = Voir les détails
menu-copy-link = Copier le lien
menu-select-all = Tout sélectionner
menu-remove-from-queue = Retirer de la file d'attente
menu-export-playlist = Exporter la playlist…
menu-add-playlist-to-library = Ajouter à la bibliothèque
menu-remove-playlist-from-library = Retirer de la bibliothèque
menu-make-playlist-public = Rendre publique
menu-make-playlist-private = Rendre privée
menu-play-artist = Lire l'artiste

# playlist editor
menu-copy-link-none = Aucun lien à partager
menu-copy-link-local = Les artistes et playlists locaux n'ont pas de lien
menu-play-next = { $count ->
    [1] Lire juste après
    [one] Lire { $count } titre juste après
   *[other] Lire { $count } titres juste après
}
menu-add-to-queue = { $count ->
    [1] Ajouter à la file d'attente
    [one] Ajouter { $count } titre à la file d'attente
   *[other] Ajouter { $count } titres à la file d'attente
}
menu-play-last = { $count ->
    [1] Lire en dernier
    [one] Lire { $count } titre en dernier
   *[other] Lire { $count } titres en dernier
}
menu-delete-track-files = { $count ->
    [1] Supprimer le fichier du titre
    [one] Supprimer le fichier de { $count } titre
   *[other] Supprimer les fichiers de { $count } titres
}
menu-add-to-playlist = { $count ->
    [1] Ajouter à une playlist
    [one] Ajouter { $count } titre à une playlist
   *[other] Ajouter { $count } titres à une playlist
}

# smart rules
smart-rules-create-title = Nouvelle playlist intelligente
smart-rules-edit-title = Règles intelligentes
smart-rules-loading = Lecture des règles depuis le serveur…
smart-rules-saving = Enregistrement…
smart-rules-failed-title = Impossible de lire les règles
smart-rules-match-all = Respecter chacune
smart-rules-match-any = Respecter l'une
smart-rules-match-toggle = Respecter toutes ces règles, ou l'une d'entre elles
smart-rules-of-following = des règles suivantes
smart-rules-add-condition = Ajouter une condition
smart-rules-add-group = Ajouter un groupe
smart-rules-remove-group = Retirer ce groupe
smart-rules-remove-condition = Retirer cette règle
smart-rules-empty-group = Aucune règle pour l'instant
smart-rules-field = Champ
smart-rules-operator = Opérateur
smart-rules-value-placeholder = Valeur
smart-rules-range-and = et
smart-rules-true = Oui
smart-rules-false = Non
smart-rules-unknown-note = Conservé tel que le serveur l'a envoyé
smart-rules-synced-title = Cette playlist est synchronisée depuis un fichier
smart-rules-synced-message = La prochaine analyse peut écraser une modification faite ici.
smart-rules-sort-label = Trier par
smart-rules-sort-placeholder = title, dateloved, random…
smart-rules-order-none = Aucun sens
smart-rules-order-asc = Croissant
smart-rules-order-desc = Décroissant
smart-rules-order-toggle = Sens du tri
smart-rules-limit-label = Limite
smart-rules-limit-placeholder = Tous les résultats
smart-rules-problem-empty-group = Le groupe ne contient aucune règle
smart-rules-problem-missing-field = La condition ne nomme aucun champ
smart-rules-problem-range = Une plage demande une borne inférieure et une borne supérieure
smart-rules-problem-days = Un nombre de jours demande un nombre
smart-rules-problem-playlist = Une règle de playlist demande une playlist
smart-rules-problem-truth = La règle demande une valeur vrai ou faux
smart-rules-problem-compared = La valeur ne correspond pas à la règle
smart-rules-problem-boolean = Un champ booléen demande une valeur vrai ou faux
smart-rules-problem-bad-order = Le sens est asc ou desc

# playlist editor
playlist-name-placeholder = Nom de la playlist
playlist-create-title = Créer une playlist
playlist-create-shelf = Enregistrer dans
playlist-edit-title = Modifier la playlist
playlist-cover-choose = Choisir une image
playlist-cover-remove = Retirer la couverture
playlist-cover-unopenable = Sonora ne peut pas ouvrir ce fichier
playlist-cover-too-large = Cette image dépasse 40 Mo
playlist-cover-not-a-picture = Ce fichier n'est pas une image JPEG, PNG ou WebP

# cover viewer
playlist-delete-title = Supprimer la playlist
playlist-again-title = L'ajouter encore ?
playlist-again-confirm = Ce titre est déjà dans « { $name } ». En ajouter une copie ?
playlist-again-add = Ajouter quand même

# confirm

# cover viewer
cover-view = Voir la pochette
cover-zoom-in = Zoom avant
cover-zoom-out = Zoom arrière
cover-zoom-fit = Ajuster à la fenêtre

# confirm
confirm-delete-track-files-title = Supprimer les fichiers des titres ?
confirm-delete-track-files = { $count ->
    [one] Le fichier sera définitivement supprimé du disque. Cette action est irréversible.
   *[other] Les { $count } fichiers seront définitivement supprimés du disque. Cette action est irréversible.
    }
confirm-uninstall-widevine-title = Désinstaller le module Widevine ?
confirm-uninstall-widevine = Sonora supprime la copie téléchargée depuis Google. Les titres Apple Music ne pourront plus être lus tant que Sonora ne l'aura pas téléchargée à nouveau.
confirm-remove-soloist-title = Supprimer Soloist ?
confirm-remove-soloist = Sonora supprime le programme Soloist, votre clé API et sa connexion. Spotify repasse par le lecteur intégré.
confirm-remove-downloads-title = Supprimer tous les téléchargements ?
confirm-remove-downloads = Tous les titres téléchargés sont supprimés de cet ordinateur, pour tous les services. Ils seront de nouveau lus en streaming jusqu'à ce que vous les téléchargiez à nouveau.
confirm-delete-named = Supprimer « { $name } » ? Cette action est irréversible.
confirm-open-website-title = Ouvrir un site web ?
confirm-open-website = { $url } va s’ouvrir dans votre navigateur.
confirm-continue = Continuer
