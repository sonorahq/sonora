members-title = Participantes
members-empty = Inicia una Sesión o únete a una para ver quién escucha contigo
members-picked = Añadió a la cola la canción que suena ahora
members-listens-on = { $name }, escuchando en { $service }

# login
login-restoring = Comprobando tu sesión guardada…
login-authorizing = Esperando la autorización en tu navegador…
login-browser-confirmed = Inicio de sesión completado. Ya puedes volver a Sonora.
login-signed-in = Sesión iniciada como { $name }
login-failed-title = No se pudo iniciar sesión
login-window-title = Iniciar sesión en { $provider }
challenge-window-title = Demuéstrale a { $provider } que no eres un robot
login-problem-region = Spotify no abre una sesión desde el país en el que estás. Inicia sesión desde tu país de origen o cambia el país en tu cuenta de Spotify.
login-problem-credentials = Tu sesión guardada de este servicio ya no es válida. Inicia sesión de nuevo para continuar.
login-problem-password = El servidor no aceptó ese nombre de usuario y contraseña. Revísalos e inténtalo de nuevo.
login-problem-network = Sonora no pudo conectarse con el servicio de música. Revisa tu conexión a internet e inténtalo de nuevo.
login-problem-blocked = El servicio de música rechaza las conexiones desde tu red. Si usas una VPN, prueba otro servidor o desactívala.
login-problem-cancelled = El inicio de sesión no se aprobó en el navegador o se agotó el tiempo. Empieza de nuevo para terminar.
login-problem-refused = Spotify rechazó el inicio de sesión. Espera un momento e inténtalo de nuevo.
login-problem-premium = Sonora reproduce a través de Spotify Premium y esta cuenta no lo tiene. Inicia sesión con una cuenta Premium para continuar.
login-problem-subscription = Este ID de Apple no tiene ninguna suscripción activa.
login-subscription-check = Comprobar Apple Music
login-sign-in = Iniciar sesión con { $provider }
login-connect-cookies = Pegar las cookies manualmente
login-cookie-open = Abrir { $provider }
login-cookie-submit = Continuar
login-cookie-hint = Pega aquí el encabezado de solicitud Cookie
login-cookie-step-1 = Abre music.youtube.com y comprueba que has iniciado sesión. Funciona mejor en una ventana de incógnito.
login-cookie-step-2 = Pulsa F12, abre la pestaña Red y recarga la página.
login-cookie-step-3 = Selecciona cualquier solicitud llamada "browse" o "next".
login-cookie-step-4 = En Encabezados, busca Cookie dentro de los encabezados de solicitud, haz clic derecho y copia su valor.
login-cookie-step-note = Pega el valor completo abajo: el panel de cookies de la solicitud no basta, porque el valor tiene que llevar SAPISID y __Secure-3PAPISID.
login-cookie-header-title = Pega las cookies de { $provider } para terminar de iniciar sesión
login-cookie-apple-step-3 = Selecciona cualquier solicitud a { $site }.
login-cookie-apple-note = Asegúrate de pegar el valor completo, incluido { $cookie }.
login-cookie-named-title = Pega la cookie de { $provider } para terminar de iniciar sesión
login-cookie-named-hint = Pega aquí el valor de la cookie
login-cookie-named-step-1 = Abre { $site } y comprueba que has iniciado sesión.
login-cookie-named-step-2 = Pulsa F12 y abre la pestaña Almacenamiento en Firefox, o la pestaña Aplicación en Chrome.
login-cookie-named-step-3 = Despliega Cookies, selecciona { $site } y busca la cookie llamada { $cookie }.
login-cookie-named-step-4 = Haz doble clic en su valor y cópialo.
login-cookie-named-note = Basta con el valor de { $cookie }. También sirve un encabezado Cookie completo copiado desde la pestaña Red.
login-guest-title = Modo invitado
login-guest-use = Usar el modo invitado
login-usage-consent = Ayúdanos a estimar cuánta gente usa Sonora.
login-device-code = Introduce este código en { $url }
login-server-title = Conéctate a tu servidor Subsonic
login-server-detail = Navidrome, Gonic o cualquier servidor OpenSubsonic.
login-subsonic-hint = Para Navidrome, Gonic y cualquier otro servidor OpenSubsonic.
login-server-hint = https://music.example.com
login-jellyfin-title = Conectar con Jellyfin
login-jellyfin-detail = Inicia sesión con tu cuenta de Jellyfin.
login-quick-connect = Iniciar sesión con Quick Connect
login-username-hint = Nombre de usuario
login-password-hint = Contraseña
login-server-submit = Iniciar sesión
login-account-title = Elige una cuenta
login-account-detail = Esta sesión tiene iniciada la sesión en más de una cuenta de Google. Elige la que debe usar Sonora.
login-profile-title = Elige un perfil
login-profile-detail = Esta cuenta tiene más de un perfil. Elige el que debe usar Sonora.
login-server-pick-title = Elige un servidor
login-server-pick-detail = Esta cuenta de Plex puede usar más de un servidor. Elige desde cuál debe reproducir Sonora.
login-library-title = Elige una biblioteca de música
login-library-detail = Este servidor tiene más de una biblioteca de música. Elige la que debe mostrar Sonora.
login-choose-title = Iniciar sesión en { $provider }
login-choose-detail = Elige cómo iniciar sesión en { $provider }.
login-providers = Servicios de música
login-welcome-title = Te damos la bienvenida a Sonora
login-welcome-detail = Puedes añadir más servicios más tarde en Ajustes.
login-or = o
login-offline-title = Sin conexión
login-offline-use = Continuar sin conexión
folder-empty = Esta carpeta está vacía
folder-missing = Esta carpeta ya no está en tu biblioteca

