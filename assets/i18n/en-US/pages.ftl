members-title = Members
members-empty = Start or join a Session to see who is listening with you
members-picked = Queued the song playing now
members-listens-on = { $name }, listening on { $service }

# friends
friends-title = Friends
friends-signed-out = Sign in to your Sonora account to see what your friends listen to and invite them to a Session
friends-empty = See what your friends listen to and invite them to a Session.
friends-failed = Could not load your friends
friends-add = Add friend
friends-add-hint = Name or profile link
friends-send = Send request
friends-suggestions = Suggestions
friends-already = You are already friends
friends-unknown = User not found
friends-add-self = This is your own name
friends-add-failed = The request could not be sent. Try again later
friends-own-name = Your name: { $name }
friends-copy-name = Copy your name
friends-listens = { $name } listens to { $song } by { $artist }
friends-invitation = Session invite
friends-invites-you = invites you to a Session
friends-join = Join
friends-not-now = Not now
friends-asks = wants to be your friend
friends-asking = Friend requests
friends-accept = Accept
friends-decline = Decline
friends-asked = Sent requests
friends-take-back = Cancel request
friends-invite = Invite to a Session
friends-invite-menu = Invite friends
friends-invite-send = Invite
friends-invite-person = Invite { $name } to the Session
friends-invited = Invited
friends-invite-nobody = None of your friends use the Sonora app.
friends-page = See full profile
friends-profile = See profile
friends-private = Private profile
friends-page-failed = Could not load the profile
friends-past = Recently played
friends-age-minutes = { $count }m
friends-age-hours = { $count }h
friends-age-days = { $count }d
friends-age-weeks = { $count }w
friends-remove = Unfriend

# login
login-authorizing = Waiting for authorization in your browser…
login-browser-confirmed = Sign-in complete. You can return to Sonora.
login-failed-title = Sign-in failed
login-window-title = Sign in to { $provider }
challenge-window-title = Show { $provider } you are not a robot
login-problem-region = Spotify will not open a session from the country you are in. Sign in from your home country, or change the country on your Spotify account.
login-problem-credentials = Your saved session for this service is no longer valid. Sign in again to continue.
login-problem-password = The server did not accept that username and password. Check them and try again.
login-problem-network = Sonora could not reach the music service. Check your internet connection and try again.
login-problem-blocked = The music service is refusing connections from your network. If you use a VPN, try another server or turn it off.
login-problem-cancelled = The sign-in was not approved in the browser, or ran out of time. Start again to finish.
login-problem-refused = Spotify turned down the sign-in. Wait a moment and try again.
login-problem-premium = Sonora streams through Spotify Premium, and this account does not have it. Sign in with a Premium account to continue.
login-problem-subscription = No active subscription on this Apple ID.
login-subscription-check = Check Apple Music
login-sign-in = Sign in with { $provider }
login-connect-cookies = Paste cookies manually
login-cookie-open = Open { $provider }
login-cookie-submit = Continue
login-cookie-hint = Paste the Cookie request header here
login-cookie-step-1 = Open music.youtube.com in a private Firefox window and sign in. On Windows and macOS, cookies from Chrome or Edge stop working within hours.
login-cookie-step-2 = Press F12, open the Network tab and reload the page.
login-cookie-step-3 = Select any request named "browse" or "next".
login-cookie-step-4 = In Headers, find Cookie under Request Headers, right-click it and copy its value.
login-cookie-step-note = Make sure to paste the whole value, including SAPISID and __Secure-3PAPISID.
login-cookie-header-title = Paste your { $provider } cookies to finish signing in
login-cookie-apple-step-3 = Select any request to { $site }.
login-cookie-apple-note = Make sure to paste the whole value, including { $cookie }.
login-cookie-named-title = Paste your { $provider } cookie to finish signing in
login-cookie-named-hint = Paste the cookie value here
login-cookie-named-step-1 = Open { $site } and make sure you are signed in.
login-cookie-named-step-2 = Press F12 and open the Storage tab in Firefox, or the Application tab in Chrome.
login-cookie-named-step-3 = Expand Cookies, select { $site } and find the cookie named { $cookie }.
login-cookie-named-step-4 = Double-click its value and copy it.
login-cookie-named-note = The { $cookie } value alone is enough. A whole Cookie header copied from the Network tab works too.
login-guest-title = Guest mode
login-guest-use = Use Guest mode
login-usage-consent = Help us estimate how many people use Sonora.
login-device-code = Enter this code at { $url }
login-server-title = Connect to your Subsonic server
login-server-detail = Navidrome, Gonic or any OpenSubsonic server.
login-subsonic-hint = For Navidrome, Gonic and any other OpenSubsonic server.
login-server-hint = https://music.example.com
login-jellyfin-title = Connect to Jellyfin
login-jellyfin-detail = Sign in with your Jellyfin account.
login-quick-connect = Sign in with Quick Connect
login-username-hint = Username
login-password-hint = Password
login-server-submit = Sign in
login-server-edit-title = Edit server
login-password-keep = Leave empty to keep the current password.
login-connection-name = Name
login-connection-name-hint = Home server
login-account-title = Choose an account
login-account-detail = This session is signed in to more than one Google account. Pick the one Sonora should use.
login-profile-title = Choose a profile
login-profile-detail = This account has more than one profile. Pick the one Sonora should use.
login-server-pick-title = Choose a server
login-server-pick-detail = This Plex account can use more than one server. Pick the one Sonora should play from.
login-library-title = Choose a music library
login-library-detail = This server has more than one music library. Pick the one Sonora should show.
login-choose-title = Sign in to { $provider }
login-choose-detail = Choose how to sign in to { $provider }.
login-offline-title = Offline
login-offline-use = Continue offline

