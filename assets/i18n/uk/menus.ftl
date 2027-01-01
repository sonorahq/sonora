# track menu
menu-new-playlist = Новий плейлист
menu-new-folder = Нова папка
menu-import-playlist = Імпортувати плейлист…
menu-no-playlists = Немає плейлистів
menu-search-playlists = Пошук плейлиста
menu-search-folders = Пошук папки
menu-save-library = Медіатека
menu-add-to-library = До улюбленого
menu-remove-from-library = Прибрати з улюбленого
menu-remove-tracks-from-playlist = { $count ->
    [one] Вилучити { $count } трек з плейлиста
    [few] Вилучити { $count } треки з плейлиста
   *[other] Вилучити { $count } треків з плейлиста
}
menu-remove-tracks-from-history = { $count ->
    [one] Вилучити { $count } трек з історії
    [few] Вилучити { $count } треки з історії
   *[other] Вилучити { $count } треків з історії
}
menu-download = Завантажити
menu-remove-download = Видалити завантаження
menu-downloading = Завантажується. Натисніть, щоб зупинити
menu-start-radio = Запустити радіо
menu-go-to-album = Перейти до альбому
menu-go-to-artist = Перейти до виконавця
menu-go-to-folder = Перейти до папки
menu-move-to-folder = Перемістити в папку
menu-folder-top = Без папки
menu-view-details = Докладніше
menu-copy-link = Копіювати посилання
menu-select-all = Вибрати все
menu-remove-from-queue = Вилучити з черги
menu-export-playlist = Експортувати плейлист…
menu-add-playlist-to-library = Додати до медіатеки
menu-remove-playlist-from-library = Вилучити з медіатеки
menu-make-playlist-public = Зробити публічним
menu-make-playlist-private = Зробити приватним
menu-play-artist = Відтворити виконавця

# playlist editor
menu-copy-link-none = Тут немає посилання, яким можна поділитися
menu-copy-link-local = Локальні виконавці й плейлисти не мають посилань
menu-play-next = { $count ->
    [1] Відтворити наступним
    [one] Відтворити { $count } трек наступним
    [few] Відтворити { $count } треки наступними
   *[other] Відтворити { $count } треків наступними
}
menu-add-to-queue = { $count ->
    [1] Додати до черги
    [one] Додати { $count } трек до черги
    [few] Додати { $count } треки до черги
   *[other] Додати { $count } треків до черги
}
menu-play-last = { $count ->
    [1] Відтворити наприкінці
    [one] Відтворити { $count } трек наприкінці
    [few] Відтворити { $count } треки наприкінці
   *[other] Відтворити { $count } треків наприкінці
}
menu-delete-track-files = { $count ->
    [1] Видалити файл треку
   *[other] Видалити файли треків: { $count }
}
menu-add-to-playlist = { $count ->
    [1] Додати до плейлиста
    [one] Додати { $count } трек до плейлиста
    [few] Додати { $count } треки до плейлиста
    [many] Додати { $count } треків до плейлиста
   *[other] Додати { $count } треку до плейлиста
}

