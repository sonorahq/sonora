members-title = Membres
members-empty = Lancez ou rejoignez une Session pour voir qui écoute avec vous
members-picked = A ajouté le titre en cours à la file d'attente

# login
login-restoring = Vérification de votre session enregistrée…
login-authorizing = En attente de l'autorisation dans votre navigateur…
login-browser-confirmed = Connexion réussie. Vous pouvez revenir dans Sonora.
login-signed-in = Connecté en tant que { $name }
login-failed-title = Échec de la connexion
login-window-title = Se connecter à { $provider }
login-problem-region = Spotify n'ouvre pas de session depuis le pays où vous êtes. Connectez-vous depuis votre pays d'origine, ou changez le pays de votre compte Spotify.
login-problem-credentials = Votre session enregistrée pour ce service n'est plus valide. Reconnectez-vous pour continuer.
login-problem-password = Le serveur n'a pas accepté ce nom d'utilisateur et ce mot de passe. Vérifiez-les et réessayez.
login-problem-network = Sonora n'a pas pu joindre le service de musique. Vérifiez votre connexion internet et réessayez.
login-problem-blocked = Le service de musique refuse les connexions depuis votre réseau. Si vous utilisez un VPN, essayez un autre serveur ou désactivez-le.
login-problem-cancelled = La connexion n'a pas été approuvée dans le navigateur, ou le délai a expiré. Recommencez pour aller au bout.
login-problem-refused = Spotify a refusé la connexion. Patientez un instant et réessayez.
login-problem-premium = Sonora diffuse via Spotify Premium, et ce compte ne l'a pas. Connectez-vous avec un compte Premium pour continuer.
login-problem-subscription = Aucun abonnement actif sur cet identifiant Apple.
login-subscription-check = Vérifier Apple Music
login-sign-in = Se connecter avec { $provider }
login-connect-cookies = Coller les cookies manuellement
login-cookie-open = Ouvrir { $provider }
login-cookie-submit = Continuer
login-cookie-hint = Collez ici l'en-tête de requête Cookie
login-cookie-step-1 = Ouvrez music.youtube.com et vérifiez que vous êtes connecté. Une fenêtre de navigation privée fonctionne le mieux.
login-cookie-step-2 = Appuyez sur F12, ouvrez l'onglet Réseau et rechargez la page.
login-cookie-step-3 = Sélectionnez une requête nommée « browse » ou « next ».
login-cookie-step-4 = Dans les en-têtes, trouvez Cookie sous les en-têtes de requête, faites un clic droit dessus et copiez sa valeur.
login-cookie-step-note = Collez la valeur entière ci-dessous : le panneau Cookies de la requête ne suffit pas, car la valeur doit contenir SAPISID et __Secure-3PAPISID.
login-cookie-header-title = Collez vos cookies { $provider } pour terminer la connexion
login-cookie-apple-step-3 = Sélectionnez n'importe quelle requête vers { $site }.
login-cookie-apple-note = Veillez à coller la valeur entière, y compris { $cookie }.
login-cookie-named-title = Collez votre cookie { $provider } pour terminer la connexion
login-cookie-named-hint = Collez ici la valeur du cookie
login-cookie-named-step-1 = Ouvrez { $site } et vérifiez que vous êtes connecté.
login-cookie-named-step-2 = Appuyez sur F12 et ouvrez l'onglet Stockage dans Firefox, ou l'onglet Application dans Chrome.
login-cookie-named-step-3 = Dépliez Cookies, sélectionnez { $site } et trouvez le cookie nommé { $cookie }.
login-cookie-named-step-4 = Double-cliquez sur sa valeur et copiez-la.
login-cookie-named-note = La valeur de { $cookie } seule suffit. Un en-tête Cookie entier copié depuis l'onglet Réseau fonctionne aussi.
login-guest-title = Mode invité
login-guest-use = Utiliser le mode invité
login-usage-consent = Aidez-nous à estimer combien de personnes utilisent Sonora.
login-device-code = Saisissez ce code sur { $url }
login-server-title = Connectez-vous à votre serveur Subsonic
login-server-detail = Navidrome, Gonic ou tout autre serveur OpenSubsonic.
login-server-hint = https://music.example.com
login-jellyfin-title = Se connecter à Jellyfin
login-jellyfin-detail = Connectez-vous avec votre compte Jellyfin.
login-quick-connect = Se connecter avec Quick Connect
login-username-hint = Nom d'utilisateur
login-password-hint = Mot de passe
login-server-submit = Se connecter
login-account-title = Choisir un compte
login-account-detail = Cette session est connectée à plusieurs comptes Google. Choisissez celui que Sonora doit utiliser.
login-profile-title = Choisir un profil
login-profile-detail = Ce compte a plusieurs profils. Choisissez celui que Sonora doit utiliser.
login-server-pick-title = Choisir un serveur
login-server-pick-detail = Ce compte Plex a accès à plusieurs serveurs. Choisissez celui sur lequel Sonora doit lire.
login-library-title = Choisir une bibliothèque musicale
login-library-detail = Ce serveur a plusieurs bibliothèques musicales. Choisissez celle que Sonora doit afficher.
login-choose-title = Se connecter à { $provider }
login-choose-detail = Choisissez comment vous connecter à { $provider }.
login-providers = Services de musique
login-welcome-title = Bienvenue dans Sonora
login-welcome-detail = Vous pourrez ajouter d'autres services plus tard dans les paramètres.
login-or = ou
login-offline-title = Hors ligne
login-offline-use = Continuer hors ligne

