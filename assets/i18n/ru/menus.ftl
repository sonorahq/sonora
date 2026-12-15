# track menu
menu-new-playlist = Новый плейлист
menu-new-folder = Новая папка
menu-import-playlist = Импорт плейлиста…
menu-playlist-from-folder = Плейлист из папки…
menu-no-playlists = Нет плейлистов
menu-search-playlists = Поиск плейлиста
menu-search-folders = Поиск папки
menu-save-library = Медиатека
menu-add-to-library = В избранное
menu-remove-from-library = Убрать из избранного
menu-remove-tracks-from-playlist = { $count ->
    [one] Удалить { $count } трек из плейлиста
    [few] Удалить { $count } трека из плейлиста
   *[other] Удалить { $count } треков из плейлиста
}
menu-remove-tracks-from-history = { $count ->
    [one] Удалить { $count } трек из истории
    [few] Удалить { $count } трека из истории
   *[other] Удалить { $count } треков из истории
}
menu-download = Скачать
menu-remove-download = Удалить загрузку
menu-downloading = Скачивается. Щёлкните для остановки
menu-start-radio = Запустить радио
menu-go-to-album = Перейти к альбому
menu-go-to-artist = Перейти к исполнителю
menu-go-to-folder = Перейти к папке
menu-move-to-folder = Переместить в папку
menu-folder-top = Без папки
menu-view-details = Подробнее
menu-copy-link = Копировать ссылку
menu-copy-link-universal = Универсальная ссылка
menu-copy-link-universal-detail = Откроется в любом сервисе через sono.rs
menu-copy-link-provider = Ссылка на { $provider }
menu-copy-link-provider-detail = Откроется только в { $provider }
menu-select-all = Выделить всё
menu-remove-from-queue = Убрать из очереди
menu-export-playlist = Экспортировать плейлист…
menu-add-playlist-to-library = Добавить в медиатеку
menu-remove-playlist-from-library = Удалить из медиатеки
menu-make-playlist-public = Сделать публичным
menu-make-playlist-private = Сделать приватным
menu-play-artist = Играть исполнителя

# playlist editor
menu-copy-link-none = Здесь нет ссылки, которой можно поделиться
menu-copy-link-local = У локальных исполнителей и плейлистов нет ссылок
menu-play-next = { $count ->
    [1] Играть следующим
    [one] Играть { $count } трек следующим
    [few] Играть { $count } трека следующими
   *[other] Играть { $count } треков следующими
}
menu-add-to-queue = { $count ->
    [1] Добавить в очередь
    [one] Добавить { $count } трек в очередь
    [few] Добавить { $count } трека в очередь
   *[other] Добавить { $count } треков в очередь
}
menu-play-last = { $count ->
    [1] Играть в конце
    [one] Играть { $count } трек в конце
    [few] Играть { $count } трека в конце
   *[other] Играть { $count } треков в конце
}
menu-delete-track-files = { $count ->
    [1] Удалить файл трека
   *[other] Удалить файлы треков ({ $count })
}
menu-add-to-playlist = { $count ->
    [1] Добавить в плейлист
    [one] Добавить { $count } трек в плейлист
    [few] Добавить { $count } трека в плейлист
   *[other] Добавить { $count } треков в плейлист
}

