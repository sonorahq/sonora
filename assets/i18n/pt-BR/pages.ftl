members-title = Participantes
members-empty = Inicie uma sessão ou entre em uma para ver quem está ouvindo com você
members-picked = Adicionou à fila a música que está tocando

# login
login-restoring = Verificando sua sessão salva…
login-authorizing = Aguardando autorização no seu navegador…
login-browser-confirmed = Login concluído. Você já pode voltar ao Sonora.
login-signed-in = Conectado como { $name }
login-failed-title = Falha no login
login-window-title = Entrar no { $provider }
login-problem-region = O Spotify não abrirá uma sessão do país onde você está. Faça login do seu país de origem ou altere o país na sua conta do Spotify.
login-problem-credentials = Sua sessão salva deste serviço não é mais válida. Faça login novamente para continuar.
login-problem-password = O servidor não aceitou esse nome de usuário e senha. Confira os dados e tente novamente.
login-problem-network = O Sonora não conseguiu acessar o serviço de música. Verifique sua conexão com a internet e tente novamente.
login-problem-blocked = O serviço de música está recusando conexões da sua rede. Se você usa uma VPN, tente outro servidor ou desative-a.
login-problem-cancelled = O login não foi aprovado no navegador ou o tempo esgotou. Recomece para finalizar.
login-problem-refused = O Spotify recusou o login. Aguarde um momento e tente novamente.
login-problem-premium = O Sonora usa o Spotify Premium para reproduzir, e esta conta não possui o plano. Faça login com uma conta Premium para continuar.
login-problem-subscription = Este ID Apple não tem uma assinatura ativa.
login-subscription-check = Verificar Apple Music
login-sign-in = Entrar com { $provider }
login-connect-cookies = Colar cookies manualmente
login-cookie-open = Abrir { $provider }
login-cookie-submit = Continuar
login-cookie-hint = Cole o cabeçalho Cookie aqui
login-cookie-step-1 = Acesse music.youtube.com e certifique-se de estar conectado. Funciona melhor em uma janela anônima.
login-cookie-step-2 = Pressione F12, abra a guia Rede e recarregue a página.
login-cookie-step-3 = Selecione qualquer requisição chamada "browse" ou "next".
login-cookie-step-4 = Em Cabeçalhos, encontre Cookie em Cabeçalhos da Requisição, clique com o botão direito e copie o valor.
login-cookie-step-note = Cole o valor completo abaixo: o painel Cookies da requisição não é suficiente, pois o valor precisa conter SAPISID e __Secure-3PAPISID.
login-cookie-header-title = Cole seus cookies do { $provider } para concluir o login
login-cookie-apple-step-3 = Selecione qualquer requisição para { $site }.
login-cookie-apple-note = Cole o valor completo, incluindo { $cookie }.
login-cookie-named-title = Cole seu cookie do { $provider } para concluir o login
login-cookie-named-hint = Cole o valor do cookie aqui
login-cookie-named-step-1 = Acesse { $site } e certifique-se de estar conectado.
login-cookie-named-step-2 = Pressione F12 e abra a guia Armazenamento no Firefox ou a guia Aplicativo no Chrome.
login-cookie-named-step-3 = Expanda Cookies, selecione { $site } e encontre o cookie chamado { $cookie }.
login-cookie-named-step-4 = Clique duas vezes no valor e copie-o.
login-cookie-named-note = Só o valor de { $cookie } já basta. Um cabeçalho Cookie inteiro copiado da guia Rede também funciona.
login-guest-title = Modo convidado
login-guest-use = Usar modo convidado
login-usage-consent = Ajude-nos a estimar quantas pessoas usam o Sonora.
login-device-code = Digite este código em { $url }
login-server-title = Conecte-se ao seu servidor Subsonic
login-server-detail = Navidrome, Gonic ou qualquer servidor OpenSubsonic.
login-server-hint = https://music.example.com
login-jellyfin-title = Conectar ao Jellyfin
login-jellyfin-detail = Entre com sua conta do Jellyfin.
login-quick-connect = Entrar com Quick Connect
login-username-hint = Usuário
login-password-hint = Senha
login-server-submit = Entrar
login-account-title = Escolha uma conta
login-account-detail = Esta sessão está conectada a mais de uma conta Google. Escolha qual o Sonora deve usar.
login-profile-title = Escolha um perfil
login-profile-detail = Esta conta tem mais de um perfil. Escolha qual o Sonora deve usar.
login-server-pick-title = Escolha um servidor
login-server-pick-detail = Esta conta do Plex pode usar mais de um servidor. Escolha de qual o Sonora deve tocar.
login-library-title = Escolha uma biblioteca de música
login-library-detail = Este servidor tem mais de uma biblioteca de música. Escolha qual o Sonora deve mostrar.
login-choose-title = Entrar no { $provider }
login-choose-detail = Escolha como entrar no { $provider }.
login-providers = Serviços de música
login-welcome-title = Boas-vindas ao Sonora
login-welcome-detail = Você pode adicionar mais serviços depois nas configurações.
login-or = ou
login-offline-title = Offline
login-offline-use = Continuar offline