# smart rules
smart-rules-create-title = Новий розумний плейлист
smart-rules-edit-title = Розумні правила
smart-rules-loading = Читаємо правила із сервера…
smart-rules-saving = Збереження…
smart-rules-failed-title = Не вдалося прочитати правила
smart-rules-match-all = Усі
smart-rules-match-any = Будь-яке
smart-rules-match-toggle = Виконувати всі ці правила або будь-яке з них
smart-rules-of-following = з наступних правил
smart-rules-add-condition = Додати умову
smart-rules-add-group = Додати групу
smart-rules-remove-group = Вилучити цю групу
smart-rules-remove-condition = Вилучити це правило
smart-rules-empty-group = Тут ще немає правил
smart-rules-field = Поле
smart-rules-operator = Оператор
smart-rules-value-placeholder = Значення
smart-rules-range-and = і
smart-rules-true = Так
smart-rules-false = Ні
smart-rules-unknown-note = Збережено так, як надіслав сервер
smart-rules-synced-title = Цей плейлист синхронізується з файлу
smart-rules-synced-message = Наступне сканування може перезаписати зміни, зроблені тут.
smart-rules-sort-label = Сортування
smart-rules-sort-placeholder = title, dateloved, random…
smart-rules-order-none = Без напрямку
smart-rules-order-asc = За зростанням
smart-rules-order-desc = За спаданням
smart-rules-order-toggle = Напрямок сортування
smart-rules-limit-label = Ліміт
smart-rules-limit-placeholder = Усі збіги
smart-rules-problem-empty-group = У групі немає правил
smart-rules-problem-missing-field = В умові не вказано поле
smart-rules-problem-range = Для діапазону потрібні нижня й верхня межі
smart-rules-problem-days = Для кількості днів потрібне число
smart-rules-problem-playlist = Для правила плейлиста потрібен плейлист
smart-rules-problem-truth = Правилу потрібне значення «так» або «ні»
smart-rules-problem-compared = Значення не підходить для правила
smart-rules-problem-boolean = Логічному полю потрібне значення «так» або «ні»
smart-rules-problem-bad-order = Порядок може бути лише asc або desc

# playlist editor
playlist-name-placeholder = Назва плейлиста
playlist-create-title = Створити плейлист
playlist-create-shelf = Зберегти в
playlist-edit-title = Редагувати плейлист
playlist-cover-choose = Вибрати зображення
playlist-cover-remove = Прибрати обкладинку
playlist-cover-unopenable = Sonora не може відкрити цей файл
playlist-cover-too-large = Зображення більше за 40 МБ
playlist-cover-not-a-picture = Це не зображення JPEG, PNG чи WebP

# cover viewer
playlist-delete-title = Видалити плейлист
folder-name-placeholder = Назва папки
folder-create-title = Створити папку
folder-rename-title = Перейменувати папку
folder-delete-title = Видалити папку
folder-delete-confirm = Видалити «{ $name }»? Плейлисти з неї залишаться в медіатеці.
playlist-again-title = Додати ще раз?
playlist-again-confirm = Цей трек уже є в «{ $name }». Додати копію?
playlist-again-add = Додати ще раз

# confirm

# cover viewer
cover-view = Переглянути обкладинку
cover-zoom-in = Збільшити
cover-zoom-out = Зменшити
cover-zoom-fit = За розміром вікна

# confirm
confirm-delete-track-files-title = Видалити файли треків?
confirm-delete-track-files = { $count ->
    [one] { $count } файл буде остаточно видалено з диска. Цю дію неможливо скасувати.
    [few] { $count } файли буде остаточно видалено з диска. Цю дію неможливо скасувати.
    [many] { $count } файлів буде остаточно видалено з диска. Цю дію неможливо скасувати.
   *[other] { $count } файлу буде остаточно видалено з диска. Цю дію неможливо скасувати.
    }
confirm-uninstall-widevine-title = Видалити модуль Widevine?
confirm-uninstall-widevine = Sonora видалить копію, завантажену від Google. Треки Apple Music перестануть грати, доки модуль не буде завантажено знову.
confirm-remove-soloist-title = Видалити Soloist?
confirm-remove-soloist = Sonora видалить програму Soloist, ваш API-ключ і її вхід в акаунт. Spotify повернеться до вбудованого плеєра.
confirm-remove-downloads-title = Видалити всі завантаження?
confirm-remove-downloads = Усі завантажені треки з усіх сервісів буде видалено з цього комп'ютера. Вони знову гратимуть із мережі, доки ви не завантажите їх ще раз.
confirm-remove-friend-title = Видалити { $name } з друзів?
confirm-remove-friend = Ви й { $name } більше не бачитимете одне одного серед друзів. Публічний профіль і далі видно всім. Щоб знову стати друзями, доведеться надіслати новий запит.
confirm-delete-named = Видалити «{ $name }»? Цю дію неможливо скасувати.
confirm-open-website-title = Відкрити сайт?
confirm-open-website = Посилання { $url } відкриється в браузері.
confirm-continue = Продовжити
