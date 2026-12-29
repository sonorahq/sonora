# track menu
menu-new-playlist = Nova playlist
menu-new-playlist-more = Mais opções para criar
menu-new-folder = Nova pasta
menu-import-playlist = Importar playlist…
menu-playlist-from-folder = Playlist a partir de uma pasta…
menu-no-playlists = Nenhuma playlist
menu-search-playlists = Pesquisar playlist
menu-search-folders = Pesquisar pasta
menu-save-library = Biblioteca
menu-add-to-library = Adicionar às Favoritas
menu-remove-from-library = Remover das Favoritas
menu-remove-tracks-from-playlist = { $count ->
    [one] Remover { $count } faixa da playlist
   *[other] Remover { $count } faixas da playlist
}
menu-remove-tracks-from-history = { $count ->
    [one] Remover { $count } faixa do histórico
   *[other] Remover { $count } faixas do histórico
}
menu-download = Baixar
menu-remove-download = Remover download
menu-downloading = Baixando. Clique para parar
menu-start-radio = Iniciar rádio
menu-repost = Repostar
menu-unrepost = Remover repost
menu-go-to-album = Ir para o álbum
menu-go-to-artist = Ir para o artista
menu-go-to-folder = Ir para a pasta
menu-move-to-folder = Mover para a pasta
menu-folder-top = Sem pasta
menu-view-details = Ver detalhes
menu-copy-link = Copiar link
menu-copy-link-universal = Sonora
menu-copy-link-universal-hint = Abre em qualquer serviço pelo sono.rs
menu-copy-local-path = Caminho local
menu-select-all = Selecionar tudo
menu-remove-from-queue = Remover da fila
menu-export-playlist = Exportar playlist…
menu-add-playlist-to-library = Adicionar à Biblioteca
menu-remove-playlist-from-library = Remover da Biblioteca
menu-make-playlist-public = Tornar pública
menu-make-playlist-private = Tornar privada
menu-play-artist = Tocar artista
menu-play-album = Tocar álbum
menu-play-playlist = Tocar playlist
menu-play-station = Tocar estação

# playlist editor
menu-copy-link-none = Isto não tem link para compartilhar
menu-copy-link-local = Artistas e playlists locais não têm link
menu-play-next = { $count ->
    [1] Tocar a seguir
    [one] Tocar { $count } faixa a seguir
   *[other] Tocar { $count } faixas a seguir
}
menu-add-to-queue = { $count ->
    [1] Adicionar à fila
    [one] Adicionar { $count } faixa à fila
   *[other] Adicionar { $count } faixas à fila
}
menu-play-last = { $count ->
    [1] Tocar por último
    [one] Tocar { $count } faixa por último
   *[other] Tocar { $count } faixas por último
}
menu-delete-track-files = { $count ->
    [1] Excluir arquivo da faixa
   *[other] Excluir { $count } arquivos de faixa
}
menu-add-to-playlist = { $count ->
    [1] Adicionar à playlist
    [one] Adicionar { $count } faixa à playlist
   *[other] Adicionar { $count } faixas à playlist
}

# smart rules
smart-rules-create-title = Nova playlist inteligente
smart-rules-edit-title = Regras inteligentes
smart-rules-loading = Carregando as regras do servidor…
smart-rules-saving = Salvando…
smart-rules-failed-title = Não foi possível carregar as regras
smart-rules-match-all = Atender a cada uma
smart-rules-match-any = Atender a qualquer uma
smart-rules-match-toggle = Atender a todas as regras ou a qualquer uma delas
smart-rules-of-following = das regras a seguir
smart-rules-add-condition = Adicionar condição
smart-rules-add-group = Adicionar grupo
smart-rules-remove-group = Remover este grupo
smart-rules-remove-condition = Remover esta regra
smart-rules-empty-group = Nenhuma regra neste grupo ainda
smart-rules-field = Campo
smart-rules-custom-field = Campo personalizado
smart-rules-custom-field-pick = Campo personalizado…
smart-rules-custom-field-placeholder = Nome da tag
smart-rules-operator = Operador
smart-rules-value-placeholder = Valor
smart-rules-range-and = e
smart-rules-true = Sim
smart-rules-false = Não
smart-rules-unknown-note = Mantida como foi enviada pelo servidor
smart-rules-synced-title = Esta playlist é sincronizada a partir de um arquivo
smart-rules-synced-message = A próxima varredura pode sobrescrever as alterações feitas aqui.
smart-rules-sort-label = Ordenar por
smart-rules-sort-placeholder = title, dateloved, random…
smart-rules-order-none = Sem ordem definida
smart-rules-order-asc = Crescente
smart-rules-order-desc = Decrescente
smart-rules-order-toggle = Sentido da ordenação
smart-rules-limit-label = Limite
smart-rules-limit-placeholder = Todos os resultados
smart-rules-problem-empty-group = O grupo não contém regras
smart-rules-problem-missing-field = A condição não especifica um campo
smart-rules-problem-range = Um intervalo precisa de um limite inferior e um superior
smart-rules-problem-days = A quantidade de dias deve ser um número
smart-rules-problem-playlist = Uma regra de playlist precisa de uma playlist
smart-rules-problem-truth = A regra precisa de um valor verdadeiro ou falso
smart-rules-problem-compared = O valor não é válido para esta regra
smart-rules-problem-boolean = Um campo booleano precisa de um valor verdadeiro ou falso
smart-rules-problem-bad-order = A ordem deve ser asc ou desc