# smart rules
smart-rules-create-title = Новый умный плейлист
smart-rules-edit-title = Умные правила
smart-rules-loading = Читаем правила с сервера…
smart-rules-saving = Сохранение…
smart-rules-failed-title = Не удалось прочитать правила
smart-rules-match-all = Все
smart-rules-match-any = Любое
smart-rules-match-toggle = Выполнять все эти правила или любое из них
smart-rules-of-following = из следующих правил
smart-rules-add-condition = Добавить условие
smart-rules-add-group = Добавить группу
smart-rules-remove-group = Удалить эту группу
smart-rules-remove-condition = Удалить это правило
smart-rules-empty-group = Здесь пока нет правил
smart-rules-field = Поле
smart-rules-operator = Оператор
smart-rules-value-placeholder = Значение
smart-rules-range-and = и
smart-rules-true = Да
smart-rules-false = Нет
smart-rules-unknown-note = Сохранено так, как прислал сервер
smart-rules-synced-title = Этот плейлист синхронизируется из файла
smart-rules-synced-message = Следующее сканирование может перезаписать изменения, сделанные здесь.
smart-rules-sort-label = Сортировка
smart-rules-sort-placeholder = title, dateloved, random…
smart-rules-order-none = Без направления
smart-rules-order-asc = По возрастанию
smart-rules-order-desc = По убыванию
smart-rules-order-toggle = Направление сортировки
smart-rules-limit-label = Лимит
smart-rules-limit-placeholder = Все совпадения
smart-rules-problem-empty-group = В группе нет правил
smart-rules-problem-missing-field = В условии не указано поле
smart-rules-problem-range = Для диапазона нужны нижняя и верхняя границы
smart-rules-problem-days = Для числа дней нужно число
smart-rules-problem-playlist = Для правила плейлиста нужен плейлист
smart-rules-problem-truth = Правилу нужно значение «да» или «нет»
smart-rules-problem-compared = Значение не подходит для правила
smart-rules-problem-boolean = Логическому полю нужно значение «да» или «нет»
smart-rules-problem-bad-order = Порядок может быть только asc или desc

# playlist editor
playlist-name-placeholder = Название плейлиста
playlist-create-title = Создать плейлист
playlist-create-shelf = Сохранить в
playlist-edit-title = Редактировать плейлист
playlist-cover-choose = Выбрать картинку
playlist-cover-remove = Убрать обложку
playlist-cover-unopenable = Sonora не может открыть этот файл
playlist-cover-too-large = Картинка больше 40 МБ
playlist-cover-not-a-picture = Это не картинка в JPEG, PNG или WebP

# cover viewer
playlist-delete-title = Удалить плейлист
folder-name-placeholder = Название папки
folder-create-title = Создать папку
folder-rename-title = Переименовать папку
folder-delete-title = Удалить папку
folder-delete-confirm = Удалить «{ $name }»? Плейлисты из неё останутся в медиатеке.
playlist-again-title = Добавить ещё раз?
playlist-again-confirm = Этот трек уже есть в «{ $name }». Добавить копию?
playlist-again-add = Добавить ещё раз

# confirm

# cover viewer
cover-view = Посмотреть обложку
cover-zoom-in = Увеличить
cover-zoom-out = Уменьшить
cover-zoom-fit = По размеру окна

# confirm
confirm-delete-track-files-title = Удалить файлы треков?
confirm-delete-track-files = { $count ->
    [one] { $count } файл будет безвозвратно удалён с диска. Это действие нельзя отменить.
    [few] { $count } файла будут безвозвратно удалены с диска. Это действие нельзя отменить.
    [many] { $count } файлов будут безвозвратно удалены с диска. Это действие нельзя отменить.
   *[other] { $count } файла будут безвозвратно удалены с диска. Это действие нельзя отменить.
    }
confirm-uninstall-widevine-title = Удалить модуль Widevine?
confirm-uninstall-widevine = Sonora удалит копию, скачанную у Google. Треки Apple Music перестанут играть, пока модуль не будет скачан снова.
confirm-remove-soloist-title = Удалить Soloist?
confirm-remove-soloist = Sonora удалит программу Soloist, ваш API-ключ и её вход в аккаунт. Spotify вернётся на встроенный плеер.
confirm-remove-downloads-title = Удалить все загрузки?
confirm-remove-downloads = Все скачанные треки из всех сервисов будут удалены с этого компьютера. Они снова будут играть по сети, пока вы не скачаете их заново.
confirm-delete-named = Удалить «{ $name }»? Это действие нельзя отменить.
confirm-open-website-title = Открыть сайт?
confirm-open-website = Ссылка { $url } откроется в браузере.
confirm-continue = Продолжить
