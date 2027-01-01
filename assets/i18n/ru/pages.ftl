members-title = Участники
members-empty = Начните сессию или присоединитесь к ней, чтобы увидеть, кто слушает вместе с вами
members-picked = Добавил(а) трек, который сейчас играет
members-listens-on = { $name }, слушает в { $service }

# login
login-authorizing = Ожидаем авторизацию в браузере…
login-browser-confirmed = Вход выполнен. Можно вернуться в Sonora.
login-failed-title = Не удалось войти
login-window-title = Вход в { $provider }
login-problem-region = Spotify не открывает сессию из страны, где вы находитесь. Войдите из домашней страны или смените страну в аккаунте Spotify.
login-problem-credentials = Сохранённая сессия этого сервиса больше недействительна. Войдите заново, чтобы продолжить.
login-problem-password = Сервер не принял это имя пользователя и пароль. Проверьте их и попробуйте снова.
login-problem-network = Sonora не смогла связаться с музыкальным сервисом. Проверьте интернет-соединение и попробуйте снова.
login-problem-blocked = Музыкальный сервис отклоняет подключения из вашей сети. Если вы пользуетесь VPN, попробуйте другой сервер или выключите его.
login-problem-cancelled = Вход не подтвердили в браузере, или время ожидания истекло. Начните заново, чтобы завершить вход.
login-problem-refused = Spotify отклонил вход. Подождите немного и попробуйте снова.
login-problem-premium = Sonora играет музыку через Spotify Premium, а у этого аккаунта его нет. Войдите в аккаунт с Premium, чтобы продолжить.
login-problem-subscription = На этом Apple ID нет активной подписки.
login-subscription-check = Проверить Apple Music
login-sign-in = Войти через { $provider }
login-connect-cookies = Вставить cookie вручную
login-cookie-open = Открыть { $provider }
login-cookie-submit = Продолжить
login-cookie-hint = Вставьте сюда заголовок запроса Cookie
login-cookie-step-1 = Откройте music.youtube.com и убедитесь, что вы вошли в аккаунт. Лучше всего работает окно в режиме инкогнито.
login-cookie-step-2 = Нажмите F12, откройте вкладку «Сеть» и перезагрузите страницу.
login-cookie-step-3 = Выберите любой запрос с именем «browse» или «next».
login-cookie-step-4 = На вкладке «Заголовки» найдите Cookie в заголовках запроса, щёлкните правой кнопкой и скопируйте значение.
login-cookie-step-note = Вставьте значение целиком: панели «Куки» недостаточно, потому что значение должно содержать SAPISID и __Secure-3PAPISID.
login-cookie-header-title = Вставьте cookie { $provider }, чтобы завершить вход
login-cookie-apple-step-3 = Выберите любой запрос к { $site }.
login-cookie-apple-note = Вставьте значение целиком: оно должно содержать { $cookie }.
login-cookie-named-title = Вставьте cookie { $provider }, чтобы завершить вход
login-cookie-named-hint = Вставьте сюда значение cookie
login-cookie-named-step-1 = Откройте { $site } и убедитесь, что вы вошли в аккаунт.
login-cookie-named-step-2 = Нажмите F12 и откройте вкладку Хранилище в Firefox или Application в Chrome.
login-cookie-named-step-3 = Раскройте Cookies, выберите { $site } и найдите cookie с именем { $cookie }.
login-cookie-named-step-4 = Дважды щёлкните по его значению и скопируйте его.
login-cookie-named-note = Достаточно одного значения { $cookie }. Целый заголовок Cookie из вкладки Сеть тоже подойдёт.
login-guest-title = Гостевой режим
login-guest-use = Открыть гостевой режим
login-usage-consent = Помогите нам оценить, сколько людей пользуется Sonora.
login-device-code = Введите этот код на { $url }
login-server-title = Подключитесь к своему серверу Subsonic
login-server-detail = Navidrome, Gonic или любой сервер OpenSubsonic.
login-server-hint = https://music.example.com
login-jellyfin-title = Подключитесь к Jellyfin
login-jellyfin-detail = Войдите в свой аккаунт Jellyfin.
login-quick-connect = Войти через Quick Connect
login-username-hint = Имя пользователя
login-password-hint = Пароль
login-server-submit = Войти
login-account-title = Выберите аккаунт
login-account-detail = В этой сессии выполнен вход в несколько аккаунтов Google. Выберите тот, который должна использовать Sonora.
login-profile-title = Выберите профиль
login-profile-detail = В этом аккаунте несколько профилей. Выберите тот, который должна использовать Sonora.
login-server-pick-title = Выберите сервер
login-server-pick-detail = Этому аккаунту Plex доступно несколько серверов. Выберите тот, с которого будет играть Sonora.
login-library-title = Выберите музыкальную библиотеку
login-library-detail = На этом сервере несколько музыкальных библиотек. Выберите ту, которую будет показывать Sonora.
login-choose-title = Вход в { $provider }
login-choose-detail = Выберите способ входа в { $provider }.
login-offline-title = Офлайн
login-offline-use = Продолжить офлайн

# album and playlist pages

# playlist folder page
folder-empty = Эта папка пуста
folder-missing = Этой папки больше нет в вашей медиатеке

# artist page
artist-eyebrow = Исполнитель
artist-monthly-listeners = { $count ->
    [one] { $value } слушатель в месяц
    [few] { $value } слушателя в месяц
   *[other] { $value } слушателей в месяц
}
artist-followers = { $count ->
    [one] { $value } подписчик
    [few] { $value } подписчика
    [many] { $value } подписчиков
   *[other] { $value } подписчика
}
artist-popular = Популярное
artist-popular-empty = Пока нечего слушать у этого исполнителя
artist-favorite-songs = Ваши любимые треки
artist-favorite-songs-count = { $count ->
    [one] { $count } трек в избранном
    [few] { $count } трека в избранном
    [many] { $count } треков в избранном
   *[other] { $count } трека в избранном
}
artist-releases = Релизы
artist-filter-all = Все
artist-filter-singles = Синглы
artist-filter-eps = EP
artist-appears-on = Появляется в
album-also-like = Вам также может понравиться
album-label = ℗ { $label }