# album and playlist pages

# artist page
artist-eyebrow = Artiste
artist-monthly-listeners = { $count ->
    [one] { $value } auditeur mensuel
   *[other] { $value } auditeurs mensuels
}
artist-followers = { $count ->
    [one] { $value } abonné
   *[other] { $value } abonnés
}
artist-popular = Populaires
artist-popular-empty = Rien à écouter de cet artiste pour l'instant
artist-favorite-songs = Vos titres favoris
artist-favorite-songs-count = { $count ->
    [one] { $count } titre dans vos favoris
   *[other] { $count } titres dans vos favoris
}
artist-releases = Sorties
artist-filter-all = Toutes
artist-filter-singles = Singles
artist-filter-eps = EP
artist-appears-on = Apparaît sur
album-also-like = Vous aimerez peut-être aussi
album-label = ℗ { $label }

# user profile page
user-eyebrow = Profil
user-followers = { $count ->
    [one] { $value } abonné
   *[other] { $value } abonnés
}
user-following = { $count ->
    [one] { $value } abonnement
   *[other] { $value } abonnements
}
user-playlists = Playlists publiques
user-playlists-empty = Aucune playlist publique pour le moment

# home page
home-quick-picks = Sélection rapide
home-quick-picks-empty = Likez quelques titres et ils apparaîtront ici
home-recently-added = Ajoutés récemment
home-newest-releases = Dernières sorties
home-recently-played = Écoutés récemment
home-most-played = Les plus écoutés
home-favorite-albums = Albums favoris
home-artists = Artistes
home-collection-albums = Albums de votre collection

# powerbar (quick search)
powerbar-title = Recherche rapide
powerbar-open = Ouvrir
powerbar-song = Aller au titre

# search page
search-placeholder = Que voulez-vous écouter ?
search-browse = Parcourir
search-submit = Rechercher
search-open-link = Ouvrir le lien dans Sonora
search-recent = Recherches récentes
search-forget = Retirer de l'historique
genre-empty = Rien à afficher ici pour l'instant
search-best-match = Meilleur résultat
search-no-matches = Aucun résultat
search-results = Résultats
search-artists = Artistes
search-albums-playlists = Albums et playlists
search-tag = { $kind } ·
search-saved =
    { $count ->
        [one] { $count } titre dans la bibliothèque
       *[other] { $count } titres dans la bibliothèque
    }

# song page
song-eyebrow = Titre
song-view-album = Voir l'album
song-about = À propos de ce titre
song-album = Album
song-album-artist = Artiste de l'album
song-released = Sortie
song-streams = Écoutes
song-position = Position
song-label = Label
song-popularity = Popularité
song-disc-track = Disque { $disc }, piste { $track }
song-track = Piste { $track }
song-credits = Crédits
song-performed-by = Interprété par
song-details = Genres et détails
song-genres = Genres
song-tempo = Tempo
song-moods = Ambiances
song-tags = Tags
song-language = Langue
song-content = Contenu
song-explicit = Explicite
song-local = Fichier local
song-clean = Tout public
artist-about = À propos de l'artiste
artist-about-fallback = Découvrez les titres populaires et les sorties de l'artiste.
artist-about-open = Aller à l'artiste
song-copyright = © { $notice }
track-row-name = { $title } par { $artists }

# tags
tags-edit-title = Modifier les tags
tags-sheet-song = Titre
tags-sheet-album = Album
tags-sheet-details = Détails
tags-title = Titre
tags-artist = Artiste
tags-artists = Artistes
tags-add-artist = Ajouter un artiste
tags-remove-artist = Retirer cet artiste
tags-track = Numéro de piste
tags-track-total = Titres dans la sortie
tags-disc = Numéro de disque
tags-disc-total = Disques dans la sortie
tags-album = Album
tags-album-artist = Artiste de l’album
tags-year = Année
tags-genre = Genre
tags-composer = Compositeur
tags-publisher = Éditeur
tags-isrc = ISRC
tags-comment = Commentaire
tags-keep-dates = Garder la date du fichier