# album and playlist pages

# playlist folder page
folder-empty = This folder is empty
folder-missing = This folder is no longer in your library

# artist page
artist-eyebrow = Artist
artist-monthly-listeners = { $count ->
    [one] { $value } monthly listener
   *[other] { $value } monthly listeners
}
artist-followers = { $count ->
    [one] { $value } follower
   *[other] { $value } followers
}
artist-popular = Popular
artist-popular-empty = Nothing to play from this artist yet
artist-favorite-songs = Your favorite songs
artist-favorite-songs-count = { $count ->
    [one] { $count } song in your Favorites
   *[other] { $count } songs in your Favorites
}
artist-releases = Releases
release-countdown-heading = Release countdown
release-countdown-left =
    Out in { $days ->
        [one] { $days } day
       *[other] { $days } days
    }, { $hours ->
        [one] { $hours } hour
       *[other] { $hours } hours
    }, { $minutes ->
        [one] { $minutes } minute
       *[other] { $minutes } minutes
    } and { $seconds ->
        [one] { $seconds } second
       *[other] { $seconds } seconds
    }
release-countdown-days = { $count ->
        [one] Day
       *[other] Days
    }
release-countdown-hours = { $count ->
        [one] Hour
       *[other] Hours
    }
release-countdown-minutes = { $count ->
        [one] Minute
       *[other] Minutes
    }
release-countdown-seconds = { $count ->
        [one] Second
       *[other] Seconds
    }
artist-filter-all = All
artist-filter-singles = Singles
artist-filter-eps = EPs
artist-playlists = Playlists
artist-appears-on = Appears on
album-versions = Other versions
album-also-like = You might also like
album-more-by = More by { $artist }
album-similar-artists = Similar artists
album-label = ℗ { $label }
album-disc = Disc { $number }
album-disc-work = Disc { $number } · { $work }
album-other-tracks = Other tracks