# user profile page
user-eyebrow = Профиль
user-followers = { $count ->
    [one] { $value } подписчик
    [few] { $value } подписчика
   *[other] { $value } подписчиков
}
user-following = { $count ->
    [one] { $value } подписка
    [few] { $value } подписки
   *[other] { $value } подписок
}

# home page
home-quick-picks = Быстрый выбор
home-quick-picks-empty = Добавьте несколько треков, и они появятся здесь
home-recently-added = Недавно добавленные
home-newest-releases = Новые релизы
home-recently-played = Недавно прослушанные
home-most-played = Чаще всего слушаете
home-favorite-albums = Избранные альбомы
home-artists = Исполнители
home-collection-albums = Альбомы из вашей коллекции

# powerbar (quick search)
powerbar-title = Быстрый поиск
powerbar-open = Открыть
powerbar-song = Перейти к треку

# search page
search-placeholder = Что хотите послушать?
search-browse = Обзор
search-submit = Найти
search-open-link = Открыть ссылку в Sonora
search-recent = Недавние запросы
search-forget = Удалить из истории
genre-empty = Здесь пока пусто
search-best-match = Лучшее совпадение
search-no-matches = Ничего не найдено
search-results = Результаты
search-artists = Исполнители
search-tag = { $kind } ·
search-saved =
    { $count ->
        [one] { $count } трек в медиатеке
        [few] { $count } трека в медиатеке
       *[other] { $count } треков в медиатеке
    }

# song page
song-eyebrow = Трек
song-view-album = Открыть альбом
song-album-artist = Исполнитель альбома
song-description = Описание
song-position = Позиция
song-label = Лейбл
song-credits = Авторы
song-performed-by = Исполнение
song-tempo = Темп
song-language = Язык
song-explicit = Ненормативная лексика
song-local = Локальный файл
artist-about = Об исполнителе
artist-about-fallback = Послушайте популярные треки и релизы исполнителя.
artist-about-open = Перейти к исполнителю
song-copyright = © { $notice }
track-row-name = { $title } — { $artists }

# tags
tags-edit-title = Изменение тегов
tags-sheet-song = Трек
tags-sheet-album = Альбом
tags-sheet-details = Детали
tags-title = Название
tags-artist = Исполнитель
tags-artists = Исполнители
tags-add-artist = Добавить исполнителя
tags-remove-artist = Удалить этого исполнителя
tags-track = Номер трека
tags-track-total = Треков в релизе
tags-disc = Номер диска
tags-disc-total = Дисков в релизе
tags-album = Альбом
tags-album-artist = Исполнитель альбома
tags-year = Год
tags-genre = Жанр
tags-composer = Композитор
tags-publisher = Издатель
tags-isrc = ISRC
tags-comment = Комментарий
tags-keep-dates = Сохранить дату файла

# onboarding
onboarding-service-title = Выберите музыкальный сервис
onboarding-service-detail = Другие сервисы можно добавить позже в настройках.
onboarding-account-title = Войдите в аккаунт Sonora
onboarding-account-detail = Одна история прослушиваний для всех сервисов и устройств.
onboarding-account-friends = Смотрите, что слушают друзья
onboarding-account-devices = Управляйте Sonora на других устройствах
onboarding-account-profile = Получите профиль на sono.rs
onboarding-account-in = Вы вошли как { $name }
onboarding-bar-title = Выберите панель плеера
onboarding-bar-detail = Её можно изменить позже в настройках.
onboarding-panels-title = Настройте панели
onboarding-panels-detail = Добавляйте, убирайте и двигайте кнопки в любой панели.
onboarding-panels-step-1 = Нажмите правой кнопкой на заголовок окна
onboarding-panels-step-2 = Выберите «{ panels-customize }»
onboarding-panels-step-3 = Перетащите кнопки на нужные места
onboarding-panels-try = Попробовать
onboarding-sessions-title = Слушайте вместе в сессии
onboarding-sessions-detail = Все слышат одну и ту же песню, каждый в своём сервисе.
onboarding-sessions-step-1 = Нажмите «{ player-devices }» на панели плеера
onboarding-sessions-step-2 = Начните сессию
onboarding-sessions-step-3 = Отправьте код друзьям
onboarding-more-title = Другие функции
onboarding-more-detail = Их можно открыть в любой момент.
onboarding-search-title = Быстрый поиск
onboarding-search-detail = Нажмите { $keys }, чтобы найти песню, страницу или настройку.
onboarding-mini-title = Мини-плеер
onboarding-mini-detail = Маленький плеер поверх других окон.
onboarding-themes-title = Темы
onboarding-themes-detail = Меняйте цвета, скругления и значки в настройках.
onboarding-back = Назад
onboarding-next = Далее
onboarding-skip = Пропустить
onboarding-skip-guide = Пропустить обзор
onboarding-finish = Начать слушать
onboarding-step = Шаг { $step } из { $total }
onboarding-picture-friends = Друзья и песни, которые они слушают
onboarding-picture-bar = Sonora с выбранной панелью плеера
onboarding-picture-panels = Курсор переносит поиск в заголовок окна, а другие кнопки на новые места
onboarding-picture-session = Курсор открывает «{ player-devices }» на панели плеера, начинает сессию и копирует код. Входят трое друзей
