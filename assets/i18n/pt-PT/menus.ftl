# track menu
menu-new-playlist = Nova playlist
menu-import-playlist = Importar playlist…
menu-no-playlists = Nenhuma playlist
menu-search-playlists = Pesquisar playlist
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
menu-download = Transferir
menu-remove-download = Remover transferência
menu-downloading = A transferir. Clique para parar
menu-start-radio = Iniciar rádio
menu-go-to-album = Ir para o álbum
menu-go-to-artist = Ir para o artista
menu-go-to-playlist = Ir para a playlist
menu-view-details = Ver detalhes
menu-copy-link = Copiar ligação
menu-select-all = Selecionar tudo
menu-remove-from-queue = Remover da fila
menu-export-playlist = Exportar playlist…
menu-add-playlist-to-library = Adicionar à Biblioteca
menu-remove-playlist-from-library = Remover da Biblioteca
menu-make-playlist-public = Tornar pública
menu-make-playlist-private = Tornar privada
menu-play-artist = Tocar artista

# playlist editor
menu-copy-link-none = Isto não tem ligação para partilhar
menu-copy-link-local = Artistas e playlists locais não têm ligação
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
    [1] Eliminar ficheiro da faixa
   *[other] Eliminar { $count } ficheiros de faixa
}
menu-add-to-playlist = { $count ->
    [1] Adicionar à playlist
    [one] Adicionar { $count } faixa à playlist
   *[other] Adicionar { $count } faixas à playlist
}

# smart rules
smart-rules-create-title = Nova playlist inteligente
smart-rules-edit-title = Regras inteligentes
smart-rules-loading = A ler as regras do servidor…
smart-rules-saving = A guardar…
smart-rules-failed-title = Não foi possível ler as regras
smart-rules-match-all = Cumprir cada uma
smart-rules-match-any = Cumprir qualquer uma
smart-rules-match-toggle = Cumprir todas estas regras ou qualquer uma delas
smart-rules-of-following = das seguintes regras
smart-rules-add-condition = Adicionar condição
smart-rules-add-group = Adicionar grupo
smart-rules-remove-group = Remover este grupo
smart-rules-remove-condition = Remover esta regra
smart-rules-empty-group = Ainda não há regras aqui
smart-rules-field = Campo
smart-rules-operator = Operador
smart-rules-value-placeholder = Valor
smart-rules-range-and = e
smart-rules-true = Sim
smart-rules-false = Não
smart-rules-unknown-note = Mantida tal como o servidor a enviou
smart-rules-synced-title = Esta playlist é sincronizada a partir de um ficheiro
smart-rules-synced-message = A próxima análise pode substituir uma alteração feita aqui.
smart-rules-sort-label = Ordenar por
smart-rules-sort-placeholder = title, dateloved, random…
smart-rules-order-none = Sem direção
smart-rules-order-asc = Crescente
smart-rules-order-desc = Decrescente
smart-rules-order-toggle = Direção da ordenação
smart-rules-limit-label = Limite
smart-rules-limit-placeholder = Todos os resultados
smart-rules-problem-empty-group = O grupo não tem regras
smart-rules-problem-missing-field = A condição não indica nenhum campo
smart-rules-problem-range = Um intervalo precisa de um limite inferior e de um superior
smart-rules-problem-days = Uma contagem de dias precisa de um número
smart-rules-problem-playlist = Uma regra de playlist precisa de uma playlist
smart-rules-problem-truth = A regra precisa de um valor verdadeiro ou falso
smart-rules-problem-compared = O valor não se adequa à regra
smart-rules-problem-boolean = Um campo booleano precisa de um valor verdadeiro ou falso
smart-rules-problem-bad-order = A ordem é asc ou desc

# playlist editor
playlist-name-placeholder = Nome da playlist
playlist-create-title = Criar playlist
playlist-create-shelf = Guardar em
playlist-edit-title = Editar playlist
playlist-cover-choose = Escolher imagem
playlist-cover-remove = Remover capa
playlist-cover-unopenable = O Sonora não consegue abrir este ficheiro
playlist-cover-too-large = Esta imagem tem mais de 40 MB
playlist-cover-not-a-picture = Este ficheiro não é uma imagem JPEG, PNG ou WebP

# cover viewer
playlist-delete-title = Eliminar playlist
playlist-again-title = Adicionar novamente?
playlist-again-confirm = Esta faixa já está em "{ $name }". Adicionar outra cópia?
playlist-again-add = Adicionar novamente

# confirm

# cover viewer
cover-view = Ver capa
cover-zoom-in = Ampliar
cover-zoom-out = Reduzir
cover-zoom-fit = Ajustar à janela

# confirm
confirm-delete-track-files-title = Eliminar ficheiros das faixas?
confirm-delete-track-files = { $count ->
    [one] O ficheiro será eliminado permanentemente do disco. Isto não pode ser anulado.
   *[other] Os { $count } ficheiros serão eliminados permanentemente do disco. Isto não pode ser anulado.
    }
confirm-uninstall-widevine-title = Desinstalar o módulo Widevine?
confirm-uninstall-widevine = O Sonora elimina a cópia que transferiu do Google. As faixas do Apple Music deixam de tocar até que ele seja transferido novamente.
confirm-remove-soloist-title = Remover o Soloist?
confirm-remove-soloist = O Sonora elimina o programa Soloist, a sua chave de API e o respetivo início de sessão. O Spotify volta ao leitor integrado.
confirm-remove-downloads-title = Remover todas as transferências?
confirm-remove-downloads = Todas as músicas que transferiu são eliminadas deste computador, de todos os serviços. Voltam a ser transmitidas até as transferir de novo.
confirm-delete-named = Eliminar "{ $name }"? Isto não pode ser anulado.
confirm-open-website-title = Abrir um site?
confirm-open-website = { $url } vai abrir no seu navegador.
confirm-continue = Continuar
