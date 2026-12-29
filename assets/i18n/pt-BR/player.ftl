# queue panel
queue-title = Fila
queue-history = Histórico
queue-now-playing = Tocando agora
queue-from = De
queue-from-radio = Rádio de { $name }
queue-next-in-queue = A seguir na fila
queue-up-next = A seguir
queue-reset = Redefinir
queue-clear = Limpar
queue-added-by = Adicionado por { $name }
queue-empty = Sua fila está vazia
queue-similar = Faixas semelhantes
queue-radio = Reprodução automática de faixas semelhantes
queue-recommended = Recomendada pelo aleatório inteligente
queue-return-playing = Voltar ao que está tocando

# player bar
player-nothing-playing = Nada tocando
player-shuffle = Aleatório
player-shuffle-on = Aleatório ativado
player-shuffle-smart = Aleatório inteligente
player-repeat = Repetir
player-repeat-all = Repetir tudo
player-repeat-one = Repetir uma
player-mute = Silenciar
player-unmute = Ativar som
player-previous = Faixa anterior
player-next = Próxima faixa
player-previous-station = Estação anterior
player-next-station = Próxima estação
player-fullscreen = Tocando agora
player-fullscreen-leave = Sair do Tocando agora
player-time-left = -{ $time }
player-time-left-spoken = Tempo restante: { $time }
devices-this-computer = Este computador
devices-connecting = Conectando…
devices-jam-join = Entrar em uma Jam…
devices-jam-join-title = Entrar em uma Jam
devices-jam-join-detail = Cole o link que um amigo compartilhou com você
devices-jam-link-hint = Link da Jam
devices-jam-start = Iniciar uma Jam
devices-jam-copy = Copiar link da Jam
devices-jam-code-menu = Mostrar código QR
devices-jam-code-title = Escaneie para entrar na Jam de { $host }
devices-jam-code-title-anonymous = Escaneie para entrar na Jam
devices-jam-code-close = Fechar
devices-jam-leave = Sair da Jam
devices-jam-end = Encerrar Jam
devices-jam-host = Anfitrião
devices-jam-you = Você
devices-jam-remove = Remover
devices-jam-people = { $count ->
    [one] { $count } pessoa nesta Jam
   *[other] { $count } pessoas nesta Jam
}
devices-jam-remove-member = Remover { $name }
devices-jam-invite-title = Entrar na Jam de { $host }?
devices-jam-invite-title-anonymous = Entrar nesta Jam?
devices-jam-invite-detail = { $count ->
    [one] { $count } pessoa já está nesta Jam.
   *[other] { $count } pessoas já estão nesta Jam.
}
devices-jam-invite-join = Entrar
player-sessions = Sessões
devices-spotify-jams = Jams do Spotify
devices-session-start = Iniciar uma sessão
devices-session-join = Entrar em uma sessão…
devices-session-join-title = Entrar em uma sessão
devices-session-join-detail = Digite o código que um amigo compartilhou com você
devices-session-join-confirm = Entrar
player-session-looking = Procurando { $name } no seu serviço
player-session-held = Aguardando a sessão passar de { $name }
devices-session-code = Código da sessão
devices-session-code-menu = Mostrar código da sessão
devices-session-code-title = Código da sua sessão
devices-session-code-detail = Qualquer pessoa conectada ao { $provider } pode entrar com este código
devices-session-code-detail-any = Qualquer pessoa pode entrar com este código, seja qual for o serviço que ela usa
devices-session-code-close = Concluído
devices-session-copy = Copiar código
devices-session-leave = Sair da sessão
devices-session-end = Encerrar sessão
devices-session-reconnecting = Reconectando…
devices-session-people = { $count ->
    [one] { $count } pessoa nesta sessão
   *[other] { $count } pessoas nesta sessão
}
fullscreen-artwork = Capa
fullscreen-panels = Visualizações de Tocando agora

# play button
play-pause = Pausar
play-stop = Parar
play-resume = Retomar
signal-path-codec-alac = ALAC
signal-path-codec-pcm = PCM
signal-path-codec-other = Outro codec
comments-title = Comentários
comments-nothing = Toque algo para ler o que os ouvintes dizem
comments-unsupported = O serviço desta música não tem comentários
comments-failed = Não foi possível carregar os comentários
comments-empty = Ninguém comentou nesta música ainda
comments-closed = Os comentários estão desativados nesta música
comments-loading = Carregando mais comentários…
comments-row = { $name }: { $text }
comments-row-at = { $name } em { $time }: { $text }
comments-play-from = Tocar a partir de { $time }
comments-reply = Responder
comments-delete = Excluir
comments-artist = Artista
comments-liked-by = Curtido por { $name }
comments-replies = { $count ->
    [one] { $count } resposta
   *[other] { $count } respostas
}
comments-replies-hide = Ocultar respostas
comments-replies-more = Mais respostas
comments-read-more = Ler mais
comments-loading-replies = Carregando respostas…
comments-like = Curtir
comments-unlike = Remover curtida
comments-likes = { $count ->
    [one] { $count } curtida
   *[other] { $count } curtidas
}
comments-count = { $count ->
    [one] { $count } comentário
   *[other] { $count } comentários
}
comments-reposts = { $count ->
    [one] { $count } repost
   *[other] { $count } reposts
}
comments-repost = Repostar
comments-unrepost = Remover repost
comments-count-thousands = { $value } mil
comments-count-millions = { $value } mi
comments-write-hint = Escreva um comentário
comments-reply-hint = Escreva uma resposta
comments-replying = Respondendo a { $name }
comments-reply-cancel = Cancelar a resposta
comments-send = Enviar
comments-post-failed = Não foi possível publicar o comentário
comments-age-minutes = { $count ->
    [one] Há um minuto
   *[other] Há { $count } minutos
}
comments-age-hours = { $count ->
    [one] Há uma hora
   *[other] Há { $count } horas
}
comments-age-days = { $count ->
    [one] Há um dia
   *[other] Há { $count } dias
}
comments-age-weeks = { $count ->
    [one] Há uma semana
   *[other] Há { $count } semanas
}
comments-age-months = { $count ->
    [one] Há um mês
   *[other] Há { $count } meses
}
comments-age-years = { $count ->
    [one] Há um ano
   *[other] Há { $count } anos
}

# lyrics
lyrics-title = Letras
lyrics-idle = Toque algo para ver suas letras
lyrics-loading = Procurando letras…
lyrics-missing = Nenhuma letra encontrada, desculpe!
lyrics-instrumental = Esta música é instrumental
lyrics-failed = Não foi possível acessar o serviço de letras
lyrics-follow = Acompanhe a música novamente
lyrics-copy = Copiar letras
lyrics-source = Letras de { $source }
lyrics-source-local = Letras do arquivo local
lyrics-writers = Escrita por { $writers }
lyrics-submitter = Enviada por { $name }
lyrics-instrumental-break = Trecho instrumental
likers-one = Curtida por { $first }
likers-two = Curtida por { $first } e { $second }
likers-more = Curtida por { $first }, { $second } e { $others ->
    [one] mais uma pessoa que você segue
   *[other] mais { $others } pessoas que você segue
}
mini-player-title = Mini player do Sonora
mini-player-new = Abrir mini player
mini-player-main = Mostrar janela principal
output-stream-track = Sonora · { $title } - { $artists }
output-stream-title = Sonora · { $title }
