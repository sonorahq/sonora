toast-playlist-created = Playlist créée
toast-playlist-renamed = Playlist renommée
toast-playlist-updated = Playlist mise à jour
toast-playlist-cover-changed = Couverture de la playlist modifiée
toast-playlist-cover-removed = Couverture de la playlist retirée
toast-playlist-reorder-unsupported = Ce service ne permet pas à Sonora de changer l'ordre d'une playlist
toast-playlist-reorder-ruled = Cette playlist est triée par ses règles. Changez le tri dans Règles intelligentes
toast-playlist-ruled = Cette playlist choisit elle-même ses titres selon ses règles
toast-playlist-deleted = Playlist supprimée
toast-local-delete-failed = Certains fichiers de titres n'ont pas pu être supprimés
toast-playlist-added = Playlist ajoutée à votre bibliothèque
toast-playlist-removed = Playlist retirée de votre bibliothèque
toast-playlist-visibility = Visibilité de la playlist modifiée
toast-track-added = Ajouté à { $name }
toast-track-removed = Retiré de { $name }
toast-track-moved = Déplacé vers { $name }
toast-track-removed-unnamed = Retiré de la playlist
toast-playlist-failed = Cette modification n'a pas pu être enregistrée
toast-playlist-busy = Une autre modification est encore en cours
toast-playlist-load-before-removing = Chargez toute la playlist avant de retirer des titres
toast-playlist-signed-out = Connectez-vous pour modifier des playlists
toast-guest-refused = Connectez-vous à votre compte { $name } pour faire cela
toast-playlist-imported = Import terminé : { $name }
toast-playlist-imported-partly = Import terminé : { $name }, sans { $count ->
        [one] un titre absent
       *[other] { $count } titres absents
    } de votre bibliothèque
toast-playlist-import-empty = Aucun titre de { $name } n'est dans votre bibliothèque
toast-playlist-exported = Playlist exportée
toast-file-dialog-failed = Impossible d'ouvrir la boîte de dialogue
toast-queued-track = { $name } ajouté à la file d'attente
toast-next-track = { $name } sera lu juste après
toast-last-track = { $name } sera lu en dernier
toast-queued-album = Album ajouté à la file d'attente
toast-next-album = L'album sera lu juste après
toast-last-album = L'album sera lu en dernier
toast-queued-playlist = Playlist ajoutée à la file d'attente
toast-next-playlist = La playlist sera lue juste après
toast-last-playlist = La playlist sera lue en dernier
toast-queued-artist = Artiste ajouté à la file d'attente
toast-next-artist = L'artiste sera lu juste après
toast-last-artist = L'artiste sera lu en dernier
toast-queue-failed = Impossible d'ajouter cela à la file d'attente
toast-transfer-failed = Impossible de lire sur cet appareil
toast-queue-local-elsewhere = Les fichiers locaux ne peuvent pas être ajoutés à la file d'un autre appareil
toast-queued-tracks = { $count ->
    [one] { $count } titre ajouté à la file d'attente
   *[other] { $count } titres ajoutés à la file d'attente
}
toast-next-tracks = { $count ->
    [one] { $count } titre sera lu juste après
   *[other] { $count } titres seront lus juste après
}
toast-last-tracks = { $count ->
    [one] { $count } titre sera lu en dernier
   *[other] { $count } titres seront lus en dernier
}
toast-queue-cleared = File d'attente vidée
toast-queue-removed-track = { $name } retiré de la file d'attente
toast-queue-removed-tracks = { $count ->
    [one] { $count } titre retiré de la file d'attente
   *[other] { $count } titres retirés de la file d'attente
}
toast-sleep-ended = Minuteur de veille terminé
toast-radio-failed = Impossible de lancer la radio de { $name }
toast-similar-failed = Aucun titre similaire à { $name } trouvé
toast-open-failed = Impossible d'ouvrir { $name }
toast-open-unsupported = { $name } n'est pas un fichier audio que Sonora peut lire
toast-open-all-failed = { $count ->
    [one] { $count } fichier n'a pas pu être ouvert
   *[other] { $count } fichiers n'ont pas pu être ouverts
}
toast-open-some-failed = Certains fichiers n'ont pas pu être ouverts
toast-keys-error = Erreur de clé de lecture
toast-keys-refused = Spotify peut échouer
toast-why = Pourquoi ?
toast-soloist-refused = Soloist ne peut plus se connecter
toast-soloist-ready = Spotify passe désormais par Soloist
toast-soloist-remove-failed = Soloist n'a pas pu être supprimé
toast-sign-in-to-play = { $name } ne diffuse qu'aux auditeurs connectés
toast-restore-failed = { $name } n'a pas pu se reconnecter, Sonora a donc continué sans
toast-session-invalidated = Votre session { $name } a été invalidée
toast-sign-in = Se connecter
toast-track-unplayable = { $name } n'a pas pu être lu
toast-playback-stopped = Lecture arrêtée : plusieurs titres d'affilée n'ont pas pu être lus
toast-track-timed-out = Délai dépassé pour { $name }. Vérifiez votre connexion
toast-playback-timed-out = Lecture arrêtée : plusieurs titres d'affilée n'ont pas pu être lus. Le délai a été dépassé pour le dernier, vérifiez votre connexion
toast-widevine-failed = Échec de la lecture
toast-widevine-borrowed = Essayez de mettre à jour Widevine
toast-throttled = { $name } limite la lecture pour l'instant. Nouvel essai dans un moment
toast-still-throttled = { $name } limite toujours la lecture. Appuyez sur Lecture pour réessayer
toast-network-blocked = { $name } refuse les connexions depuis votre réseau. Si vous utilisez un VPN, essayez un autre serveur ou désactivez-le
toast-subsonic-library-failed = Le choix de bibliothèque n'a pas pu être enregistré
toast-library-add-failed = { $name } n'a pas pu être ajouté à votre bibliothèque
toast-library-remove-failed = { $name } n'a pas pu être retiré de votre bibliothèque
toast-library-added = Ajouté à votre bibliothèque
toast-library-removed-one = { $name } retiré de votre bibliothèque
toast-library-songs-removed = { $count ->
        [one] Un titre retiré
       *[other] { $count } titres retirés
    } de votre bibliothèque