# album and playlist pages

# artist page
artist-eyebrow = Artista
artist-monthly-listeners = { $count ->
    [one] { $value } ouvinte mensal
   *[other] { $value } ouvintes mensais
}
artist-followers = { $count ->
    [one] { $value } seguidor
   *[other] { $value } seguidores
}
artist-popular = Populares
artist-popular-empty = Nada para tocar deste artista ainda
artist-favorite-songs = Suas músicas favoritas
artist-favorite-songs-count = { $count ->
    [one] { $count } música nas suas Favoritas
   *[other] { $count } músicas nas suas Favoritas
}
artist-releases = Lançamentos
artist-filter-all = Tudo
artist-filter-singles = Singles
artist-filter-eps = EPs
artist-appears-on = Aparece em
album-also-like = Você também pode gostar
album-label = ℗ { $label }

# user profile page
user-eyebrow = Perfil
user-followers = { $count ->
    [one] { $value } seguidor
   *[other] { $value } seguidores
}
user-following = { $count ->
   *[other] { $value } seguindo
}
user-playlists = Playlists públicas
user-playlists-empty = Nenhuma playlist pública ainda

# home page
home-quick-picks = Escolhas rápidas
home-quick-picks-empty = Curta algumas músicas e elas aparecerão aqui
home-recently-added = Adicionados recentemente
home-newest-releases = Lançamentos mais recentes
home-recently-played = Tocados recentemente
home-most-played = Mais ouvidas
home-favorite-albums = Álbuns favoritos
home-artists = Artistas
home-collection-albums = Álbuns da sua coleção

# powerbar (quick search)
powerbar-title = Pesquisa rápida
powerbar-open = Abrir
powerbar-song = Ir para a música

# search page
search-placeholder = O que você quer ouvir?
search-browse = Explorar
search-submit = Buscar
search-open-link = Abrir link no Sonora
search-recent = Buscas recentes
search-forget = Remover do histórico
genre-empty = Nada para mostrar aqui ainda
search-best-match = Melhor resultado
search-no-matches = Nenhum resultado
search-results = Resultados
search-artists = Artistas
search-albums-playlists = Álbuns e playlists
search-tag = { $kind } ·
search-saved =
    { $count ->
        [one] { $count } música na Biblioteca
       *[other] { $count } músicas na Biblioteca
    }

# song page
song-eyebrow = Música
song-view-album = Ver álbum
song-about = Sobre esta música
song-album = Álbum
song-album-artist = Artista do álbum
song-released = Lançada
song-streams = Reproduções
song-position = Posição
song-label = Gravadora
song-popularity = Popularidade
song-disc-track = Disco { $disc }, faixa { $track }
song-track = Faixa { $track }
song-credits = Créditos
song-performed-by = Interpretada por
song-details = Gêneros e detalhes
song-genres = Gêneros
song-tempo = Andamento
song-moods = Climas
song-tags = Tags
song-language = Idioma
song-content = Conteúdo
song-explicit = Explícito
song-local = Arquivo local
song-clean = Limpo
artist-about = Sobre o artista
artist-about-fallback = Explore as músicas e lançamentos populares do artista.
artist-about-open = Ir para o artista
song-copyright = © { $notice }
track-row-name = { $title } de { $artists }

# tags
tags-edit-title = Editar tags
tags-sheet-song = Música
tags-sheet-album = Álbum
tags-sheet-details = Detalhes
tags-title = Título
tags-artist = Artista
tags-artists = Artistas
tags-add-artist = Adicionar um artista
tags-remove-artist = Remover este artista
tags-track = Número da faixa
tags-track-total = Faixas no lançamento
tags-disc = Número do disco
tags-disc-total = Discos no lançamento
tags-album = Álbum
tags-album-artist = Artista do álbum
tags-year = Ano
tags-genre = Gênero
tags-composer = Compositor
tags-publisher = Editora
tags-isrc = ISRC
tags-comment = Comentário
tags-keep-dates = Manter data do arquivo