# account pages
user-eyebrow = Profile
# The unique name others find an account by.
user-handle = @{ $handle }
user-followers = { $count ->
    [one] { $value } follower
   *[other] { $value } followers
}
user-following = { $count ->
   *[other] { $value } following
}
# The button that follows an account, and what it says once the listener does.
user-follow = Follow
user-followed = Following
user-artist = Go to artist
user-about = About this account
user-uploads = Uploads
user-top-tracks = Top songs
user-recent-tracks = Recently played songs
user-liked-tracks = Liked songs
user-reposts = Reposts
user-saved-playlists = Saved playlists
user-top-playlists = Top playlists
user-top-albums = Top albums
user-recent-albums = Recently played albums
user-top-artists = Top artists
user-recent-artists = Recently played artists
user-empty = Nothing public yet
user-empty-detail = This account shares no songs or playlists.
user-empty-own = What your service puts on your profile shows here.
# The two lists around an account, and the switch between them.
people-sides = People around this account
people-followers = Followers
people-following = Following
people-followers-empty = No followers yet
people-following-empty = Not following anyone yet

# home page
home-quick-picks = Quick picks
home-quick-picks-empty = Like a few songs and they will show up here
home-stations = Stations
home-recently-added = Recently added
home-newest-releases = Newest releases
home-recently-played = Recently played
home-most-played = Most played
home-favorite-albums = Favorite albums
home-artists = Artists
home-collection-albums = Albums from your collection

# powerbar (quick search)
powerbar-title = Quick search
powerbar-open = Open
powerbar-queue = Queue
powerbar-song = Go to song

# search page
search-placeholder = What do you want to listen to?
search-browse = Browse
search-submit = Search
search-open-link = Open link in Sonora
search-recent = Recent searches
search-forget = Remove from history
genre-empty = Nothing to show here yet
genre-featured = Featured
search-best-match = Best match
search-no-matches = No matches
search-results = Results
search-artists = Artists
search-stations = Radio stations
search-tag = { $kind } ·
search-saved =
    { $count ->
        [one] { $count } song in Library
       *[other] { $count } songs in Library
    }

# song page
song-eyebrow = Song
song-view-album = View album
song-on-album = On { $album }
song-show-full-album = Show full album
song-similar = More like this
song-waveform = Waveform
song-yours = Yours
song-yours-plays = { $count ->
    [one] Played once
   *[other] Played { $count } times
}
song-yours-liked = Liked on { $date }
song-yours-playlists = { $count ->
    [one] In your playlist
   *[other] In your playlists
}
song-show-in-folder = Show in folder
song-album-artist = Album artist
song-streams-count = { $count ->
    [one] { $shown } stream
   *[other] { $shown } streams
}
song-description = Description
song-position = Position
song-label = Label
song-credits = Credits
song-performed-by = Performed by
song-credits-performance = Performers
song-credits-writing = Composition & lyrics
song-credits-production = Production & engineering
song-credits-sources = Sources
song-role-main-artist = Main artist
song-role-featured-artist = Featured artist
song-role-performer = Performer
song-role-remixer = Remixer
song-role-actor = Actor
song-role-conductor = Conductor
song-role-orchestra = Orchestra
song-role-composer = Composer
song-role-lyricist = Lyricist
song-role-writer = Writer
song-role-arranger = Arranger
song-role-producer = Producer
song-role-co-producer = Co-producer
song-role-mixing-engineer = Mixing engineer
song-role-mastering-engineer = Mastering engineer
song-role-recording-engineer = Recording engineer
song-role-engineer = Engineer
song-role-publisher = Publisher
song-role-assistant-engineer = Assistant engineer
song-role-executive-producer = Executive producer
song-role-vocalist = Vocals
song-role-background-vocalist = Background vocals
song-role-programmer = Programming
song-role-soloist = Soloist
song-role-choir = Choir
song-role-chorus-master = Chorus master
song-role-concertmaster = Concertmaster
song-tempo = Tempo
song-language = Language
song-explicit = Explicit
song-local = Local file
artist-about = About
artist-about-fallback = Explore the artist's popular songs and releases.
artist-about-open = Go to artist
song-copyright = © { $notice }
track-row-name = { $title } by { $artists }