# album and playlist pages

# artist page
artist-eyebrow = Artista
artist-monthly-listeners = { $count ->
    [one] { $value } oyente mensual
   *[other] { $value } oyentes mensuales
}
artist-followers = { $count ->
    [one] { $value } seguidor
   *[other] { $value } seguidores
}
artist-popular = Popular
artist-popular-empty = Todavía no hay nada que reproducir de este artista
artist-favorite-songs = Tus canciones favoritas
artist-favorite-songs-count = { $count ->
    [one] { $count } canción en tus Favoritos
   *[other] { $count } canciones en tus Favoritos
}
artist-releases = Lanzamientos
release-countdown-heading = Cuenta atrás para el lanzamiento
release-countdown-left =
    Sale en { $days ->
        [one] { $days } día
       *[other] { $days } días
    }, { $hours ->
        [one] { $hours } hora
       *[other] { $hours } horas
    }, { $minutes ->
        [one] { $minutes } minuto
       *[other] { $minutes } minutos
    } y { $seconds ->
        [one] { $seconds } segundo
       *[other] { $seconds } segundos
    }
release-countdown-days = { $count ->
        [one] Día
       *[other] Días
    }
release-countdown-hours = { $count ->
        [one] Hora
       *[other] Horas
    }
release-countdown-minutes = { $count ->
        [one] Minuto
       *[other] Minutos
    }
release-countdown-seconds = { $count ->
        [one] Segundo
       *[other] Segundos
    }
artist-filter-all = Todo
artist-filter-singles = Sencillos
artist-filter-eps = EP
artist-playlists = Listas
artist-appears-on = Aparece en
album-also-like = También te puede gustar
album-more-by = Más de { $artist }
album-similar-artists = Artistas similares
album-label = ℗ { $label }
album-disc = Disco { $number }
album-disc-work = Disco { $number } · { $work }
album-other-tracks = Otras pistas

# mezcla de listas
playlist-mix = Mezcla
playlist-mix-active = Mezcla activada
playlist-mix-auto = Automática
playlist-mix-custom = Personalizada
playlist-mix-not-mixable = No se puede mezclar
playlist-mix-preset-none = Sin transición
playlist-mix-preset-fade = Fundido
playlist-mix-preset-fusion = Fusión
playlist-mix-preset-crescendo = Crescendo
playlist-mix-preset-crossover = Crossover
playlist-mix-preset-cut = Corte
playlist-mix-preset-wave = Onda
playlist-mix-preset-dissolve = Disolución
playlist-mix-preset-surge = Impulso
playlist-mix-preset-afterglow = Halo
playlist-transition-edit = Editar transición
playlist-transition-edit-preset = Editar transición ({ $preset })
playlist-transition-expand = Ampliar el editor de transición
playlist-transition-collapse = Volver al panel lateral
playlist-transition-close = Cerrar el editor de transición
playlist-transition-outgoing = Pista saliente
playlist-transition-incoming = Pista entrante
playlist-transition-wave = Entrada de la pista entrante en milisegundos
playlist-transition-bpm = { $bpm } BPM
playlist-transition-bars = { $count ->
    [one] { $count } compás
   *[other] { $count } compases
}
playlist-transition-bar-choice = { $count }
playlist-transition-preset = Preajuste
playlist-transition-beatmatch = Beatmatching
playlist-transition-try = Probar
playlist-transition-loading = Cargando el análisis de las pistas…
playlist-transition-load-failed = No se pudo cargar el análisis de la transición.
playlist-transition-save-failed = No se pudo guardar la transición. Recarga la playlist si ha cambiado.

# user profile page
user-eyebrow = Perfil
user-followers = { $count ->
    [one] { $value } seguidor
   *[other] { $value } seguidores
}
user-following = { $count ->
   *[other] { $value } siguiendo
}
user-playlists = Listas públicas
user-playlists-empty = Todavía no hay listas públicas

# home page
home-quick-picks = Selección rápida
home-quick-picks-empty = Marca algunas canciones como favoritas y aparecerán aquí
home-recently-added = Añadidos recientemente
home-newest-releases = Lanzamientos más recientes
home-recently-played = Reproducidos recientemente
home-most-played = Lo más reproducido
home-favorite-albums = Álbumes favoritos
home-artists = Artistas
home-collection-albums = Álbumes de tu colección

# powerbar (quick search)
powerbar-title = Búsqueda rápida
powerbar-open = Abrir
powerbar-queue = Añadir a la cola
powerbar-song = Ir a la canción

