# Privacy Policy

Sonora does not require a Sonora account. Without one, it does not collect or store users' music libraries, listening history or personal profiles on any server of its own. With one, the account keeps the listening history, the favorite songs and a profile, as described under [Sonora account](#sonora-account). Streaming credentials never go to a server of Sonora's own.

Sonora does reach the network on its own in a few cases: the installation count, update checks, lyrics lookups and the covers behind the sign-in to a Sonora account. Everything else on this page happens only after the user does something that needs it, such as signing in to a service, turning a feature on, opening a shared link or opening the About page. This page lists every place Sonora sends data and what it sends.

## Installation count

On the first launch, the sign-in screen asks whether Sonora may send a one-time installation report to the installation counter (sonora-stats.nolight.dev), which estimates how many times the application has been installed. The checkbox is ticked by default, and the report is sent with the first action on that screen.

The report only contains:

- application version
- operating system

Sonora does not assign an installation identifier, device identifier, streaming account identifier, listening history, music library information, or other application data in this request.

Unticking the checkbox stops the report for good, and Sonora does not ask again. Opting out does not affect Sonora's functionality.

As with any network request, the hosting and network infrastructure (Cloudflare) may process standard connection metadata such as an IP address as necessary to deliver the request. Sonora does not include the IP address in the report or use it as an identifier.

## Update checks

Sonora asks GitHub (api.github.com) for the latest release when it starts and every six hours while it runs. With automatic updates on, it downloads the new release and its checksums from github.com. GitHub receives the request like it would from a web browser, along with the Sonora version.

Update checks are on by default on Windows and for copies that update themselves, such as the AppImage and the macOS app. They are off for copies installed through a package manager. They can be turned off with "Check for updates automatically" in the settings. Switching the update channel checks once even when checks are off.

## Lyrics

Lyrics are on by default. While they are on, Sonora looks up lyrics for every track that plays and for the next one in the queue, whether or not the lyrics are on screen. Tracks from local files are looked up too, and so are songs that an internet radio station names.

The sources on by default are:

- Unison (unison.betterlyrics.org), which receives title, artist, length and ISRC, the standard code of a recording. For tracks from Spotify, Apple Music, Tidal and YouTube Music it also receives the track's ID on that service
- lrc.red, which receives title, artist, album, length and ISRC
- LRCLIB, which receives title and artist
- YouTube Music, asked as a guest even without a YouTube account, which receives title and artist, and the video ID for tracks from YouTube Music
- Spotify, only when a Spotify account is signed in. It is asked through that account and receives title and artist, or the track ID for tracks from Spotify

Kugou, NetEase and Genius are off by default. When turned on, they receive the title and artist. Subsonic, Jellyfin and Plex servers are asked only for lyrics of their own tracks.

Lyrics can be turned off entirely with "Show lyrics", per source with "Lyrics sources", or for local files alone with "Look up lyrics for local files". Offline mode stops all online lookups.

## Covers behind the account sign-in

While no Sonora account is signed in, Settings > Account & library shows a wall of album covers from the listening history on the device. If the history has too few, Sonora adds covers from the public charts of YouTube Music. It reads the charts at most once a week and loads their pictures from Google's servers, whether or not the user is signed in to a music service. The requests carry no account information.

## Sonora account

A Sonora account is optional and is used only once the user signs in, which happens in the web browser. It keeps one listening history for every service and device, on a server run by Sonora or on another one the user chose under "Custom server". The policy on the account server's website says what it keeps and for how long.

When the user signs in, Sonora sends the account server:

- the name of the computer, so the user can tell their devices apart
- the listening history already on the device, from every service and from local files, including what was played before the account existed

While the user is signed in, Sonora also sends:

- every song played or skipped, with its title, artists, album, length, ISRC and ID on the service, when it was played and for how long. The cover link is included when the cover is stored by a public music service. A local file is sent with a digest in place of its path
- the favorite songs of the connected services and of local files
- songs removed from the history, and that the history was cleared
- the playing track, the position in it, the volume, shuffle and repeat, the previous and upcoming tracks, the album or playlist they are played from and the source of the lyrics, for the user's other devices. A local file is left out while it plays, and upcoming local files are sent without their path
- the Sonora Session the device is in: its code and server, the names and pictures of its members, and the key to the user's place in it, so another of the user's devices can go on there
- which services the device is signed in to, and a digest of each account, so the devices can tell whether they use the same one. The names of those accounts are not sent
- the name the user types to add a friend, while it is being typed, and the profiles the user opens
- friend requests, the answers to them and removed friends
- invitations to a Sonora Session, with the code of the session

Friends see the song the user is listening to, even when the user's profile is private. Everybody can see the history and the current song of a public profile. A new profile is private.

While the Friends panel is open, Sonora looks for the songs that friends play on the music service the user is signed in to, so that a click can open them there. It asks api.sono.rs first when that is a public service, as described under [Universal links](#universal-links), and searches the service itself by title, artists and ISRC. A song played earlier is looked up when the user points at it or opens it. Profile pictures are loaded from the account server, and covers from the servers their links point to.

The user's other devices with the same account can see what plays on this one and control it, unless Sonora Remote is turned off in the playback settings. The account still receives what plays then, and friends see it.

Signing out in the settings stops all of this and removes the plays of other devices from this one. What the account holds stays there until the user deletes it on the website, where the account can also be exported or deleted. Everybody who uses the same Sonora installation shares its local history, so signing in to another account sends that account the plays made here before.

## Streaming and third-party services

When you use Spotify, Apple Music, YouTube Music, Deezer, Tidal, SoundCloud, Subsonic, Jellyfin, Plex or another online integration, Sonora communicates with that service as needed to provide what you asked for. Data handled by those services is subject to their own privacy policies and terms.

Sonora tells the signed-in service which of its tracks you play, so that they appear in your listening history there. No setting turns these reports off.

- Apple Music and SoundCloud receive the track when it starts, and the playlist it was played from. Apple Music also receives its album or station.
- YouTube Music receives the track when it starts, only when an account is signed in.
- Deezer and Tidal receive the track once it has played for 30 seconds or to its end. The report says when it started, how long it played, how often it was paused and which album or playlist it was played from. Deezer also receives whether shuffle was on, and Tidal the operating system.
- Spotify receives every track played, however briefly, with its start and end time, how long it played, the album or playlist it was played from, whether shuffle was on and how it started and ended. When Spotify's own player program plays the track, that program sends the report.
- Subsonic, Jellyfin and Plex servers receive now-playing and stop reports with the playback position, and record finished plays.

After a connection fails, Sonora opens a connection to the current service's host to check whether the network is back.

Plex and Jellyfin receive the computer's hostname as the device name with their requests, along with a random identifier Sonora keeps on the device. Plex sees the same identifier for every Plex account on the device, and Jellyfin gets a new one at each sign-in.

Signing in to YouTube Music, Apple Music, Deezer, SoundCloud or Plex opens the service's own sign-in page in a separate window that keeps no cookies or data after it closes. When SoundCloud's bot protection, run by DataDome, stops a request, its check opens in a window of the same kind. To play YouTube tracks, Sonora may load a YouTube page in a hidden window of the same kind, where Google's own scripts check that playback comes from a real client.

A Navidrome server can refer Sonora to Gravatar for a user's profile picture. Gravatar then receives the request for the picture directly from Sonora.

## Protected playback

Apple Music tracks and, on Linux, label releases on SoundCloud are encrypted, and playing them needs Google's Widevine module. When no browser on the device already has a copy, Sonora asks before downloading it from Google (update.googleapis.com), then shows Google's terms from the download and installs the module only once the user accepts them. Google receives the operating system and processor architecture. After Sonora installs the module, it asks Google for a newer version each time it starts.

Spotify plays through Spotify's own player program. Sonora asks before downloading it from Spotify (soloist-builds.spotifycdn.com) and afterwards downloads new versions without asking.

## Spotify Connect

When a Spotify account is signed in, Sonora shows up as a Spotify Connect device by default, so Spotify's apps can see what it plays and control it. To do this, Sonora sends Spotify a device name and a device identifier.

With the default naming, the device name contains the computer's hostname, as in "Sonora (my-laptop)". Every device signed in to the same Spotify account shows this name in its device list. The name can be changed to "Sonora" alone or to a custom name, and Spotify Connect can be turned off, in the settings.

The device identifier is created once and kept on the device, so Spotify sees the same identifier every time Sonora starts. Starting, joining or managing a Jam sends this identifier to Spotify too, or that of Spotify's player while it plays.

When Spotify's player is paired with an account, it announces itself on the local network.

## Jellyfin remote control

While a Jellyfin server is the current service, Sonora is listed among the devices that Jellyfin's apps can control, and reads which other apps of the account are active. This is on by default and can be turned off with "Let Jellyfin apps control Sonora" in the settings, the same switch as Spotify Connect.

## Google Cast

While YouTube Music is the current service, Sonora looks for Google Cast devices on the local network and asks each one it finds whether it can play YouTube. Casting to a device gives that device and YouTube the playing track, up to 50 upcoming tracks and a random identifier that Sonora keeps on the computer. This is on by default and can be turned off with "Cast to devices on your network" in the settings, the same switch as Spotify Connect.

## Sonora Sessions

Sonora Sessions lets people listen together. It runs at sessions.sonorahq.org and is used only when the user starts or joins a session. A different server can be set in the settings.

While in a session, Sonora sends the server and every other member:

- the display name of the signed-in account, and the link to the picture of the user's Sonora account, or to that of the service when its pictures are public
- which service the user is listening on
- the playing track and up to 100 upcoming tracks, with their title, artists, album, length, ISRC and ID on the service, and their cover link when the service's covers are public
- whether playback is paused and where it is in the track

When joining, Sonora also tells the server which services the user is signed in to. A radio station is shared with its address, and its logo link when that is public, unless the station is on a private network. Sonora loads the pictures that other members' links point to, and plays a station they share, directly from the servers in those links.

Local files are never shared with a session. Covers from Subsonic, Jellyfin and Plex are never sent, since their links carry the server's address, and for Subsonic and Plex its sign-in. Each member loads them through their own account instead.

## Internet radio

Sonora plays the radio stations that the user added or that are stored on their Subsonic server. It connects to a station's address to play it and to its logo's address to show it. When a Subsonic server is the current service, new stations are saved on that server.

When a station names the song and artist it is playing, Sonora searches Deezer, then iTunes, for a cover by artist and title. No setting turns this search off. Stations are never scrobbled or reported to a streaming service.

## Universal links

A link on sono.rs, Sonora's own link service, opens a song, album or artist on any streaming service. Sonora contacts api.sono.rs for the "Copy link" menu and for the songs of friends:

- For an item from a public streaming service, opening the "Copy link" submenu sends the item's link on that service.
- For an item from local files or the user's own server, nothing is sent until the user chooses "Sonora" in that menu. The request then carries the ISRC of a song, or the title and artist when it has none, the title and artist of an album, or the name of an artist.
- When a sono.rs link is copied, Sonora also requests that link from api.sono.rs, so that its page is ready for whoever opens it.
- For a song in the Friends panel, Sonora sends its ISRC, or the title and artist when it has none, and the name of the music service the user is signed in to. Nothing is sent when that is the user's own server.

The requests carry no account information. The service looks the item up on Apple Music, Deezer, SoundCloud, Spotify, Tidal, YouTube Music and MusicBrainz.

## Shared links

Opening a short link (spotify.link, on.soundcloud.com, link.deezer.com, deezer.page.link or dzr.page.link), a soundcloud.com link, or a YouTube channel link written with an @ handle, makes Sonora fetch that link from its host to find out where it points. The host receives the request like it would from a web browser.

## SponsorBlock

SponsorBlock is off by default. When it is on, Sonora asks SponsorBlock (sponsor.ajay.app) which parts of a YouTube video to skip. The request carries only the first four characters of a hash of the video's ID, and SponsorBlock answers with every video it knows whose hash starts the same way. SponsorBlock can only narrow the video down to those, and it can tell which one it was when no other video shares the prefix.

## Block AI music

"Block AI music" is off by default. When it is on, Sonora checks upcoming and recommended songs for AI marks. Spotify is asked about the songs' artists and Deezer about their albums, through the signed-in account. For Apple Music and YouTube Music, Sonora downloads community lists of AI artists from GitHub (raw.githubusercontent.com) and compares the songs on the device, so GitHub does not learn which songs they are. The lists are downloaded the first time they are needed after each start or sign-in.

## Discord rich presence

Discord rich presence is off by default. When it is turned on and Discord is running on the same computer, Sonora sends Discord the title, artist and album of the playing track, a link to its cover, links to their pages on the service, and when the track started and will end. Discord shows this on the user's profile. By default the status also carries a button that opens the track on sono.rs, Sonora's own link service. Sonora sends nothing to sono.rs for this button. When someone clicks it, their browser sends sono.rs the track's link on the music service. The settings can hide the track details, so the status only says that music is playing.

Discord can only show a cover it can download. When the track's own cover is not public, as for local files and Subsonic, Jellyfin or Plex tracks, Sonora by default uploads a copy of the cover, at most 512 pixels wide, to Sonora's cover server at covers.sonorahq.org. The server keeps the picture in memory, serves it to anyone who has its link and deletes it after three hours. Sonora uploads it again every two and a half hours while the status stays up. The settings take the address of another cover server, such as one the user runs, and uploading can be turned off there too.

When the upload is off or fails, Sonora looks for a cover in public catalogs. If the track's tags name a MusicBrainz release, the Cover Art Archive is asked for that release first. Then Sonora searches by the track's artist and album, or its title when it has no album, on Deezer, then iTunes, then MusicBrainz and the Cover Art Archive. For local files this search can be turned off with "Artwork for local files".

## Scrobbling

Scrobbling is off until an account is linked in the settings. Sonora can scrobble to Last.fm, Libre.fm, ListenBrainz, a self-hosted Maloja server and teal.fm. A linked service receives the artist, title, album and length of each track played long enough to count, and when it was played. Last.fm, Libre.fm, ListenBrainz and teal.fm are also told which track is playing right now. ListenBrainz and teal.fm also receive the ISRC, and ListenBrainz the name of a public streaming service and the track's link there. To link listens on these two to a recording, Sonora looks the track up on MusicBrainz by its ISRC, or by its title and artist.

Sonora can also send likes and unlikes to Last.fm, Libre.fm and ListenBrainz. This is off by default and is turned on for each service in Settings > Scrobbling. Once the music provider confirms a change, Sonora sends it to those services while they are linked and switched on, even for tracks the user has never played and for a provider whose plays are not scrobbled. Undoing a removal before the toast expires sends nothing. A like or unlike never counts as a listen.

Last.fm and Libre.fm receive the artist and track title. For ListenBrainz, Sonora looks up the recording on MusicBrainz by ISRC or by title and artist. It sends ListenBrainz the recording ID and a score of 1 for a like or 0 for an unlike. It skips tracks it cannot identify. A custom ListenBrainz server must support `/1/feedback/recording-feedback` to forward these changes.

teal.fm has no server of its own to send listens to. Sonora signs in to the user's ATProto account, usually on Bluesky, with an app password and writes each listen and the current track as records in that account's repository. Those records are public, like posts, and teal.fm and any other ATProto app can read them. To find the account's server, Sonora looks the handle up on the handle's own domain, then on Bluesky's public API, and reads the account's identity document from the PLC directory or the domain of a `did:web` identity.

The keys, tokens and app passwords that link these accounts are stored in Sonora's accounts folder next to the streaming sign-ins, in files on Linux and macOS only the user can read.

## About page

The About section of the settings loads the list of contributors and their profile pictures from GitHub when it is opened.

## Authentication credentials

Authentication credentials used by Sonora are stored locally on the user's device.

Sonora does not transmit Spotify, Apple Music, YouTube Music, Deezer, Tidal, SoundCloud, or other provider credentials to Sonora-operated servers.

Credentials are sent only to the relevant third-party service when required for authentication or API requests.

## Local data

Sonora stores application data locally on the user's device, including settings, playback state, play history, provider credentials, local-library information, and other application state required for the application to function correctly.

By default, Sonora keeps the tracks you play on disk, so playing them again downloads nothing. This cache takes up to 2 GB, which can be changed in the settings, and Spotify keeps up to 1 GB more of its own files. Tracks you download are kept until you remove them. Played and downloaded tracks are encrypted with a key held in the operating system's keychain, or in a key file only the user can read when no keychain is available. Downloads from Subsonic, Jellyfin and Plex servers are the exception and are kept as ordinary audio files. Spotify's files stay encrypted under Spotify's own key. Turning off "Keep played tracks" deletes the played tracks and leaves downloads alone.

## Logs

Sonora may write diagnostic logs locally on the user's device.

These logs are not uploaded to Sonora-operated servers.

Users may choose to share logs manually when reporting bugs or requesting support.

## Sonora for Android

This policy also covers Sonora for Android, which differs from the desktop app in these points:

- It sends no installation report and does not check for updates. Its About page loads nothing from GitHub.
- Signing in to a Sonora account happens in the app. Sonora sends the email address the user enters to the account server, which mails a code to it. The account server also receives the name of the phone, or its manufacturer and model when it has no name.
- When Android's backup is turned on, it includes Sonora's settings and listening history. Android stores the backup in the user's Google account and copies the same data when the user sets up a new phone. While the user is signed in to a Sonora account, that history includes plays from their other devices. The backup does not include sign-ins and downloads.

## Sonora for iPhone

This policy also covers Sonora for iPhone, which differs from the desktop app in these points:

- It sends no installation report and does not check for updates.
- Signing in to a Sonora account happens in the app. Sonora sends the email address the user enters to the account server, which mails a code to it. The account server also receives the device name that iOS gives to apps.
- Sonora tells iOS which albums, playlists, artists and stations the user starts, with their names and covers, so that iOS can suggest them on the lock screen and in its search. Clearing the history in Sonora takes these suggestions back.
- The widgets show the current song, the songs played last and, when the music plays on another device of the user, the name of that device. Widgets on the lock screen show this while the phone is locked.
- When iCloud Backup or a backup to a computer is turned on, it includes Sonora's settings and listening history. While the user is signed in to a Sonora account, that history includes plays from their other devices. The backup does not include sign-ins and downloads.

## Privacy policies of third-party services

The services named on this page handle the data they receive under their own policies:

- Streaming services: [Spotify](https://www.spotify.com/legal/privacy-policy/), [Apple Music and iTunes](https://www.apple.com/legal/privacy/), [YouTube Music](https://policies.google.com/privacy), [Deezer](https://www.deezer.com/legal/personal-datas), [Tidal](https://tidal.com/privacy), [SoundCloud](https://soundcloud.com/pages/privacy), [Plex](https://www.plex.tv/about/privacy-legal/)
- Lyrics: [Unison](https://betterlyrics.org/privacy), [LRCLIB](https://lrclib.net/privacy), [Genius](https://genius.com/static/privacy_policy), [Kugou](https://www.kugou.com/about/privacy.html), [NetEase](https://st.music.163.com/official-terms/privacy)
- Scrobbling: [Last.fm](https://www.last.fm/legal/privacy), [Libre.fm](https://libre.fm/privacy), [ListenBrainz and MusicBrainz](https://metabrainz.org/privacy), [Bluesky](https://bsky.social/about/support/privacy-policy)
- Other services: [Google](https://policies.google.com/privacy), [GitHub](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement), [Discord](https://discord.com/privacy), [Cloudflare](https://www.cloudflare.com/privacypolicy/), [DataDome](https://datadome.co/privacy-policy/), [Gravatar](https://automattic.com/privacy/), [SponsorBlock](https://gist.github.com/ajayyy/aa9f8ded2b573d4f73a3ffa0ef74f796)

Subsonic, Jellyfin, Maloja and other self-hosted servers are run by whoever operates them, and that operator decides what they keep.

## Changes to this policy

Material changes to this privacy policy will be published in the Sonora source repository.

## Contact

Privacy-related questions may be submitted through the Sonora GitHub repository:

https://github.com/sonorahq/sonora