toast-library-albums-removed = { $count ->
        [one] Un album retiré
       *[other] { $count } albums retirés
    } de votre bibliothèque
toast-playlists-removed = { $count ->
        [one] Une playlist retirée
       *[other] { $count } playlists retirées
    } de votre bibliothèque
toast-favorite-removed = { $name } retiré de vos favoris
toast-favorite-songs-removed = { $count ->
        [one] Un titre retiré
       *[other] { $count } titres retirés
    } de vos favoris
toast-favorite-albums-removed = { $count ->
        [one] Un album retiré
       *[other] { $count } albums retirés
    } de vos favoris
toast-favorite-artists-removed = { $count ->
        [one] Un artiste retiré
       *[other] { $count } artistes retirés
    } de vos favoris
toast-tracks-removed = { $count ->
        [one] Un titre retiré
       *[other] { $count } titres retirés
    } de { $name }
toast-tracks-removed-unnamed = { $count ->
        [one] Un titre retiré
       *[other] { $count } titres retirés
    } de la playlist
toast-unpinned = { $name } détaché
toast-tags-saved = Tags de { $name } enregistrés
toast-tags-failed = Les tags n’ont pas pu être enregistrés
toast-output-select-failed = Impossible de sélectionner { $name }
toast-output-default-failed = Impossible de sélectionner le périphérique par défaut du système
toast-output-direct-failed = Impossible de lire directement sur le périphérique
toast-output-rate-failed = Impossible de changer la fréquence d'échantillonnage du périphérique
toast-library-pin-failed = Impossible de mettre à jour l'épingle.
toast-jam-unreadable = Ce lien ne mène à aucune Jam que vous pouvez rejoindre.
toast-jam-needs-connect = Activez « Afficher comme appareil Spotify » dans les paramètres pour rejoindre une Jam
toast-jam-failed = La Jam n'a pas pu être lancée ou rejointe.
toast-jam-ended = Jam terminée
toast-jam-left = Vous avez quitté la Jam
toast-jam-leave-failed = La Jam n'a pas pu être terminée ou quittée.
toast-session-needs-provider = Connectez-vous à un service de streaming pour lancer une Session.
toast-session-not-found = Aucune Session ne correspond à ce code.
toast-session-provider = Cette Session lit depuis { $name }. Connectez-vous à { $name } pour la rejoindre.
toast-session-full = Cette Session est complète.
toast-session-rate-limited = Trop de codes erronés. Réessayez dans quelques minutes.
toast-session-too-many = Votre réseau héberge déjà le nombre maximal de Sessions. Terminez-en une pour en lancer une autre.
toast-session-unreachable = Impossible de joindre Sonora Session. Réessayez plus tard.
toast-session-failed = La Session n'a pas pu être lancée ou rejointe.
toast-session-lost = Connexion à la Session perdue
toast-session-ended = Session terminée
toast-session-left = Vous avez quitté la Session
toast-session-kicked = L'hôte vous a retiré de la Session
toast-sessions-server-saved = Serveur de Sessions enregistré
toast-sessions-server-empty = Saisissez d'abord l'adresse de votre serveur
toast-sessions-server-malformed = Cela ne ressemble pas à une adresse de serveur
toast-sessions-server-silent = Aucun serveur Sonora Sessions ne répond à cette adresse, elle n'a donc pas été enregistrée