# search page
search-placeholder = ¿Qué quieres escuchar?
search-browse = Explorar
search-submit = Buscar
search-open-link = Abrir el enlace en Sonora
search-recent = Búsquedas recientes
search-forget = Quitar del historial
genre-empty = Todavía no hay nada que mostrar aquí
genre-featured = Destacados
search-best-match = Mejor coincidencia
search-no-matches = Sin coincidencias
search-results = Resultados
search-artists = Artistas
search-albums-playlists = Álbumes y listas
search-songs-stations = Canciones y estaciones de radio
search-tag = { $kind } ·
search-saved =
    { $count ->
        [one] { $count } canción en la biblioteca
       *[other] { $count } canciones en la biblioteca
    }

# song page
song-eyebrow = Canción
song-view-album = Ver álbum
song-show-in-folder = Mostrar en la carpeta
song-album-artist = Artista del álbum
song-description = Descripción
song-position = Posición
song-label = Sello
song-credits = Créditos
song-performed-by = Interpretada por
song-credits-performance = Intérpretes
song-credits-writing = Composición y letra
song-credits-production = Producción e ingeniería
song-credits-sources = Fuentes
song-role-main-artist = Artista principal
song-role-featured-artist = Artista invitado
song-role-performer = Intérprete
song-role-remixer = Remezclador
song-role-actor = Actor
song-role-conductor = Director
song-role-orchestra = Orquesta
song-role-composer = Compositor
song-role-lyricist = Letrista
song-role-writer = Autor
song-role-arranger = Arreglista
song-role-producer = Productor
song-role-co-producer = Coproductor
song-role-mixing-engineer = Ingeniero de mezcla
song-role-mastering-engineer = Ingeniero de masterización
song-role-recording-engineer = Ingeniero de grabación
song-role-engineer = Ingeniero
song-role-publisher = Editorial
song-role-assistant-engineer = Asistente de ingeniería
song-role-executive-producer = Productor ejecutivo
song-role-vocalist = Voz
song-role-background-vocalist = Coros
song-role-programmer = Programación
song-role-soloist = Solista
song-role-choir = Coro
song-role-chorus-master = Director de coro
song-role-concertmaster = Concertino
song-tempo = Tempo
song-language = Idioma
song-explicit = Explícito
song-local = Archivo local
artist-about = Sobre el artista
artist-about-fallback = Descubre las canciones populares y los lanzamientos del artista.
artist-about-open = Ir al artista
song-copyright = © { $notice }
track-row-name = { $title } de { $artists }

# tags
tags-edit-title = Editar etiquetas
tags-sheet-song = Canción
tags-sheet-album = Álbum
tags-sheet-details = Detalles
tags-title = Título
tags-artist = Artista
tags-artists = Artistas
tags-add-artist = Añadir un artista
tags-remove-artist = Quitar este artista
tags-track = Número de pista
tags-track-total = Pistas del lanzamiento
tags-disc = Número de disco
tags-disc-total = Discos del lanzamiento
tags-album = Álbum
tags-album-artist = Artista del álbum
tags-album-artists = Artistas del álbum
tags-year = Año
tags-genre = Género
tags-composer = Compositor
tags-publisher = Editora
tags-isrc = ISRC
tags-comment = Comentario
tags-keep-dates = Mantener fecha del archivo

# Nuevos lanzamientos
releases-eyebrow = De los artistas que sigues
releases-checking = Consultando { $done } de { $total } artistas
releases-filters = Tipos de lanzamiento
releases-filter-albums = Álbumes
releases-filter-singles = Sencillos y EP
releases-filter-compilations = Recopilaciones
releases-filter-appears-on = Colaboraciones
releases-empty = Los artistas que sigues no tienen lanzamientos en este período.
releases-no-artists = Sigue a artistas para ver aquí sus nuevos lanzamientos.
releases-filtered = No hay lanzamientos de estos tipos.
releases-not-loaded = No se pudieron cargar los nuevos lanzamientos.
releases-load-more = Cargar más
releases-this-week = Esta semana
releases-last-week = La semana pasada
releases-month = { $month ->
    [1] enero
    [2] febrero
    [3] marzo
    [4] abril
    [5] mayo
    [6] junio
    [7] julio
    [8] agosto
    [9] septiembre
    [10] octubre
    [11] noviembre
   *[12] diciembre
}
releases-month-year = { releases-month } de { $year }
releases-unsupported = Este servicio aún no admite los nuevos lanzamientos.
releases-guest = Nuevos lanzamientos no está disponible en modo invitado. Como no has iniciado sesión, Sonora no puede saber qué artistas sigues.
releases-offline = Vuelve a conectarte para terminar de cargar los lanzamientos.
releases-incomplete = No se pudieron cargar los lanzamientos de algunos artistas.
song-fans = Fans
song-fans-boards = Tabla de fans
song-fans-top = Más escuchas
song-fans-first = Primeros
song-fans-top-caption = Quienes más la han escuchado
song-fans-first-caption = Quienes más la escucharon en { $days ->
    [one] su primer día
   *[other] sus primeros { $days } días
}
song-fan-plays = { $count ->
    [one] { $shown } reproducción
   *[other] { $shown } reproducciones
}