# playlist editor
playlist-name-placeholder = Nome da playlist
playlist-create-title = Criar playlist
playlist-create-shelf = Salvar em
playlist-edit-title = Editar playlist
playlist-cover-choose = Escolher imagem
playlist-cover-remove = Remover capa
playlist-cover-unopenable = O Sonora não consegue abrir este arquivo
playlist-cover-too-large = Esta imagem tem mais de 40 MB
playlist-cover-not-a-picture = Este arquivo não é uma imagem JPEG, PNG ou WebP

# cover viewer
playlist-delete-title = Excluir playlist
folder-name-placeholder = Nome da pasta
folder-create-title = Criar pasta
folder-rename-title = Renomear pasta
folder-delete-title = Excluir pasta
folder-delete-confirm = Excluir “{ $name }”? As playlists dentro dela continuam na sua biblioteca.
playlist-again-title = Adicionar novamente?
playlist-again-confirm = Esta faixa já está em "{ $name }". Adicionar outra cópia?
playlist-again-add = Adicionar novamente
station-create = Nova estação
station-create-title = Nova estação de rádio
station-edit-title = Editar estação de rádio
station-delete-title = Remover estação de rádio
station-name = Nome
station-name-placeholder = Nome da estação
station-name-missing = Dê um nome à estação
station-address = Endereço da transmissão
station-address-placeholder = https://example.com/stream.mp3
station-address-wrong = Digite um endereço que comece com http:// ou https://
station-homepage = Site
station-homepage-placeholder = Opcional
station-cover = Logo
station-cover-placeholder = Endereço da imagem, opcional
station-cover-choose = Escolher imagem
station-play = Tocar
station-website = Abrir site
station-copy-address = Copiar endereço da transmissão
station-edit = Editar
station-remove = Remover
stations-import = Importar estações
stations-export = Exportar estações
menu-import-stations = Importar estações…
menu-export-stations = Exportar estações…

# confirm

# cover viewer
cover-view = Ver capa
cover-zoom-in = Ampliar
cover-zoom-out = Reduzir
cover-zoom-fit = Ajustar à janela
cover-copy-address = Copiar endereço da imagem

# confirm
confirm-delete-track-files-title = Excluir arquivos das faixas?
confirm-delete-track-files = { $count ->
    [one] O arquivo será excluído do disco permanentemente. Isto não pode ser desfeito.
   *[other] Os { $count } arquivos serão excluídos do disco permanentemente. Isto não pode ser desfeito.
    }
confirm-uninstall-widevine-title = Desinstalar o módulo Widevine?
confirm-uninstall-widevine = O Sonora exclui a cópia que baixou do Google. As faixas do Apple Music param de tocar até que ele seja baixado novamente.
confirm-remove-soloist-title = Remover o Soloist?
confirm-remove-soloist = O Sonora exclui o programa Soloist, sua chave de API e os dados de login dele. O Spotify volta a usar o reprodutor integrado.
confirm-remove-downloads-title = Remover todos os downloads?
confirm-remove-downloads = Todas as músicas que você baixou são excluídas deste computador, de todos os serviços. Elas voltam a ser transmitidas até você baixá-las de novo.
confirm-delete-named = Excluir "{ $name }"? Isto não pode ser desfeito.
confirm-delete-comment-title = Excluir este comentário?
confirm-delete-comment = Ele some da música para todo mundo, e isto não pode ser desfeito.
confirm-open-website-title = Abrir um site?
confirm-open-website = { $url } será aberto no seu navegador.
confirm-continue = Continuar