# trouble
trouble-offline = Pas de connexion
trouble-offline-detail = Vérifiez votre connexion internet et réessayez.
trouble-not-loaded = Chargement impossible
trouble-retry = Réessayer
trouble-busy = Service surchargé
trouble-busy-detail = Trop de requêtes ont été envoyées en même temps. Patientez une minute et réessayez.
trouble-blocked = Ce réseau est bloqué
trouble-blocked-detail = Le service refuse les connexions depuis votre réseau. Si vous utilisez un VPN, essayez un autre serveur ou désactivez-le.
trouble-failed-detail = Un problème est survenu du côté du service. Réessayez dans un instant.
toast-offline = Pas de connexion. Aucune lecture en streaming tant qu'elle n'est pas rétablie.
toast-offline-unsupported = { $name } ne lit les téléchargements qu'en ligne.
toast-offline-mode = Vous êtes hors ligne. Passez en ligne pour écouter ce titre en streaming.
offline-title = Vous êtes hors ligne.
offline-go-online = Passer en ligne
toast-download-failed = Impossible de lister les titres à télécharger.
toast-download-started = Téléchargement de { $name } lancé
toast-downloads-started = { $count ->
    [one] Téléchargement de { $count } titre lancé
   *[other] Téléchargement de { $count } titres lancé
}
toast-download-cancelled = Téléchargement de { $name } annulé
toast-downloads-cancelled = { $count ->
    [one] Téléchargement de { $count } titre annulé
   *[other] Téléchargement de { $count } titres annulé
}
toast-settings-broken = Corrigez la ligne { $name } de settings.json pour enregistrer les modifications
toast-tray-unavailable = Il n'y a pas de zone de notification où placer l'icône
toast-link-copied = Lien copié
toast-lyrics-copied = Paroles copiées
toast-link-sign-in = Connectez-vous à { $name } pour ouvrir ce lien
toast-keybind-taken = { $name } n'a plus ce raccourci
toast-link-unreadable = Ce lien ne mène à rien que Sonora puisse ouvrir
toast-theme-link-unreadable = Ce lien de thème est endommagé ou contient autre chose qu'un thème
toast-theme-install-failed = Impossible d'installer { $name }
toast-theme-delete-failed = Impossible de supprimer { $name }
toast-code-copied = Code copié
toast-settings-save-failed = Les paramètres n'ont pas pu être enregistrés
toast-settings-overwritten = settings.json a changé sur le disque, votre dernière modification n'a donc pas été enregistrée
toast-widevine-download-failed = Widevine n'a pas pu être téléchargé
toast-widevine-install-failed = Widevine n'a pas pu être installé
toast-widevine-remove-failed = Widevine n'a pas pu être supprimé
toast-library-scanned = { $count ->
    [one] Bibliothèque analysée, un titre trouvé
   *[other] Bibliothèque analysée, { $count } titres trouvés
}
toast-scan-failed = Vos dossiers de musique n'ont pas pu être analysés
toast-scan-issues = { $count ->
    [one] Un fichier ou dossier de musique n'a pas pu être lu
   *[other] { $count } fichiers ou dossiers de musique n'ont pas pu être lus
}
toast-folder-removed = { $name } retiré
toast-folder-missing = { $name } n'est plus sur le disque
toast-history-removed = { $count ->
    [one] Retiré de l'historique
   *[other] { $count } titres retirés de l'historique
}
toast-history-remove-failed = Un titre n'a pas pu être retiré de l'historique
toast-history-restore-failed = L'historique n'a pas pu être restauré
toast-history-clear-failed = L'historique n'a pas pu être effacé

toast-sample-plain = L'événement a été créé
toast-sample-done = Enregistré dans votre bibliothèque
toast-sample-info = Arrivez 10 minutes avant l'événement.
toast-sample-warning = Votre session se termine dans cinq minutes
toast-sample-failed = Le serveur est injoignable
toast-sample-loading = Envoi de vos titres
toast-sample-event = Événement créé
toast-sample-event-detail = Dimanche 3 décembre à 9 h 00
toast-sample-delete = { $name } supprimé
toast-sample-undo = Annuler
toast-sample-cancel = Annuler
toast-sample-undone = Annulé
toast-sample-queued = { $name } ajouté à la file d'attente
toast-sample-long = Ce toast en dit bien plus que les autres, donc le texte doit passer sur une deuxième, voire une troisième ligne sans pousser le bouton de fermeture hors de la carte
toast-sample-saving = Enregistrement de { $name }
toast-sample-saved = { $name } enregistré
toast-sample-save-failed = { $name } n'a pas pu être enregistré
toast-sample-save-failed-detail = Le serveur a répondu 503 Service Unavailable
toast-sample-lasting = Celui-ci reste affiché jusqu'à ce que vous le fermiez
toast-sample-burst = Toast numéro { $name }
toast-scrobble-key-refused = { $name } a refusé votre clé API
toast-scrobble-key-refused-note = Depuis le 1er décembre 2026, Last.fm n'accepte que les comptes Last.fm Pro.