# tags
tags-edit-title = Edit tags
tags-sheet-song = Song
tags-sheet-album = Album
tags-sheet-details = Details
tags-title = Title
tags-artist = Artist
tags-artists = Artists
tags-add-artist = Add an artist
tags-remove-artist = Remove this artist
tags-track = Track number
tags-track-total = Tracks on release
tags-disc = Disc number
tags-disc-total = Discs in release
tags-album = Album
tags-album-artist = Album artist
tags-album-artists = Album artists
tags-year = Year
tags-genre = Genre
tags-composer = Composer
tags-publisher = Publisher
tags-isrc = ISRC
tags-comment = Comment
tags-keep-dates = Keep file date

# New releases
releases-eyebrow = From artists you follow
releases-checking = Checking { $done } of { $total } artists
releases-filters = Release types
releases-filter-albums = Albums
releases-filter-singles = Singles and EPs
releases-filter-compilations = Compilations
releases-filter-appears-on = Appears on
releases-empty = No releases from the artists you follow in this period.
releases-no-artists = Follow artists to see their new releases here.
releases-filtered = No releases of these types.
releases-not-loaded = New releases could not be loaded.
releases-load-more = Load more
releases-this-week = This week
releases-last-week = Last week
releases-month = { $month ->
    [1] January
    [2] February
    [3] March
    [4] April
    [5] May
    [6] June
    [7] July
    [8] August
    [9] September
    [10] October
    [11] November
   *[12] December
}
releases-month-year = { releases-month } { $year }
releases-unsupported = This service doesn't support New Releases yet.
releases-guest = New Releases is unavailable in guest mode. Without a signed-in account, Sonora can't see which artists you follow.
releases-offline = Reconnect to finish loading new releases.
releases-incomplete = Some artists' releases could not be loaded.
song-fans = Fans
song-fans-boards = Fans board
song-fans-top = Top
song-fans-first = First
song-fans-top-caption = Played it the most
song-fans-first-caption = Played it the most in its first { $days ->
    [one] day
   *[other] { $days } days
}
song-fan-plays = { $count ->
    [one] { $shown } play
   *[other] { $shown } plays
}

# onboarding
onboarding-service-title = Choose a music service
onboarding-service-detail = You can add more services later in Settings.
onboarding-account-title = Sign in to your Sonora account
onboarding-account-detail = Keep one listening history for all your services and devices.
onboarding-account-friends = See what your friends listen to
onboarding-account-devices = Control Sonora on your other devices
onboarding-account-profile = Get a profile on sono.rs
onboarding-account-in = Signed in as { $name }
onboarding-bar-title = Choose a player bar
onboarding-bar-detail = You can change it later in Settings.
onboarding-panels-title = Customize panels
onboarding-panels-detail = Add, remove and move the buttons in any panel.
onboarding-panels-step-1 = Right-click the title bar
onboarding-panels-step-2 = Select Customize panels
onboarding-panels-step-3 = Drag buttons where you want them
onboarding-panels-try = Try it now
onboarding-sessions-title = Listen together in a Session
onboarding-sessions-detail = Everyone hears the same song, each on their own music service.
onboarding-sessions-step-1 = Select Devices in the player bar
onboarding-sessions-step-2 = Start a Session
onboarding-sessions-step-3 = Share the code with friends
onboarding-more-title = More features
onboarding-more-detail = You can open them at any time.
onboarding-search-title = Quick search
onboarding-search-detail = Press { $keys } to find songs, pages and settings.
onboarding-mini-title = Mini player
onboarding-mini-detail = A small player that stays on top of other windows.
onboarding-themes-title = Themes
onboarding-themes-detail = Change colors, corners and icons in Settings.
onboarding-back = Back
onboarding-next = Next
onboarding-skip = Skip
onboarding-skip-guide = Skip guide
onboarding-finish = Start listening
onboarding-step = Step { $step } of { $total }
onboarding-picture-friends = Friends and the songs they play
onboarding-picture-bar = Sonora with the player bar you chose
onboarding-picture-panels = A pointer moves Search to the title bar and other buttons to new places
onboarding-picture-session = A pointer selects Devices in the player bar, starts a Session and shares its code. Three friends join
