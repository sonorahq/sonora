# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Switch between the mini player and the main window with a shortcut, M by default.
- Lyrics show the instrumental break dots after the last line too.
- Find Japanese and Chinese music in your library by typing romaji or pinyin.
- Play your music from a browser and install it as a web app.
- Web library shows real covers, tags and album and artist pages.
- Web pins, recent plays and playlists are saved on the server.
- Create, rename and delete web playlists while listening.
- Edit the web queue: play next, add, move, remove and clear songs.
- Sign in to YouTube Music from the server CLI or environment.
- Play YouTube Music tracks and browse their albums and artists.
- Show your YouTube Music playlists in the web library.
- Pick which connected web device plays from the Sessions sheet.
- Set web language, theme, font, corners and row size.
- Add a background image, opacity and blur to web settings.
- Switch Now playing between artwork and queue layouts.
- Show synced and word-timed lyrics with romanization in Now playing.
- Start and join Sonora Sessions from the web player.
- Choose the browser audio output where the browser supports it.
- Save web songs for offline listening.
- Scrobble web plays to five services.
- Adjust crossfade, loudness and gapless playback in the web player.
- Connect Subsonic, Jellyfin, Plex, SoundCloud, Deezer, Tidal, Spotify and Apple Music.
- Show Discord Rich Presence from the web server.
- Send web playback to YouTube Cast devices.
- Open web lyrics full screen with independent scrolling.
- Transfer web playback between connected devices.

### Fixed

- Web section changes no longer reload and stop the song.
- The web player only plays in the tab or device that started playback.
- Shuffle on the web starts right away from a phone tap.
- Web playback asks for a tap when the browser blocks autoplay.
- Web lyrics no longer scroll the whole page.

## [1.0.0] - 2027-01-01

### Added

- A step-by-step guide shows new listeners around Sonora.
- Sign in to one account for Sonora and sono.rs that keeps your listening history on every device.
- Control Sonora on one device from another, with one queue shared by all.
- Move music between your devices with Sonora open.
- Turn off Sonora Remote on a computer that should play by itself.
- Your devices share one Session, whichever of them starts it.
- Your devices show the lyrics of the same source.
- Your favorite songs from every service show as loved songs on that account.
- Sort songs by release year in libraries, playlists and albums.
- Sort playlists randomly or by Date liked, and blends by Date added.
- Sort album tracks by artist, genre, added, liked or randomly.
- Send your favorites to Last.fm, Libre.fm and ListenBrainz.
- Animated covers from Subsonic servers play on the player and headers.
- Add friends, see what they listen to and invite them to a Session.
- See what your friends played lately.
- Open the song a friend plays on your own service.
- Sessions show the picture of your Sonora account.
- Lyrics follow the seek bar while you drag it.
- Choose a separate font for lyrics.
- Prioritize duet lyrics over the order of your lyrics sources.
- Pick Fluid or Classic for the seek and volume bars.
- Create smart playlists, folders and imports from the New playlist button.
- Filter your playlists down to smart ones on Navidrome and Plex.
- Long titles fade out and scroll instead of ending in dots.
- Home has a row of stations and smart playlists.
- Songs you play on Deezer show in your Deezer history.
- Album pages list the other versions of the album.
- Artist pages list similar artists.
- Account profiles with music, links and a follow button where the service has them.
- See who follows an account and whom it follows.
- Show your provider's logo or a profile picture on the account button.
- Show all on an artist lists every song of theirs, newest release first.
- Hide cover art in song lists from the column menu.
- Each account and library keeps its own queue and position.
- Themes can follow your system's accent color.
- List and play playlists from the command line.
- Choose the audio output device from the command line.
- Match sample rate works on PipeWire and PulseAudio outputs.
- The Windows installer shows the privacy policy.
- Put the Devices button in the title bar or the sidebar.

### Changed

- People without a picture get a smiling face of their own.
- Adopt native Liquid Glass window controls on macOS 26 and above.
- A new look with round buttons, smooth corners and larger covers.
- Search shows the best match, then songs, artists, albums and playlists.
- Genres have colored cards of their own.
- Shelves have page dots, and quick picks scroll sideways.
- Page headers blend into the page as you scroll.
- Search, filters and sorting moved from the title bar into page headers.
- Covers have a thin outline, so black and white ones stand out.
- An artist's releases show each album once, in its plain version.
- Singles from an album no longer crowd an artist's releases.
- An artist's favorites open as a page you can sort and filter.
- The German translation is complete again.
- Recents lists only songs you played in Sonora.
- The volume icon animates and shows more waves at higher volume.
- The Sessions button is now called Devices.
- The mini player button sits in the title bar by default.
- Move the account button within the title bar from Customize panels.
- The song button on your Discord status opens the song on sono.rs.
- Scrolling, lyrics and Now playing use less power and take less memory.
- On Windows, Sonora uses almost no GPU while other windows cover it.

### Fixed

- Date liked shows when you favorited a song.
- A liked YouTube Music video keeps its heart after a refresh.
- Now playing no longer darkens along its right and bottom edges.
- The fullscreen visualizer stays blurred in Lyrics and Queue.
- Animations no longer jump by whole pixels on fast displays.
- Listening history no longer stores Subsonic and Plex sign-ins.
- Player controls respond in Spotify Jams that Soloist plays.
- Spotify recovers in seconds after your network drops, Jam links included.
- Songs and covers no longer go missing as you scroll a page you just opened.
- A broken or oversized cover, avatar or lyrics sheet no longer closes Sonora.
- The page no longer jumps for a moment as Now playing opens.
- Lyrics match the exact recording, so fewer songs show none or the wrong ones.
- Local MP3 files no longer end early or restart when you seek.
- The next song no longer sounds after you turn autoplay off.
- Songs no longer restart or skip as a Spotify Jam ends.
- Opening the mini player on Windows no longer closes Sonora.
- Signing in to SoundCloud on Windows is no longer blocked as a bot.
- Internet radio stations play even when your music server is unreachable.
- Chinese and Japanese suggestions open beside the caret from the first letter.
- Plex artists list their singles, EPs, live albums and compilations.
- Lyrics are found for songs with a featured artist in the title.
- Playlist songs no longer turn into queued songs when Soloist plays.
- Apple Music songs keep playing after the connection drops.
- Radio stations show Cyrillic song titles correctly.
- Local songs without an album tag share one album per folder.
- Playback moves back to the Spotify device that handed it to Sonora.
- Highlights no longer stay on after the pointer leaves.
- Songs you play on YouTube Music show in your YouTube Music history again.
- Music no longer goes silent after quick output changes on Linux.
- YouTube Music search ranks results the way YouTube Music does.
- YouTube Music search still finds songs while Google blocks your network.
- Covers of YouTube videos are sharp in the fullscreen player.
- Music plays over AirPlay on macOS without stopping every few seconds.
- A song's radio no longer plays that song again.
- Shuffled playlists keep all their songs after a restart.
- Quick picks on Home fill up even if you have no liked songs.
- YouTube Music sign-ins on Windows no longer expire within hours.
- Songs you play on Spotify show in your Spotify history again.
- Shuffle leaves played songs alone, and turning it off restores the order.
- YouTube Music playlists and liked songs show and sort by their real date added.
- Songs downloaded before 0.55.2 play again on Windows and Linux. Found by @fr-hydrocarbon.
- Opening Now playing for the first time no longer freezes for a moment.

## [0.55.2] - 2026-12-27

### Added

- Smart shuffle mixes recommended songs into playlists and your liked songs.
- Edit a Jellyfin server's address or sign-in, and give it a name.
- Windows media widgets can toggle shuffle and repeat.
- Radio stations show unsynced lyrics for the song on air.
- Last.fm connects in the browser, with no API key or Pro account.
- Start and join Spotify Jams while Soloist plays Spotify.
- `sonora current` shows the codec, sample rate, transcoding and output device.
- Discord shows the exact release cover for local files with MusicBrainz tags.
- New releases from artists you follow on Tidal, Deezer and SoundCloud.
- Choose whether Discord's member list shows the status name, artist or title.
- Equalizer profiles update live when edited outside Sonora.
- Songs you play on Tidal show in Tidal's Recently played.
- Romanized lyrics follow the song word by word.
- Show romanized lyrics as the main line, above the original text.
- Open your listening history from the Recently played heading on Home.

### Changed

- Plain lyrics you scroll yourself stay put until you press follow.
- The mini player's heart sits beside its close button.
- Quick picks made from your library include albums and new songs.
- Home opens with Recently played and New releases on every service.
- The Korean translation is complete again.

### Fixed

- What others share can no longer reach your local network or files.
- What others share stays off your network behind a proxy and after restarts.
- Importing a playlist on Windows no longer contacts network shares it names, unless your music is there.
- Apple Music songs that stopped playing after an earlier play work again.
- Clearing the queue stops its radio or station from refilling.
- Output devices stay listed while Direct to hardware holds a DAC on Linux.
- Plain lyrics scroll smoothly instead of a pixel at a time.
- Stay awake while playing keeps Linux Mint and MATE from suspending.
- Soloist no longer stutters in a loop after sleep or a network change.
- Touchpad volume swipes turn gently and follow natural scrolling.
- Touchpad scrolling on Linux is faster, glides further and stops under resting fingers.
- Screen readers and accessibility tools on Wayland see window bounds.
- Opening the mini player no longer crashes Sonora on some Macs.
- Blurred visualizer bars no longer flicker dark along the bottom of the player.
- Spotify keeps working after the computer wakes from a long sleep.
- Tidal albums on High and Low quality play without a gap between songs.
- Symlinked themes load, so Home Manager can manage them.
- Artist pages list albums and singles together, newest first.
- Shutting down the computer no longer signs you out of Spotify.
- Spotify covers in Recently played are sharp.

## [0.55.1] - 2026-12-20

### Added

- Turn on a limiter in the advanced equalizer to boost without clipping.
- Find lyrics from Genius, the crowd-annotated lyrics catalogue.
- Radio stations show the logo uploaded for them on Navidrome.
- Volume mixers on Linux show the song Sonora is playing.
- Edit a Subsonic server's address or sign-in, and give it a name.

### Fixed

- On macOS the mini player stays on top when you switch apps.
- In Now playing the view picker glides smoothly.
- The mini player button is gone from the player bar unless you add it back.
- A see-through mini player shows the desktop instead of a white or black fill.
- On wide windows the folded page header stays within the song list.

## [0.55.0] - 2026-12-18

### Added

- Control music in an always-on-top mini player with artwork, lyrics, queue and a remembered window position.
- Play Apple Music stations, which keep going for as long as you listen.
- Scale the whole interface, icons included, in Settings → Appearance.
- See new releases from artists you follow on YouTube Music.
- Turn on Spatialize Stereo for Sonora in Control Center on macOS.

### Changed

- Instrumental breaks in synced lyrics show springy, breathing dots instead of notes.
- The account menu is only as wide as its rows, with no gap before a submenu's arrow.

### Fixed

- Better lyrics arriving mid-song fade in only the lines they change.
- Emoji show up on Fedora 43 and newer instead of blank space.
- Picking a Spotify Connect speaker after a long pause no longer spins forever.
- Opus files play at their intended volume instead of too loud and clipping.
- Navidrome playlists sort by when songs joined the playlist, not the library.
- Scrolling past an album or playlist header never leaves it stuck half folded.
- The desktop no longer shows through the top corners of Settings on a see-through window.
- Finishing a sign-in on Windows no longer drops a click or key press.
- The Korean and Turkish translations are complete again.

## [0.54.0] - 2026-12-15

### Added

- Join a Session whatever streaming service you and the others listen on.
- Copy link on a song, album or artist offers a Sonora link that opens on any service, through sono.rs.
- Settings → Appearance has a Background image. Pick a picture or an animated GIF and it shows behind the whole app, and Opacity sets how much of it shows.
- Show or hide the sidebar with Cmd+B, or Ctrl+B on Linux and Windows.
- Jump to Home, Recents, your library pages and Radio with keyboard shortcuts.
- Album and playlist pages show their blurred cover behind the header.
- Use Sonora in Traditional Chinese, picked automatically on matching systems.
- Songs, Liked Songs, History, Radio and Releases show the accent colour behind the header.
- Keep a file's date when editing its tags, so it holds its place.
- Remove songs you already played from the queue history.
- A song's page tells your plays, like date, playlists and download of it.
- Song pages show the first comments, and seed a radio from the header.
- SoundCloud song pages draw the waveform, and comments pop up along it.
- Times and links in a SoundCloud song's description can be pressed.
- YouTube Music song pages name the album and every artist.
- Sign in to SoundCloud to play your likes, playlists, albums and followed artists.
- SoundCloud artist pages list their singles and playlists, loading more as you scroll.
- A SoundCloud song's album name opens the album it came out on.
- Show a local song's file in its folder from the song page.
- SoundCloud song pages show its top fans and which people you follow liked it.
- Read SoundCloud and YouTube Music song comments in the Comments panel.
- Like, reply to, write and delete comments on SoundCloud songs.
- Comments left at a moment of a song pop up as it plays.
- Long comments fold to four lines until you choose Read more.
- Repost a SoundCloud song from its menu or its page.
- View account in the account menu opens your Spotify or SoundCloud profile.
- Find word-synced lyrics from Unison, the community lyrics database.
- History keeps the songs you played on SoundCloud elsewhere.
- The player's song title opens a SoundCloud song's own page.
- A song's page has buttons to like it and open its comments.
- Filter albums and playlists to your favorites only.
- Sonora updates Soloist to the build Spotify publishes when it starts.
- Select several songs in the queue, with Ctrl and Shift, and move them together.
- Drag several songs at once to a new place in a playlist or the queue.
- Deezer tracks show their bit depth or bit rate in the signal path.
- Place buttons in the middle of the title bar, where Search becomes a field to type in.
- Show compact headers when scrolling down in playlist, albums, and artist pages.
- Switch between your YouTube channels and Google accounts from Settings or the account menu.

### Changed

- Scrolling, lyrics and the fullscreen player use much less CPU.
- The tag editor and other forms are more compact.
- Settings previews show the song playing, or the last one you played.
- Compact sidebar covers open their page, and album and playlist menus offer Play.
- Library playlists open instantly and update in the background.
- Albums, artists and playlists open instantly when the pointer rested on their link first.
- Settings live in a commented `settings.toml` holding only what you changed.
- Equalizer profiles are saved as one file each in the `equalizer` folder.
- Undoing a song's removal from a playlist puts it back in its place.
- The Nix `programs.sonora.settings` option takes `settings.toml` tables and warns about old key names.
- `theme_overrides` is gone from settings; put colours in a theme file instead.
- Local releases sort by their full tagged date, not only the year.
- Search suggestions show songs, artists and albums as each one arrives.
- A song's page leaves out genres, tempo and other details its service lacks.
- Song pages are redesigned around the song's album, credits and similar songs.
- Liked songs start at once from their pin once the library has loaded.
- Local and Deezer artists no longer show an empty About the artist card.
- Drag either sidebar smoothly all the way closed.

### Fixed

- A first launch opens the sign-in page again instead of starting YouTube Music as a guest.
- Apple Music shows every album in your library and favorites, including ones Apple lists with only a name.
- On Linux, Sonora names its audio stream, so volume mixers list it as Sonora and remember its volume, and Discord screen share can find it.
- Scrolling on macOS no longer falls a frame behind the trackpad or stalls while the window keeps redrawing.
- Playing something new through Soloist no longer brings back songs left in your Spotify queue from before.
- Album grids no longer jitter while a sidebar opens or closes.
- Navidrome playlists show under Add to playlist whatever capitals your username uses.
- Covers no longer show a light line along their edges while they move or resize.
- Dragging several selected songs onto a playlist or the queue takes all of them.
- Sidebars open and close at the chosen animation speed.
- The window has rounded corners on GNOME, which draws no frame of its own.
- Vowel marks and conjuncts in Hindi and other Indic scripts stay whole on the sung lyrics line.
- Sung lyrics keep cursive and top-bar scripts (such as Hindi, Bengali, Punjabi and Arabic in mixed lines) shaped whole as words swell.
- Romanized lyrics no longer show detached virama or diacritic marks.
- Letters like "fi" and "fl" no longer overlap on the sung lyrics line.
- A name written with reversed text no longer flips the line it is in.
- Search suggestions no longer offer artists whose page opens nothing.
- Local playlist counts stay in sync when adding tracks again.
- The buttons on the Customize panels page sit centred in full rows instead of leaning to one side.
- Notifications slide out from the player bar in every layout and keep clear of the fullscreen player's controls and the cover view's buttons.
- Apple Music likes go through while Apple's library is briefly busy.
- The queue no longer empties when Soloist skips past a song on its own.
- Moving and resizing elements glide smoothly instead of stepping a pixel at a time.
- Editing the tags of the playing song no longer makes it skip or blip.
- Remove songs from the queue one after another without moving the mouse.
- Leaving Customize panels no longer flashes a remove badge under the pointer.
- Lyrics no longer jump a pixel as a new line settles into place.
- Comment, like and play counts write their fraction the way your language does, as in 2,7K in German.
- With Soloist, Spotify Connect shows recently played tracks from Sonora, and jumping within the queue keeps the current playlist and queue intact.
- Queue history removals no longer scroll back to the playing song.
- A reshuffled queue no longer lists songs twice after a restart.
- The Korean, Indonesian and Persian translations are complete again.

## [0.53.0] - 2026-12-08

### Added

- Place buttons beside the fullscreen button, which you can now move too.
- Put a `banner.jpg`, `banner.jpeg`, `banner.png` or `banner.webp` file in a local artist's folder to set the banner on their artist page.
- With Apple Music and Spotify, an Editors' Picks shelf on Home opens a page of what the service's editors picked as new: fresh albums, new songs and updated playlists, with Apple's featured picks in a larger row at the top. Add the page to the sidebar from Customize panels.
- A New Releases shelf on Home shows the latest from the artists you follow and opens the full list from its title.
- With Apple Music, a Home shelf that has more to show, such as Recently Played, opens in full from its title.
- Copy a cover's image address from the full-size cover view.
- Rearrange the title bar, sidebar and player bar: right-click the title bar and pick Customize panels, then drag buttons between the bars, back onto the page to remove them, or in from the page to add new ones like Equalizer, Quick search and Members.
- Turn on Open at login in Settings → General to have Sonora start when you log in to your computer.
- Pick the small picture on your Discord status: the service the song came from, the artist's picture or Sonora's icon. Click the badge on the status preview under Settings → Discord to choose.
- Long song lists mark the playing song on the scrollbar while it is off screen, and clicking the mark scrolls to it.
- Turn off Show album under Settings → Discord to leave the album line out of your Discord status.
- On Deezer artist pages, your favorite songs include the ones the artist features on, and an Appears on row shows the releases they guest on.
- Hover a title, artist or any other name cut short with an ellipsis to read it in full.
- Create Plex smart playlists and edit the rules of the ones you already have from the playlists menu.
- Song pages list who wrote, produced, mixed and mastered the song on Spotify, Apple Music, Deezer, Tidal, YouTube Music and Navidrome, and from the credit tags of local files.
- Classical albums from Navidrome group their movements under the name of each work, such as a symphony or suite.
- Playlist folders from Spotify, Apple Music and Tidal show in Your Library and the sidebar. A folder opens a page with the playlists and folders inside it and a Shuffle button for all of them.
- Make, rename and delete playlist folders on Spotify, Apple Music and Tidal, and move playlists and folders between them with Move to folder. Deleting a folder keeps the playlists that were in it.
- Turn on Block AI music under Settings → Playback to keep songs marked as made by AI out of your queue and radio on Spotify, Deezer, Tidal, Apple Music and YouTube Music.
- Click the song, artist or album on your Discord status to open it on Spotify, Apple Music, YouTube Music, Tidal or Deezer.
- Reorder the songs of your own playlists on YouTube Music, Apple Music, Tidal, Deezer, Jellyfin and Plex by dragging them.
- Navidrome smart playlists can match on mood, composer, grouping, release type and record label, and Custom field lets a rule test any other tag your server reads.
- `"frame_cap"` under `appearance` in settings.json caps how many frames a second Sonora draws from the next start, to spare the GPU on a high refresh rate display, such as `"frame_cap": 120`.
- Listens sent to ListenBrainz from a streaming service name the service and link to the song on it, and every listen carries the credited artists, the track and disc number and the MusicBrainz release group and track when they are known.
- Opening an M3U or M3U8 playlist file plays the music files it lists, and dropping one on the queue queues them all. Sonora shows up in Open With for playlist files as well. Dropping a folder on the queue adds all the music files directly inside it.
- `"scrobble_percent"` in settings.json sets how much of a song has to play before it scrobbles, from 50 to 100, and `"scrobble_four_minutes": false` stops four minutes of listening from scrobbling a long song early.

### Changed

- Throttle inactive window moved out of Settings into settings.json, where `battery_saver` now takes a frame rate, such as `"battery_saver": 30`.
- Clearing the search in a song list scrolls back to the song you picked.
- Local artist pages and the More by row of local albums list releases newest first instead of by name.
- New Releases is no longer in the sidebar by default. Add it back from Customize panels.
- New Releases groups releases under This week, Last week and each month before instead of a heading for every day.
- Playing a song you found with a song list's search queues the whole list after it, and the search no longer changes the song count and runtime at the top. Filters still narrow both.
- Spotify through Soloist plays on the output device picked in Settings → Sound instead of always on the system default, unless the device is set to play directly.

### Fixed

- Spotify playlists keep their queue when Soloist moves to the next queued song a few seconds early.
- Lyrics from LRCLIB no longer run seconds behind the song on tracks where its word timing is off.
- Deezer songs by several artists credit all of them again, not only the first.
- On Linux, a title or lyric with a character none of your fonts has no longer makes Sonora load every installed font and keep it in memory, which took close to 200 MB on a computer with many fonts.
- Background vocals in lyrics from Navidrome and other Subsonic servers keep the spaces between their words.
- With Row height set to Compact, song lists show artists in their own column again instead of under the title, and their rows are as short as they used to be.
- When songs of one album each have their own cover, your Discord status shows each song's cover instead of keeping the first one for the whole album.
- Local albums whose files have no track number tag play in the order of the numbers their file names start with, such as `11 - Title.flac`, instead of alphabetically. Click Rescan next to your local folders in Settings to reorder albums you already have.
- With the Centered player bar, a song with many artists cuts their names short instead of running them over the buttons.
- With Soloist 2.0, songs from a shuffled queue or from Liked Songs play again instead of stopping at 0:00.
- A Spotify song no longer stops after about 10 seconds and skips to the next one when Spotify was briefly rate limiting while the song was lined up next.
- Local MP3 and WAV files whose year tag holds a full date, such as 2020-05-01, show their year again, and the tag editor shows and saves the whole date instead of only the year.
- When a Soloist update cannot start a song, Sonora starts it another way and goes back to the Soloist build you had before.
- In the fullscreen player, songs dragged within the queue and files dragged in from another app land where you drop them again, even after the cursor rests for a moment.
- Adding or removing several thousand songs in a local playlist is now instant instead of taking half a minute.
- Favoriting or un-favoriting thousands of songs at once no longer freezes Sonora for a few seconds.
- Word-synced TTML lyrics that time the space between two words on its own no longer run those words together.
- A local song on your Discord status shows its own cover instead of the cover of its album.
- Covers that fail because a connection dropped load again instead of staying blank until you scroll away.
- Lyrics stay on screen while Sonora looks them up again, such as when a song turns out longer than its service said.
- The Korean, Czech and Persian translations are complete again.

## [0.52.0] - 2026-12-05

### Added

- Listen to internet radio: add stations by their stream address under Settings → Radio stations, or import and export `.m3u` and `.pls` lists, and the Radio page shows up in the sidebar, where you can drag stations into your own order or pin them to the sidebar. A station that names its songs shows the one playing, with its cover. Stations play with any service, and a Navidrome or other Subsonic server's own stations show there too.
- Right-click the playing song's artist in the player bar or the fullscreen player to open its menu, or drag it onto the sidebar to pin it.
- See new releases from artists you follow on Spotify and Apple Music, with release type filters and six months of history at a time.
- On Navidrome, Copy link on a song, album, artist or playlist copies a public share link, the same one each time until it expires, unless the server has sharing turned off.
- Sort songs, albums and artists in random order from the Sort menu, and refresh the page to shuffle them again.
- Search and the quick search (Ctrl+K) find your radio stations by name or website, and a station plays from there with the rest queued around it.
- Click the cover on a song's page to see it full size, the same way as on album and artist pages.
- On Windows, Direct to hardware in the output picker plays in WASAPI exclusive mode, past the Windows mixer, and Match sample rate switches the device to each track's rate.
- See Spotify, Apple Music and Deezer release countdowns on artist and album pages. When the countdown ends, the album's songs become playable right where they are.
- A local artist's page lists the albums they appear on under "Appears on", such as a feature on someone else's album or a song on a compilation.
- Songs Sonora plays from Spotify count on your Spotify account, and the albums and playlists they came from show up in its recently played, as they do from Spotify's own apps.
- Drag an upcoming song out of Sonora's queue panel to remove it, with Undo available.
- Listens sent to ListenBrainz carry the song's MusicBrainz ids and ISRC, so they link to the right recording instead of being matched by title.

### Changed

- Setting up Soloist signs it in with your Spotify account by itself, so you no longer need a Spotify app on another device to pick it.
- A local album's page lists every other release by each of its artists under "More by …", where it used to show at most ten from the exact same artist credit.
- Similar artists sit in their own row under an album's releases instead of behind a tab.
- The full-size cover view lightly blurs the page behind it.
- On a wide window, settings and every page line up with the player bar in the middle of the window, as long as they have room beside the sidebars, unless the island is centred on the page.
- Song lists show a track's subtitle from Navidrome, or its version from Tidal and Deezer, in a fainter color after the title.
- Romanized Chinese lyrics show lowercase pinyin with tone marks, like nǐ hǎo, instead of capitalized plain letters.
- On a computer without a graphics card, such as a server you reach over remote desktop, scrolling and animations run about 30% smoother.
- On a computer without a graphics card, scrolling with blur turned on runs another 17% smoother and takes about a fifth less CPU.
- With Apple Music, Home shows every shelf Apple made for you instead of the first twelve, your Replay playlists and moods among them.
- The Discord status shows covers from local files and your own server again, uploaded to Sonora's own cover server. Turn off "Use the official cover server" in the Discord settings to upload to one you run yourself.
- Repeating the whole queue turns similar tracks off, so the queue loops back to its first song instead of playing suggestions after the last one.
- With Soloist, Sonora's own queue decides what plays next, so skips, shuffle, repeat and queue edits behave the same as without it, and other Spotify apps show that queue and can change it.
- Playing with the equalizer on takes about half the CPU it did, and Sonora does far less in the background while nothing plays.
- With Soloist, Spotify songs offer no download, since Soloist cannot keep them.
- With Soloist on Linux, pause and resume stop and start the song at once instead of fading.
- Unliking a song with its heart shows a toast with Undo, and a removed favorite only leaves your account once that toast is gone, so undoing it keeps its place in your liked songs.
- Apple Music decrypts a song in batches and only a little ahead of what you hear at first, so starting a song costs far less CPU and a quick skip wastes almost no work.
- Scrolling song lists and album grids takes far less CPU, so long libraries scroll more smoothly.
- Covers appear sooner and cost far less CPU while you scroll albums, songs and Home, most of all with large cover art in a local library.
- Covers download at the size they are drawn, Sonora uses less memory on a large library, and it stops redrawing while paused.
- The first scan of a large local library writes its cache many times faster.

### Fixed

- Spotify plays again on Premium accounts that Sonora mistook for free ones.
- A Spotify account without Premium, or a Tidal account without a subscription, now says so once and links to the plans, instead of failing every song.
- Unreleased Spotify, Apple Music and Deezer tracks stay visible without interrupting playback or entering the queue or favorites.
- YouTube Music songs that said "could not be played" or stopped about a minute in play through again.
- Pinned playlists, albums and artists in the sidebar show their current cover and name, where they used to keep the ones they had when pinned.
- Lyrics load for songs whose whole title is in brackets, such as (Interlude).
- With Offline as the provider, an artist's menu and page have the favorite heart again.
- With Soloist on Windows and the output set to System default, Spotify moves to the new device when the Windows default output changes.
- Skipping quickly through Spotify songs no longer gets stuck on "Spotify is limiting playback".
- A local song's menu no longer offers Start radio, which only played that one song.
- Import playlist… opens M3U and M3U8 files again on Windows and Linux, and Playlist from folder… turns a folder of music into a playlist.
- Clicks no longer go missing after resizing the window on Hyprland, or while any key is held down.
- On macOS, Now Playing keeps the same position as the seek bar after you seek in Sonora.
- The Czech, Korean and Indonesian translations are complete again, including radio stations and New Releases.
- Liking, pinning or downloading songs on a large library no longer makes the app stutter.
- Typing in search no longer stutters on large libraries.
- Ctrl-A, or Cmd-A on a Mac, no longer freezes a long song list.
- Lyrics are ranked in the background, so loading them no longer stalls the window.
- Unsynced lyrics no longer show LRC header tags such as `[ar: …]` and `[ti: …]`, and LRCLIB songs marked only `[Instrumental]` show as instrumental.
- A lyric line wraps after a hyphen between two words instead of running off the edge.
- A local song's details page shows its own embedded cover instead of the cover of the first song on its album.
- Holding the account button opens the full account menu, and a held menu no longer rises a second time when you let go.
- Turning on Blur UI no longer pushes the player bar and the lyrics in the side panel down.
- A long held word in karaoke lyrics now grows smoothly instead of its letters jumping a pixel at a time.
- Songs played through Soloist are scrobbled to Last.fm, ListenBrainz and the other linked services.
- Karaoke lyrics keep their other rows and letters still as the fill moves on, and a held word glows more often, lighting up along with the fill, in the side panel too.
- A Plex server's dashboard follows a playing song's progress, so scrobblers that watch the server count plays from Sonora.
- With repeat off, the queue of an album or playlist playing through Soloist or another Spotify device ends with its last song instead of listing the whole collection a second time.
- Deezer favorites past the first 2000 show up under Songs, and their songs have a filled heart everywhere.
- Songs played from YouTube Music show up in your YouTube Music history and count towards your Recap.
- YouTube Music goes through a SOCKS proxy set in `ALL_PROXY`, `HTTPS_PROXY` or `HTTP_PROXY` too, instead of failing to load.
- An internet radio station plays for as long as you listen, where it used to stop after a few hours.
- A song paused in its last seconds with nothing queued after it plays on when you resume it, instead of staying stuck.

## [0.51.1] - 2026-12-01

### Added

- Lyrics files exported from Apple Music with `v1:` and `v2:` singer tags and `[bg: …]` lines show their duets and background vocals.
- Use Sonora in Catalan by choosing Català under Settings → General → Language.
- Use Sonora in Persian by choosing فارسی under Settings → General → Language.
- Hold any menu button, drag onto an item and release to pick it in one gesture. Held, the account button lists every connected service and server to switch to.
- Albums that span more than one disc show a heading over each disc, and each disc counts its songs from 1.
- Import playlist or folder turns a whole folder of your music, subfolders included, into a new local playlist, so a library sorted into folders can be played folder by folder.
- Sort songs, albums, playlists and artists by the # column.
- Credit a local album to more than one album artist in Edit tags.
- Page Up and Page Down walk a list a screenful at a time, gliding to the row they land on, and hold Shift to take every row along the way.
- Home and End walk a list to its first and last song, Cmd-Up and Cmd-Down on a Mac, and hold Shift to take every row in between.
- Ctrl-A, or Cmd-A on a Mac, picks every song the list shows, from anywhere on the page.
- While the page search is open, the arrow and page keys walk what it found and Enter plays the song they land on, with the query still there to be typed into.
- Shift-Enter in search or the command palette adds the picked song to the queue instead of playing it.
- Settings → About credits everyone who contributed to Sonora, with the faces of the latest contributors and a link to the full list on GitHub.

### Changed

- Lyrics saved before this update are cleared and looked up again when a song plays.
- Refresh on a local library page picks up tags edited in other apps, unless a music folder is on network storage.
- Settings → Music folders has Update metadata, which reads again only the songs whose Date Modified changed, beside a full Rescan.
- Sonora is fully translated into every language it ships, with outdated strings brought up to date and long labels shortened to fit.
- Plex downloads are now ordinary audio files named after the artist and title, which any other player opens. Downloads you already have are converted the next time you sign in, and Open downloads under Settings → Storage shows the folder.

### Fixed

- Apple Music artist pages open without waiting for your whole album library to be read.
- The stable and nightly Nix packages stay in sonora.cachix.org and download ready-built instead of compiling once the cache fills up.
- Long group names in Settings wrap onto a second line instead of running into the setting beside them.
- Seeking into the last seconds of a song no longer leaves the next one stuck silent.
- Sorting a long playlist or album by a column no longer holds the app up for most of a second.
- Apple Music playlists show how many songs they have instead of 0.
- While Spotify plays through Soloist, skipping, picking a song, seeking and dragging the volume take effect on screen at once, and the Sessions menu no longer lists Soloist as a device.
- The built-in themes are easier to read, and toast icons no longer wash out on Catppuccin Latte, Gruvbox Light, Rosé Pine Dawn and Solarized Light.
- Deezer albums with more than 25 songs show every song instead of only the first 25.
- Offline can be picked as the provider Sonora starts with.
- On Ubuntu 24.04, Linux Mint 22 and other distributions with an older Flatpak, the Flatpak keeps running in the tray when its window closes, and media controls and keeping the screen awake work again.
- Rescanning local music or editing a song's tags no longer warns about every playlist song or favorite whose file you deleted.
- A warning with a long list of problems stops after a few lines instead of running off the top of the window, and the full list goes to the log.
- MP3 files with large cover art embedded in their tags play again instead of failing to load.
- Resizing a column changes only the two columns beside the edge you drag, and Length keeps its width when the window resizes.
- The arrow keys walk on from the song that is playing, instead of jumping to the top or the bottom of the list.
- On a page with a header above the list, such as an album or a playlist, the arrow keys no longer let the selected song walk off the bottom of the window.
- Next skips past the last song of a playlist when Repeat All is on.
- Resetting the queue keeps a song you queued by hand playing and picks the collection up after the last of its songs that already played.
- Local songs titled only with symbols or emoji, such as `☆♥`, load their lyrics again.
- The repeat shortcut cycles through off, Repeat All and Repeat One, like the player bar button.

## [0.51.0] - 2026-11-28

### Added

- On Navidrome 0.58 and later, limit Sonora to several libraries at once by ticking them in Manage accounts → Library.
- Keep several Subsonic, Jellyfin and Plex servers side by side, each with its own library, downloads and queue. Add another and switch between them from the arrow on the service's card in Manage accounts or from the account menu.
- Lyrics without timing scroll on their own over the length of the song, so the last line shows ten seconds before it ends. Scroll them yourself and they carry on from there at the same pace until you press the follow button. Turn it off under Settings → Lyrics → Auto-scroll plain lyrics.
- Search finds your local files while you are signed in to a streaming service, and marks each local song, album, playlist and artist with the same badge as the library.
- Plex is a new provider. Sign in with your Plex account and play, search, rate, make playlists, start song radio and read lyrics from your own Plex Media Server.
- Settings → Player bar has an Island option that floats the player bar as a rounded pill over the page, on wide windows only or whenever it fits, in the middle of the page or of the window. Every layout keeps it low with a thin progress line that opens with both times under the pointer, and it holds still while the pointer is on it, so its buttons stay put as a sidebar opens. While it is on, Compact gives way to Classic, since the island is as low already.
- The Minimal player bar layout puts the song over a thin progress line, and resting the pointer on the line opens it with both times.
- In a Jam or a Session, the player shows the face of whoever queued the song playing now, and the Members panel rings them.
- The Albums tab filters by track count, so you can leave out singles and EPs or keep only long albums.
- The Playlists tab filters by track count too, so you can hide short playlists or keep only long ones.
- The AUR, Nix and Homebrew packages install tab completion for the `sonora` command in bash, zsh and fish, and Homebrew puts `sonora` on your PATH.
- Settings → About has a Check for updates button that tells you in a toast whether a newer Sonora is out, and shows when Sonora last checked.
- Sonora scrobbles to teal.fm. Connect it under Settings → Integrations with your Bluesky or other ATProto handle and an app password, and teal.fm also shows what you are playing right now. Sonora finds each song on MusicBrainz, so teal.fm shows its cover and links it to the song, album and artist.
- Scrobbles made offline or while Last.fm, Libre.fm, ListenBrainz, Maloja or teal.fm is down are kept and sent once the service can be reached again, even after a restart.
- `sonora add --at N` and the control socket place a search hit or a link at a chosen position in the queue, with 1 playing next.
- `sonora queue remove`, `queue move` and `queue clear` edit the play order from the command line and the control socket, addressing rows by the id shown in `sonora queue --json`.
- Start a radio from a playlist, album or artist through its menu, on every service that has song radio. It keeps going with songs like the ones in it.
- Song details show more track metadata, including release dates, tempo, moods and ISRCs. Song details and track tables distinguish genres from tags.
- Spotify artist pages show follower counts and Appears On releases, and album pages show related albums and artists where available.
- The fullscreen player has the Sessions button at the left of its controls on wide windows too, across from the volume.
- Cast YouTube Music to a TV or speaker with YouTube on your network from the devices menu. It keeps playing after you close Sonora or your laptop, and you can still pause, skip and seek from Sonora. A speaker plays only while you are signed in.
- `sonora playlist list`, `create`, `rename`, `public`, `add`, `remove` and `delete` manage playlists from the command line and the control socket.
- Smart shuffle switched on in the Spotify app plays its recommended songs on Sonora through Spotify Connect, each marked with a sparkle in the queue and the player bar.
- Continue offline on the sign-in screen, or pick Offline in Settings → Streaming services, to play only your music folders without a streaming account.
- Playlists, favorites and play history stay with a local song when its file moves within your music folders.
- `"traffic_light_reversed": true` under `appearance` in settings.json swaps minimise and maximise in the traffic light window controls, so on the right they read minimise, maximise, close like the plain ones.
- Sonora connects through a SOCKS proxy set in `ALL_PROXY`, `HTTPS_PROXY` or `HTTP_PROXY`, instead of every request failing.
- Copy the full lyrics from the song details page.

### Changed

- The app icon has thicker lines, so it reads better in the Dock, taskbar and tray.
- Song lists follow the text size, rows and covers both, so a smaller text fits more songs on screen and a larger one gives them room.
- Downloaded playlists stay in step with the service. Songs added to one, here or anywhere else, download in the background when Sonora starts, right after you add or like them in Sonora, and every hour, and songs taken out of it lose their download.
- Song lists show each song's artists under its title, on an album only where they differ from the album's. Turn the Artist column back on from the column header, and pick a row height under Settings → Appearance.
- Right-click an artist or album name in a song list to open its own menu, or drag it to the sidebar to pin it.
- The macOS app is signed and notarized by Apple, so it opens on the first try without the Terminal workaround.
- Traffic light controls left settings, while `traffic_light_controls` in settings.json keeps them.
- Window corners left settings, while `window_rounding` in settings.json keeps them.
- Sonora does less rendering work while you scroll through songs or use the equalizer.
- YouTube Music comes first in the list of streaming services, and its row says it also works as a guest.
- Settings use much less CPU while the Now playing or Lyrics preview is on screen.
- The fullscreen player uses less CPU while it is open, most of all while paused.
- Sonora uses less CPU while music plays in the background.
- Word-synced lyrics move like Apple Music: each word lifts gently as it is sung, and long held syllables glow and swell a little before settling back.
- Seeking far ahead in a song that is still downloading plays from there in a second or two on Deezer, YouTube Music, Subsonic, Navidrome and Jellyfin, as it already did on Tidal.
- Home on Subsonic and Navidrome servers labels the albums added to the server most recently as Recently added and adds a Newest releases shelf ordered by release year.
- The Brazilian Portuguese translation is complete again, including sessions, smart playlists and audio settings.
- Removing songs, albums, artists or playlists from your library, songs from a playlist, or plays from your history happens at once without asking. Undo on the toast puts them back.
- Last.fm, Libre.fm, ListenBrainz and Maloja sign-ins are kept with your other account sign-ins instead of in settings.json, so the settings file is safe to share. Linked accounts move over on their own.
- The streaming service and scrobbler in use are outlined in your theme's colour in Settings, with only their logo in the service's own colour.
- Starting a song from Liked Songs or another big collection in a Sonora Session shows the others only the next 20 songs of it, and more as they play, along with everything you queued yourself.
- Switching to another service from the account menu opens your startup page instead of leaving you on a page of the previous service.
- The account menu lists Guest mode next to your services so you can switch to it from there, and Manage accounts opens a page of its own for signing in and out, which Settings now links to instead of listing every service.
- In a narrow window the fullscreen player keeps its controls where the player bar has them, so nothing jumps as it opens or closes. On the cover view the bar's cover flies up into the big one and the title slides into its place, and the view switcher floats above the controls again.
- In a narrow window the player bar folds the volume into the mute button, which raises a slider on hover, so the seek bar has more room.
- Switching the right sidebar between the queue, lyrics and members fades the new one in the way moving to another page does.
- A song that fails because the server never answered says it timed out and asks you to check your connection, instead of only saying it could not be played.
- Last.fm scrobbling warns you when Last.fm refuses your API key, which from 1 December 2026 happens to every key whose account has no Last.fm Pro, and Settings says so before you connect.
- Toasts color their icon by what happened, red for a failure and green for a success, and the update card in the top left looks like a larger toast that drops in, shows download progress and fades away when closed.
- The Play button on artist, album and playlist pages has a filled icon and the same space on both sides.
- Korean text is drawn in Pretendard, which ships with Sonora, instead of whichever Korean font the system picks, such as Malgun Gothic on Windows.
- The page lies on a rounded sheet set apart from the sidebars, the title bar and the player bar, which now share one colour.
- The sidebar fades out under the title bar as you scroll it, and above the player bar when the player bar is not transparent.
- The volume icon switches at once as you change the volume, instead of popping on every step.
- Sonora renews the Spotify sign-in automatically and keeps Soloist paired when you sign out.
- Spotify Browse focuses on music. Home, Browse, large playlists, artist discographies and wide Search can show results as they load.
- Reopening a Spotify playlist or Browse category fetches its latest contents.
- Built-in Spotify playback can reuse cached tracks for offline downloads. Spotify downloads adjust their pace when the service asks them to slow down, and the downloads list counts down to when they go on.
- Scrollbars fade in as you scroll and fade out once you stop, instead of popping in and out.
- The settings search suggests matching settings in a panel under the field as you type, like the Search page does. Pick one with the arrow keys or a click to jump to it and light it up for a moment, or press Enter to list every match.
- Settings name each group of options in a column beside it, with a thin line between groups instead of headings and wide gaps.
- Window frame, animation and sidebar options moved from General to Appearance, and Page width left settings while settings.json keeps it.
- Font and text size share one row, and blur, the ambient background and its motion are toggles in one row each.
- Streaming services are cards in two columns, and the row that opens them shows the logo of every service, the one in use in colour.
- Now playing settings stand beside their live preview, with the visualizer style in a short menu instead of picture cards.
- The Discord status is changed right on its preview: click the name, the badge or a button, and the other options are toggles under it.
- A setting's description waits behind an info mark next to its name and shows the moment you point at it, and settings Soloist keeps to local files carry a red mark instead.
- Scrobbling services are cards with each service's logo, like the streaming services.
- Throttle inactive window steps through its frame caps with minus and plus, and About shows the team as one row of avatars.
- Toasts move on springs: they glide into the pile, a toast you let go of after a short swipe slides back, and a flicked one flies off at the speed you threw it.
- Apple Music lyrics credit lrc.red, the service they come from, with a link to its site under the lyrics.
- The queue sidebar no longer redraws while a song plays, which lowers CPU use with it open.
- Karaoke lyrics, the fullscreen player and scrolling long lists use less CPU.
- Guest mode for YouTube Music is in its sign-in dialog, next to signing in and connecting manually.
- Favoriting an Apple Music song or album adds it to your library, as the Apple Music app does.

### Fixed

- Pinned playlists, albums and artists stay in the sidebar when Sonora starts without a connection, so your downloads can be opened and played offline.
- A Sonora Session on Subsonic, Jellyfin or Plex no longer shares your server's address, or the sign-in of a Subsonic or Plex server, with the session server and the other members. Everyone in the session sees covers loaded through their own account instead.
- On Windows, the media overlay no longer shows the previous song's cover next to the new song while its own cover loads.
- Apple Music libraries, favorites and playlists with more than 4,000 songs load in full, instead of stopping at the first 4,000.
- On Windows, a scrollbar no longer gets stuck so the mouse wheel jumps back to one spot, and with the wheel set to scroll one screen at a time it moves a screen per notch instead of to the far end.
- In the Flatpak on a desktop with no keyring, downloads finish and played tracks are cached, instead of every download failing.
- 32-bit FLAC files play, from your own folders and from Subsonic servers, instead of failing to load.
- Playing from a playlist on Apple Music puts the playlist in Recently Played on your other devices, instead of each song's album.
- The `sonora` command controls Sonora on Windows, instead of saying Sonora is not running while it is.
- Skipping ahead in a song no longer counts toward its scrobble, so a song is scrobbled only once you have actually listened to half of it or four minutes.
- The page's frame and the sidebar's edge fade with the window's opacity instead of staying bright on a see-through window.
- The player bar draws the same at every window height under fractional display scaling, instead of its seek line and times shifting by a pixel as you resize.
- The Italian and Korean translations are complete, so no screen falls back to English.
- Japanese, Chinese and Korean text on Linux is drawn at the weight the rest of the interface uses, instead of looking bold everywhere.
- Opening the font or language picker in Settings no longer crashes while keyboard focus moves to its search field.
- An Apple Music album you took out of your library can be added back from its menu, and pinning it from its page no longer fails.
- Removing a YouTube Music favorite you liked as a music video now takes it out of your likes, instead of the heart filling again on the next reload.
- When the sleep timer stops playback at the end of a song, the player no longer shows the next song as playing.
- YouTube Music tracks start right away again for a signed-in account, in the 256 kbps stream on Premium, instead of waiting several seconds or failing with "could not be played".
- Interrupted or failed app updates, Soloist installs, theme saves and offline downloads no longer leave partial files behind.
- Liking, saving or creating a playlist as a YouTube Music guest now asks you to sign in, with a button that takes you there, instead of saying the change could not be saved.
- Playback handed to Sonora through Spotify Connect starts at once, and the rest of its queue fills in as it loads.
- Opening a menu no longer thickens the haze under the Settings header, so the page scrolling beneath it looks the same with the menu open as without.
- A dropdown in Settings resizes to a newly picked option without shaking: its arrow and edge stay in place, and its text no longer jumps up and down.
- The YouTube Music sign-in window on NixOS without GNOME lays Google's page out properly instead of squeezing it into a narrow column of broken text.
- Playing on an output set to 44.1 kHz no longer keeps a CPU core busy, which made audio stutter on slower laptops.
- On Windows, changing the output device's format in the system sound settings moves Sonora to the new sample rate within a second, even while nothing plays, instead of only after a restart.
- The playback buttons in the Windows taskbar preview are sharper, with bolder skip icons that follow the display scale.
- Removing a single track from history or a playlist shows a translated menu label again.
- Once the fullscreen player hides the cursor, nothing under it stays highlighted, and a click brings the cursor and controls back instead of jumping to the lyric line or link beneath it.
- With a light theme, the rest of the app no longer turns dark while the fullscreen player opens or closes.
- Searching YouTube Music no longer fills the account's YouTube search history with every half-typed query.
- Repeat All starts a playlist over even when its last songs are unavailable, instead of stopping at the end.
- Spotify and Deezer albums that span more than one disc number their songs by disc, as in 1.12 and 2.1, instead of counting straight through.
- Closing the fullscreen player in a narrow window no longer leaves the player bar without its cover for a moment.
- The play button on a pinned Liked Songs starts your liked songs instead of doing nothing.
- Apple Music songs on networks that cannot reach some of Apple's playback servers start after a short pause instead of failing to play after 40 seconds.
- Previous goes back to the last song again when SponsorBlock skips the opening of a YouTube Music track, instead of starting the same track over.
- Seeking many times in a row, with the arrow keys or while a song is still starting, lands once on the last position instead of the song jumping on by itself afterwards.
- Synced lyrics catch up right away when the playing song turns out to be somewhere other than where Sonora showed it, as could happen with Spotify through Soloist after launch or a song change, instead of standing still until you click a line.
- Spotify's other apps show what plays next while Soloist plays an album or playlist, instead of an empty queue.
- In a Sonora Session, a song change no longer sends the new song to where the last one was, or rocks playback back and forth for a few seconds.
- In a Sonora Session, songs you queue by hand stay in the queue as yours when others skip or change the queue, instead of turning into part of the playlist.
- Moving the pointer over the fullscreen player brings its controls back even when the window is not focused.
- TIDAL artist pages show a release once when TIDAL lists a clean and an explicit version of it, as TIDAL's own app does.
- TIDAL genres such as Pop or R&B / Soul show once in Browse instead of twice.
- Space pauses and resumes right after you click to play something on the search page, instead of typing a space into the search field.
- Escape closes the search suggestions and leaves the search field in one press.
- Sonora keeps your Spotify API key out of the process list whenever Soloist 1.4.0 or newer can store it.
- Highlighted menu entries round their corners in step with the menu's own, instead of half a pixel sharper.
- Holding down the heart or another button on a song no longer tints the frosted column headers above it with the row's color.
- A see-through window keeps its theme: the sidebars and bars stay their own colour beside the page, and buttons and the player bar no longer change shade the moment opacity drops below 100%.
- The bottom edge of the fullscreen player no longer lets the desktop show through on a see-through window with the ambient background.
- Opening and closing the fullscreen player on a see-through window no longer turns the window clearer halfway through, and the blur under its controls fades in instead of snapping on.
- A transparent player bar stays readable on a see-through window at any opacity: what scrolls under it shows only as a soft glow of its colours, and the bar lets the desktop through as much as the page does.
- Play, pause and volume on another device show at once, and the volume slider no longer jumps back and replays your drag while the device catches up. A drag sets the device's volume once you let go.
- Playing an album, playlist or radio while a cast device or another Jellyfin session has playback plays the songs after it there too, instead of only the one you picked.
- Your Discord status shows what plays on another Jellyfin session, instead of hiding with Hide during Spotify Connect or showing the song paused here.
- When a queue ends without repeat, its last song moves to history instead of staying as now playing. Play button starts the queue over and Previous button brings that song back.
- A song whose tags changed shows its new title and artist in the player, queue and lyrics after a rescan.
- Songs in a music folder that is unavailable stay listed, and Sonora tells you which files it could not read.
- The − and + buttons beside sample rate, buffer, font size and lyrics size stay in place while you step through values.
- On Linux, "Continue with Google" and the other buttons of a sign-in page that open a window of their own now open it instead of doing nothing.
- With Soloist off, you can seek ahead in Spotify tracks while they download.
- Spotify Connect follows Soloist playback and queue changes, keeps your position when switching players, and lets you jump to a specific queue entry on another device, including duplicates. Shuffled albums and playlists keep their context.
- Spotify Home credits Liked Songs to your account and marks the playlist playing on the active device.
- Spotify sidebar pins can include items outside the main library. Deleting a playlist no longer reports a false failure, and a Jam stays visible if ending or leaving it fails.
- Album covers stay visible while higher-resolution artwork loads, and Sonora cleans up its instance socket on normal exit on Unix.
- The left sidebar's scrollbar can be dragged and clicked again.

## [0.50.3] - 2026-11-20

### Changed

- Word-synced lyrics are shown ahead of line-synced ones by default again, whichever source has them. Turn Prioritize word-synced lyrics off in Lyrics sources to let the source order decide.
- The Nix package builds on a Mac without Xcode, and an Apple silicon Mac downloads it from the binary cache instead of compiling it.

### Fixed

- Your YouTube Music library lists every artist you follow, not only the first couple dozen.
- A queue that mixes your own files with streaming songs plays the song it moves on to, instead of carrying on with an earlier local file while the player sits still.
- Apple Music songs matched from your own files show up in Library and play again after Apple pulls or stops streaming the catalog version they matched.
- Two copies of one Apple Music song in your library stay separate songs instead of merging into one.
- The heart in the player favorites the song playing on another Spotify Connect device, so it no longer saves a song this computer played earlier.
- When songs of one Navidrome or Subsonic album carry their own covers, the fullscreen player and the system media controls show each song's own cover.
- The nightly update channel finds new nightly builds again. A nightly installed before November 19 does not see them, so install the latest nightly by hand once.

## [0.50.2] - 2026-11-18

### Added

- Click the tray icon on Linux to show Sonora's window, or to hide it into the tray when it is open.
- Choose Wide under Settings, Appearance, Page width to let pages fill a large window again instead of staying centred.
- Sonora downloads new versions in the background and installs them the next time it starts, on Windows, macOS and the AppImage. Turn this off under Settings, About, Install updates automatically.
- Go back and forward with the side buttons of your mouse or a touchpad swipe on Windows.

### Fixed

- Music keeps playing smoothly on Windows while another program keeps the processor busy, without raising Sonora's priority in Task Manager.
- The fullscreen player counts down the time left when Show time left is on, as the player bar does.
- Clicking a song or other suggestion under the search page field opens it again instead of just closing the list.
- Your own YouTube Music playlists keep your name as their creator on the playlist page, as they do in your library.
- Skipping songs in a Spotify album or playlist with Soloist plays the next song again, instead of a different one or a greyed-out next button.
- Play Next and Play Last work again with Soloist.
- Radio carries on with similar songs again after an album or playlist ends with Soloist.
- Picking a Deezer Family profile at sign-in switches to it instead of failing and staying on the account owner.
- Blur window stays available on Linux at 100% opacity, so a compositor that makes Sonora see-through, such as when it is unfocused, blurs the desktop behind it.
- Soloist plays again after Sonora crashed, instead of the leftover Soloist blocking every song.
- Repeat All goes back to the first song again with Soloist, instead of carrying on into other songs.
- The Turkish, Korean and Indonesian translations are complete again, so no screen falls back to English.

## [0.50.1] - 2026-11-17

### Added

- Create Navidrome smart playlists and edit their rules from the playlists menu.
- The quick search marks its first result as the one Enter acts on. Press Up off it, or Enter before results arrive, to open the search page for what you typed.
- On Windows, the taskbar hover preview and Alt+Tab show the song and artist that are playing.
- Turn off the playback progress shown on the Sonora taskbar button on Windows in Settings, to keep just the app icon.
- Sort songs, albums and artists from Navidrome, Subsonic or your local files by the day you liked them, from the sort menu or the new Date liked column.

### Fixed

- The account menu no longer lists YouTube Music when you are signed in elsewhere and only used guest mode before. Guest mode shows there under its own name while you use it.
- Clicking outside a text field takes the cursor out of it, so typing stops there.
- The Cut, Copy, Paste and Select all menu of the quick search field is drawn at the usual size.
- Moving through a track list with the arrow keys keeps the selected row above the player bar.
- The cover no longer stutters as it flies into or out of the fullscreen player, most noticeably on Macs.
- A local album shows the cover.jpg in its folder as its art, even when its first track has a different cover embedded.
- Apple Music no longer lists an album whose songs were all removed from your library as a blank album with no artist or cover.
- Long Opus and Ogg files from Navidrome, Subsonic or Jellyfin start playing right away instead of after the whole file has downloaded.
- Sorting your Apple Music songs by Date added puts your latest additions first instead of ordering them by title.
- Create a local playlist again while signed in to a streaming service, by picking Local files in the Create playlist dialog.
- Creating a playlist on Apple Music no longer fails with an error when Apple leaves the new playlist out of its answer.
- The Korean translation is complete, so no screen falls back to English any more.

## [0.50.0] - 2026-11-16

### Added

- Play the music on your own Jellyfin server, signed in with your password or Quick Connect, with favorites, playlists, instant mixes, downloads and word-synced lyrics from the server.
- Control Sonora from Jellyfin's apps and dashboard, and play on your other Jellyfin apps from the devices menu.
- Songs, albums and artists uploaded to your Apple Music library through iTunes or the Music app can now be browsed and played.
- Use Sonora in European Portuguese. A system set to Portuguese from Portugal picks it on its own.
- Use Sonora in Vietnamese. A system set to Vietnamese picks it on its own.
- Pick which Navidrome library a Subsonic account browses from the account's settings.
- Open the cover of an album or a playlist, or an artist's photo, from its page to see the original artwork full size, zoom in with the wheel or the buttons and drag it around.
- Press Ctrl+K (⌘K on macOS) anywhere to search. Enter plays a song right away, Ctrl+Enter opens its page, and the artist and album under a result open theirs.
- Click the tray icon on Windows to show Sonora's window, or to hide it when it is already open.
- Scrobble to your own ListenBrainz server or to multi-scrobbler by filling in the server address when you connect ListenBrainz.
- Name your Discord status after the album artist under Settings, Discord, Status name.
- Hover a cut-off track title in the player bar to read it in full.
- YouTube Music artist pages list the artist's music videos after their popular songs, and song search finds music videos too.
- Show a local file's own cover on the Discord status, uploaded for 3 hours like Subsonic covers. Turn it off under Settings, Discord.
- Pin your liked songs to the sidebar by right-clicking or dragging the cover on their page, and a Liked Songs pin on Spotify shows up there too.
- Show the time left in the song instead of its length in the player bar, under Settings, Player bar.
- `sonora queue` prints what played, what plays and what follows, and `sonora queue --json` gives the same queue to a script, without changing playback.
- `sonora lyrics` prints the lyrics of the current track with their times, and `sonora lyrics --json` also gives a script the line sung now and the next one.
- `sonora like` reads or changes whether the current track is a favorite.
- `sonora mute` reads or changes playback mute and restores the previous volume when unmuted.
- Rebind keyboard shortcuts under Settings, Keybinds, and give shuffle, repeat, the queue and lyrics shortcuts of their own.
- Move between the fields of a dialog with Tab and Shift+Tab.
- Up and Down change the volume, and Left and Right skip back or forward 5 seconds, unless a list, menu or text field is using the arrow keys.
- Use Sonora in Korean.
- Open a music folder in your file manager from Settings, Music folders.
- Library pages that list both local and streaming music mark local files with a file icon beside their names.
- Deezer plays in hi-res, up to 24-bit 192 kHz FLAC, on tracks that have it. Pick Hi-res under Settings, Playback.
- Tidal artist pages show how many people follow the artist, beside the listener count.
- See Sonora's similar tracks on your other Spotify devices under their recommended tracks, and Spotify's recommendations from another device apart from what is up next in Sonora.
- Opening a file from a file manager can now switch to the now playing view automatically, if enabled in Settings > General.
- Sonora supports drag-and-drop from other programs, like file managers, into the queue. The line shows the place in the queue where the files will land, the same one in-app drops use.
- See how much of the song is left on Sonora's taskbar button on Windows. The button fills as the song plays and turns yellow while it is paused.
- Browse Tidal's moods and decades from Explore after the genres, and open each one to see its shelves.
- Nightly builds show the commit they were built from beside the version under Settings, About.
- Skip sponsors, self-promotion and non-music sections on YouTube Music with SponsorBlock, with sections marked on the seek bar.
- Subsonic lyrics provider can now read OpenSubsonic's enhanced cueLine data for karaoke lyrics.
- Play or queue a local song, album, artist or playlist from the command line with `sonora play -s <name> --local`, or `add` and `play-next` with `--local`.
- Reorder the songs of a playlist you own by dragging them or with Alt+Up and Alt+Down.
- Pick the service Sonora opens with under Settings, General, or keep the one you used last.
- Set Sonora up on NixOS with the flake's NixOS module, next to the Home Manager one.

### Fixed

- Tag editing, deleting a track file and other dialogs opened from the fullscreen player now show over it, and so do toasts.
- The follow and return buttons on fullscreen lyrics and the queue stay sharp above the visualizer instead of under it.
- Resizing the window or a sidebar keeps the cards, rails and lyrics you were looking at in view on Home, provider pages, album and playlist pages and search, instead of jumping elsewhere.
- Signing in to a Deezer Family account asks which profile to use instead of always picking the account owner's, so each member sees their own playlists.
- `sonora like` waits for the provider to confirm a favorite change and reports if it fails.
- A song you favorite or unfavorite while the library is refreshing stays that way instead of flipping back.
- Unmuting now respects volume changes made on another device.
- The snap shows Sonora's tray icon instead of a generic placeholder.
- On Windows, playback no longer crackles when you open apps or browser tabs, and the buffer setting under Settings, Sound works again.
- Friends who join a Spotify Jam you host from Sonora hear the track you play instead of the first one of the album or playlist, see the same queue, and the songs they remove or move stay that way.
- Pausing while you host a Spotify Jam pauses it only for you, the way Spotify does: your friends keep listening, and resuming brings you back to where the Jam is.
- A friend editing the queue of your Spotify Jam no longer clears your listening history in Sonora.
- Seeking from another device while a track is still loading no longer leaves Sonora showing it as loading.
- The Flatpak shows your Discord status in Vesktop and in Discord installed from Flathub.
- Tracks queued from another Spotify app now appear in Sonora's queue and play when selected on that app while using Soloist.
- On Linux with WebKitGTK 2.54 or newer, signing in to Apple Music no longer fills all your memory and crashes Sonora before the sign-in page loads.
- Tidal artists with no portrait show the album cover Tidal draws them with, instead of an empty picture.
- Releases tagged with the label `[no label]` no longer show a copyright line crediting it.
- The fullscreen player's ambient background no longer leaves a light line along the right and bottom edges of the window.
- The ambient background in fullscreen uses far less GPU, so laptops with integrated graphics stay cooler.
- Unsynced lyrics in a `.lrc` file beside a song show in the lyrics panel, as embedded lyrics do.
- The Nix package runs Soloist on NixOS without nix-ld.
- Apple Music search no longer runs into "Too Many Requests" while you type.
- A page that cannot load says so in a plain sentence instead of the raw error, and a busy service asks you to wait a minute.
- A bare `sonora://` or `sonora://open` now brings Sonora to the front instead of showing an error toast.
- The Spotify Jams submenu no longer comes up already open the next time you open the Sessions menu.
- Pressing play on a pinned song from your local files now plays it instead of doing nothing.
- Subsonic genre pages list every album, song and artist of the genre instead of only some of them.
- YouTube Music playlists made before your account had a channel show up in Add to playlist and can be edited, renamed and deleted.
- On KDE Plasma the window stays blurred all over after it grows.
- Connecting an audio device Sonora cannot play to no longer leaks memory with PulseAudio.
- Menus opened from an album or playlist header keep their usual row height.

### Changed

- The sign-in screen lists every music service in one card over a softly lit backdrop, and a service with more than one way to sign in asks which one in a dialog.
- Dialogs dim the title bar along with the rest of the window, and Escape closes them wherever the keyboard focus is.
- Pressed buttons shrink alike whatever their width, so a wide button no longer squeezes much harder than a small one.
- Dialogs have roomier fields and full-height buttons, and the field you type in wears a soft ring.
- On a wide window pages stop growing at 1280 pixels and stay centred, while artist banners still reach the edges. Song tables then sit in a bordered frame like the one on artist pages.
- The fullscreen button now swaps in place when the fullscreen player opens or closes, instead of fading and zooming with it.
- Your accounts now open Settings, General, and the separate Providers tab is gone.
- Play buttons and menus say «Играть» in Russian and «Spielen» in German.
- Ctrl+F (⌘F on macOS) now opens search and / filters the page you are on, and shortcuts list Ctrl before Shift.
- Hovered rows share one fill in tables, cards and the sidebar, the softer one the sidebar used.
- History is now called Recents and shows in the sidebar right under Search. Hide it again under Settings, General, Sidebar entries. Settings, once added there, sits right under Recents.
- Recents keeps your last 5000 plays instead of 500.
- Search history now lists the songs, artists, albums and playlists you opened or played from a search instead of the words you typed, and it shows as soon as you open search or press Ctrl+K (⌘K on macOS).
- The track filter menu no longer offers "Playable only".
- The song title and artist in the player bar sit closer together.
- Section labels across the app, such as the settings group headings and Pinned in the sidebar, are no longer set in capitals.
- Local files sit beside your streaming library in Songs, Albums, Artists and Playlists, and the separate Local Music section is gone. Filter a page to Local only or Streaming only.
- Songs, Albums, Artists and Playlists are rows of their own in the sidebar under a Library heading, and the icon-only sidebar shows them as icons too.
- Import an M3U playlist from the Create playlist dialog, which replaces the import button in the Playlists toolbar.
- History and Settings moved from the sidebar to the account menu at the top right, which also switches between your connected services and opens Manage accounts. Add them back to the sidebar under Settings, General, Sidebar entries.
- Opening tracks from a file manager now starts the first one with no delay, then queues the rest.
- Date added sorts Apple Music, YouTube Music and local playlists in the order you added songs.
- Q and L show the queue and the lyrics by default, and in the fullscreen player they open its own panels instead of the sidebar behind it.

## [0.49.1] - 2026-11-13

### Changed

- Subsonic downloads are now ordinary audio files named after the artist and title, which any other player opens. Downloads you already have are converted the next time you sign in, and Open downloads under Settings, Storage shows the folder.
- Nix users pick the stable or nightly channel with `github:sonorahq/sonora/stable` or `github:sonorahq/sonora/nightly`, and both download ready-built from the sonora.cachix.org binary cache on x86_64 and aarch64 Linux. The flake no longer has `sonora-bin` or `sonora-src`.

## [0.49.0] - 2026-11-13

### Added

- Show your Subsonic server's own cover on the Discord status, uploaded for 3 hours. Turn it off under Settings, Discord.
- Open music links from the search field or send browser pages to Sonora with a bookmark.
- Open YouTube handle links on their artist pages.
- Preview music links in search suggestions and search by their titles or artist names.
- Choose which Now playing views show the visualizer: the artwork, the lyrics or the queue.
- Prioritize word-synced lyrics over the source order with a switch in Lyrics sources.
- Turn on a Genre column in song lists and sort by it, for local files, Subsonic servers and Apple Music.
- Play Spotify through Soloist, Spotify's own player, including lossless. Set it up under Settings, Playback.
- Blur the desktop behind a see-through window on Linux compositors that support it, such as KDE Plasma and niri.
- Tidal tracks show their bit depth or bit rate in the signal path.
- Keep plays from the signed-in provider out of Last.fm and the other linked services with a switch in Scrobbling, for accounts that already scrobble on their own.
- Sonora's app icon follows the dark, clear and tinted icon styles on macOS 26 and later.
- Drag songs into a new order in your own playlists on local files, Spotify and Subsonic servers, or move one with Alt+Up and Alt+Down.

### Changed

- When a track's own cover cannot be shown on the Discord status, Sonora looks it up on Deezer, then iTunes, then MusicBrainz, so an album one of them lacks, or a service your network blocks, no longer leaves the status without a cover. A different edition of the album, with another cover, is never shown in its place.
- Hover highlights fade out when the pointer leaves instead of cutting off.
- The player bar keeps its playback buttons and seek bar centred as the window narrows: the volume slider shrinks first and folds into a button with a slider that rises on hover only when space runs out.
- The left sidebar keeps its full width in narrower windows and folds to icons only when the page would get too cramped.
- In a narrow window the fullscreen player lays out its controls like the player bar, so the fullscreen button stays where it was.
- The album cover moves faster when opening and closing the fullscreen player.
- Accounts Spotify refuses to play on are offered the Soloist setup at launch and from the playback key error.
- Nightly updates reuse released executables after a stable release, so they become available sooner.
- Opening the fullscreen player flies the cover up from the player bar while the rest fades in.
- The fullscreen cover and controls slide aside when lyrics or the queue open, which fade into place, and back when they close.
- The fullscreen switch between the cover, lyrics and queue stays in the bottom right corner beside the leave button, so it no longer jumps out from under the pointer.
- Leaving the fullscreen player fades it out over the page below while the cover flies back down into the player bar, its corners easing between the two shapes.
- Buttons, cards and menu items shrink a little under a click and spring back on release.
- Turning Play to Pause slides the label into place and swaps the icons, while the button keeps its width.
- Menus and dialogs fade out as they close, the way they fade in.
- The visualizer draws the wave alone unless another style is chosen.
- The fullscreen visualizer rises from the bottom edge as it appears and sinks back as it goes.
- The play button swaps its play and pause icons with a pop, and the next and previous icons slide on like a belt when clicked.
- Play on a pinned or library card starts sooner, and its icon answers the click at once.
- Everyone in a Sonora Session now hears the same moment of a song to within a fraction of a second, and the end of a song is no longer cut short for some listeners when the session moves to the next one.

### Fixed

- Closing lyrics or the queue during its entrance no longer flashes the panel at full opacity.
- Dragging a card releases its pressed appearance, and play buttons keep their blur while cards or buttons are pressed.
- Fullscreen controls hide reliably after the pointer leaves, and pressed controls release when the window loses focus.
- Reduce redraw work when scrolling large Favorites collections.
- Song durations stay aligned when hovering over an artist's favorite songs.
- Reduce fullscreen visualizer redraws while keeping animation at up to 120 FPS.
- Mixed English and Japanese lyrics no longer show duplicate English romanizations or misplaced spaces inside parentheses.
- With Spotify, lyrics and the progress bar no longer run ahead of the music.
- The icon on the Your Library and History covers stays visible when the adaptive theme takes a dark colour from the playing cover.
- Lyrics in the sidebar keep their place after a long stay in the fullscreen player.

## [0.48.1] - 2026-11-08

### Changed

- Lyrics line spacing scales with the text size for a more balanced layout.
- Fullscreen controls start hiding after one second of inactivity, with the same smooth cover transition.

### Fixed

- M4A tracks on Subsonic servers start before downloading in full, including files with metadata at the end when the server supports byte ranges.
- Opening an artist's favorite songs no longer crashes when a song appears under the pointer.
- Back and forward buttons stay beside the sidebar toggle with enough space between them.
- App and tray icons stay sharp at more display scales, and Linux windows show the Sonora icon without desktop integration.
- Lyrics keep equal left and right insets at every window and text size.
- Apple Music lyrics can be found when the album has a different edition name in the lyrics catalogue.
- Lyrics sources retry when their cached answers cannot be shown, and newly found lyrics stay available after restarting.
- On macOS, Widevine is also found in registered browsers that have been renamed or moved.
- The queue names the album or playlist Now playing comes from when another device plays through Spotify Connect.

## [0.48.0] - 2026-11-07

### Added

- Drag the playing song from the player bar onto a playlist, Pinned or the queue.
- Play directly to hardware on macOS. Every output device is listed a second time under Direct
  to hardware, and picking one there keeps every other app off it.
- Turn on Match sample rate in the sound settings to have a Direct to hardware device follow
  each track's own sample rate on Linux and macOS.
- Genre pages on Subsonic and Navidrome show all of a genre's albums and songs along with credited
  artists, not only the first 50 albums.
- Swipe two fingers sideways on a touchpad to go back or forward a page.
- A quick flick on a touchpad under Wayland keeps the page scrolling for a moment after your fingers lift.
- An artist's page links to the songs of theirs you have in your Favorites, so you can see and play them together, and take one out with the X that appears when you point at it.
- Turn off Show lyrics in the lyrics settings to hide the lyrics buttons in the player bar and
  Now playing, and stop Sonora looking lyrics up.
- Drag the left sidebar's edge all the way in to fold it down to icons, with each name shown
  beside its icon on hover. Your Library and Local Music open a menu beside the folded sidebar
  that lists Songs, Albums, Artists and Playlists by name.
  Keep dragging to close it, and the toggle brings it back as it was. A narrowing window folds
  the sidebar to icons before hiding it.
- Right-click an album or a playlist and pick Go to album or Go to playlist to open its page.

### Changed

- Search lists the artists your service finds for what you typed, so an artist turns up even when none of their songs or albums do.
- The Members panel centres the faces, the count and the Session buttons, names you as You, and shows a person without a picture by their initial.
- The fullscreen background now folds the cover's colours into one another in slow soft waves instead of drifting blurred spots, and shows a strong second colour from the art.
- Tooltips open in the same place next to their button or title every time, instead of wherever the pointer stopped.
- On a narrow album or playlist page, Download, Like and Shuffle move into the More menu instead of running off the edge.
- The Play button at the top of a page reads Play or Pause and keeps its width, so the buttons beside it stay put.
- Hover a page title cut short by the window to read it in full.
- In fullscreen, the volume slider rises in and shows the level for as long as you point at it.
- Lyrics still to be sung and the artist name in fullscreen take on the colour behind them instead of a flat grey.
- The highlight on a hovered lyric line or instrumental break ends where its words or notes end, and spans the sheet when the line wraps.
- The title and artist in fullscreen carry a lighter shadow.
- Switching between the cover, lyrics and queue in fullscreen eases the new tab in the way settings pages do.
- Song, album, artist and playlist menus open with a row of buttons to like, add to the library, download and pin, filled in while they are on, and the download button shows how far a download has got. Playlists sit under Add to playlist, and a checked playlist takes the song out again.
- The device picker in the equalizer's device rules lists devices the way the output picker does, with sound card outputs grouped and Direct to hardware devices in their own submenu.
- A song's right-click menu lists Go to artist, Go to album, Go to song radio and View details directly again instead of under Go to.
- Quick picks from YouTube Music show every song YouTube suggests instead of the first 15.
- A YouTube Music artist page shows a blurred wash of the artist's portrait behind the header instead of the same picture twice.
- Search suggestions open without a heading above them.

### Fixed

- On macOS, scrolling and clicks no longer lag behind in fullscreen and with lyrics open.
- Horizontal card rows scroll all the way to the page edges, including album recommendations.
- Removing an Apple Music song or album from the library takes its like off right away, the way Apple does.
- Playing or shuffling an artist queues their songs beyond the Popular section, with popular songs first.
- YouTube Music no longer loses its refreshed sign-in cookies when several requests finish together.
- On Windows, the hidden YouTube playback page no longer shares cookies with the sign-in window.
- Local libraries no longer list macOS AppleDouble metadata files as songs.
- YouTube Music playlists made before the account had a channel show up in Add to playlist and can be edited.
- Text pasted on several lines, into a field or the Jam link, shows on one line instead of leaving the field blank.
- On Windows, playback no longer crackles while you open apps or browser tabs.
- Sonora no longer downloads every genre page at launch to find their pictures, so it uses far less memory with YouTube Music.
- Sonora starts faster again, since genres load when you first open Search instead of at launch.
- In fullscreen, the cover and title no longer jump a pixel at a time as the controls hide and come back.
- The lyrics scrollbar stays hidden while the lyrics scroll along with the song.
- The mute button in fullscreen no longer covers the volume slider with a tooltip.
- The visualizer falls all the way to the bottom when you pause or the music goes quiet, instead of holding its last levels.
- In fullscreen, the cover moves to its place in one step when you open lyrics or the queue, instead of sliding sideways first and dropping a moment later.
- The lyric being sung no longer breaks off its last word onto a line of its own at some window sizes.
- The highlighted row in search suggestions follows the panel's rounded corners instead of bulging into them.
- In fullscreen with the controls set to autohide, they no longer stay up after switching between
  the cover view and the lyrics or queue while the cursor rests inside the window.
- Opening Sonora with a paused song no longer keeps your computer from sleeping, and media
  controls show it as paused instead of playing.
- Fullscreen controls stay visible while you hover over the tabs after switching between lyrics and queue.
- Signing in to Apple Music without an active subscription shows a short error and a link to check the account in the browser.
- Lyrics that follow along with a song use less CPU by laying out only the lines near the screen.
- The visualizer falls as soon as you pause instead of holding still for a moment first.
- Pointing at the leave fullscreen button no longer highlights the queue rows behind it.
- The language and font pickers no longer show a check on the row you move to with the arrow keys.
- In fullscreen on macOS, the sidebar toggle on the left of the title bar sits as close to the edge as the one on the right.
- The log file you attach to a bug report and the error details in notifications no longer show sign-in tokens, your Subsonic or Navidrome login, your YouTube account name and email, or your home folder.
- Local albums show a cover.jpg or folder.jpg from their folder however its name is capitalised, from the album folder above a CD1 or Disc 2 folder, and as soon as you add or rename it.

## [0.47.0] - 2026-11-02

### Added

- Listen together on any streaming service with Sonora Session: start one from the Sessions button in the player bar, share its six-digit code, and everyone who joins hears the same song in step.
- `sonora session` starts, joins or leaves a Sonora Session from the command line.
- A Members panel, opened from the Sessions menu, lists who is in your Sonora Session or Spotify Jam and lets the host remove someone. An accent dot on the Sessions button shows one is under way, and while another Spotify device plays the button wears that device's icon.
- Hide the Sessions button, or run Sessions through a server of your own, from the Playback settings. Save keeps a server only once it answers, and a toast says how it went while the field turns red until a save goes through.
- An artist page shows the artist's banner behind its header, sharp at the top and blurring into
  the page under the name. Artists without a banner get a soft wash of their photo's colours.
- Local songs read word-by-word lyrics from a `.ttml` file beside them or from TTML in their
  lyrics tag.
- The Now playing preview in Appearance settings draws the visualizer style you pick.
- While anything downloads, the title bar shows how many songs are left, with a cross that cancels
  every download. Click it to see those songs under the album, playlist or pick that started
  them, and cancel any one download on its own.

### Changed

- The devices button in the player bar is now the Sessions button. It shows for every streaming service and sits evenly beside the lyrics and queue buttons.
- Spotify Jam controls sit together under a Spotify Jams submenu of the Sessions button, and the strip above the player bar is gone.
- A text field scrolls to keep the caret in sight, so long text is cut off on the side you are not typing.
- The tray menu and taskbar buttons follow the song of the Jam or device you are listening to.
- A song's right-click menu groups Artist, Album, Radio and Details under one Go to submenu.
- Sorting by Date added puts the songs you added most recently first.
- When a service signs you out, the toast says your session was invalidated and stays up with a Sign in button that opens the Providers settings.
- Starting a download shows a short toast instead of one that follows its progress.
- A long playlist starts downloading as soon as its first songs are listed.
- After Spotify refuses a burst of downloads, Sonora checks back every fifteen seconds without
  fetching a song first, and carries on as soon as Spotify allows it, so a big playlist finishes
  sooner.
- Shuffle mixes the songs you queued by hand in with the rest, so turning it off and on again
  reshuffles the whole queue.

### Fixed

- A song the service will not serve is skipped, so its album or playlist still finishes downloading
  and can be removed.
- The download mark on a song finishes filling and fades out smoothly again when the song lands.
- The header of an album, playlist or artist page no longer jumps when it finishes loading.
- The column header of an artist's popular songs no longer leaves a thin gap above it while scrolling.
- Resuming after a pause no longer plays a blip of the old position first after a seek or a reload.
- A `spotify://track/…` link opens that song, as `spotify:track:…` links already did.
- The system media controls show the length of every song, not 0 for songs whose length only
  arrives once they start playing.
- Dragging the volume slider no longer stutters or spikes CPU and GPU use.
- Leaving a Jam you joined works again.
- Screen readers read the Discord status preview in settings: its text, buttons and service badge.
- Songs you queue in a Jam show your name as the one who added them.
- A Jam's queue is no longer cleared when a song starts playing.
- Music no longer crackles when you open an app or a browser tab while it plays.

## [0.46.0] - 2026-10-31

### Added

- Control Sonora from a terminal or a script: `sonora toggle`, `next`, `current`, `search`,
  `play -s <song>` and more, listed by `sonora --help`.
- `sonora seek` takes a time such as `1:30`, or a step such as `+10` or `-10`, besides a percent.
- Drop a song onto a playlist you own or collaborate on in the sidebar to add it to that playlist.
- Hold Shift while dropping a song onto a sidebar playlist to move it out of its playlist or your
  favorites.
- Import an M3U or M3U8 playlist from the button or right-click menu on your local Playlists
  page, and export a local playlist from its right-click menu. Songs outside your library are
  left out, and an export saved beside your music lists it by relative path.
- `sonora watch` prints what plays on every change, one line of JSON each, for status bars.
- `sonora current` also says which provider plays, whether the song is liked and what it plays from.
- Typing in Search suggests songs, artists, albums and playlists under the field, and Enter or
  the new Search button opens the full results.
- Search keeps your recent searches and lists them when you click the empty field or press Down.
  Hover one and press its cross to remove it.
- Categories in Search show a cover on Apple Music, YouTube Music and Subsonic servers too.
- Install a theme from sonorahq.org/themes together with all its variants, such as light and dark.
- Change or remove the cover of a playlist you own from its new edit dialog, on Spotify, YouTube
  Music, Deezer, Tidal, Navidrome 0.61 or later and local files.
- Deezer's Home shows every section the Deezer web player shows, and its mixes, flows and
  channels open in Sonora.

### Changed

- Escape in a text field takes the cursor out of it. In Search the first Escape closes the
  suggestions and the second leaves the field.
- Best match is no longer repeated in the lists below it, and the arrow keys stop on it.
- Search results fade out under the search field as they scroll instead of being cut off.
- Quick picks on Home no longer shows your account name above its title.
- Apple Music's Home leads with Recently played again, and Recently added sits below the
  playlists Apple made for you.
- The lyrics source you rank higher now wins whenever it has synced lyrics, even when a source
  below it has them word by word.
- Notices, such as the one about a missing audio output, line their text and buttons up beside
  the icon, with the close button in the corner.

### Fixed

- Screen readers now read setting labels and their values, the streaming services list, track rows,
  lyrics, the queue, page headings and empty pages, and say which option is chosen, expanded or
  playing. Every switch, dropdown, slider and window button has a name.
- The translucent player bar and table headers no longer look much darker than the rest of a
  see-through window.
- Saving a Deezer album to your favorites, or removing it, no longer fails.
- Toasts show above an open dialog instead of behind it.
- Fullscreen lyrics over the ambient background stay readable with a theme from your themes
  folder, whose colours no longer apply there.
- Covers saved for the system media controls no longer fill Sonora's cache folder without limit,
  and playlist mosaics no longer leave old copies behind.
- Fullscreen shows Spotify covers at their original resolution, up to 2000 pixels, instead of
  300 pixels, and no longer waits on a blurry thumbnail while the cover loads.
- System media controls, Discord and album pages show Spotify covers at 640 pixels instead of 300.
- Lyrics that mark thousandths of a second with a colon, such as `[00:01:050]`, stay on time
  instead of running almost half a second late.

## [0.45.0] - 2026-10-27

### Added

- Nightly builds for every platform, plus `sonora-nightly-bin` on the AUR and a Nix flake ref.
- Choose between stable and nightly updates in Settings when Sonora updates itself.
- Sonora installed from the disk image or as an AppImage updates itself with one button.
- `sonora --version` prints the version.
- Apple Music Home now shows recently added library albums and playlists when available.
- The song details of a local file now show its release year, genres, label, language and composer
  from the file's tags.
- Install themes people share on sonorahq.org/themes with one click. Sonora shows a preview of
  the theme and asks before it adds it to your themes folder and switches to it.
- Explore community themes from Settings, Appearance, Theme.
- Delete a theme you added with the trash button on its card in Settings, Appearance, Theme.

### Changed

- When Spotify refuses to play on your account, a Why? button opens the FAQ explaining it.
- Right-click a list's column headers to show or hide columns. The Columns button is gone.

### Fixed

- Sonora now works with screen readers such as NVDA: buttons, lists, dialogs and settings
  announce their names and states instead of staying silent.
- Arabic, Hebrew and other right-to-left text reads in the right order on Windows.
- Right-to-left lyrics, descriptions and bios wrap between words and keep their reading order.
- Arabic and Hebrew lyrics sit against the right edge, and the karaoke highlight sweeps from there.
- The tails of letters such as ر and ز are no longer cut off at the bottom of titles.
- Typing Arabic or Hebrew in the search box puts the caret where it belongs.
- YouTube Music libraries with more than about two dozen playlists or albums now show all of
  them. A new playlist no longer drops out of Add to playlist after you sign in again.
- Album covers in the fullscreen player are sharper with YouTube Music, Subsonic, Spotify and
  Deezer.
- The layout previews under Settings, Player bar line up the cover, title and controls.
- Unsynced lyrics are brighter and a little larger, so they are easier to read.
- Refreshing your local library picks up songs added, moved or deleted since Sonora started.
- On macOS, fullscreen no longer has a grey bar across the top when the window corners are set to
  Rounded or Round.
- Dragging the volume slider uses less CPU and GPU.
- Romanized unsynced lyrics show each line's romanization under that line.
- Moving playback to or from another Spotify device keeps the queue, history, shuffle and repeat.
- Editing the queue from another Spotify device no longer restarts the song.
- Going back through the queue keeps replayed songs apart from the ones you queued.
- Spotify library, playlist and pin changes made elsewhere show up without a restart.
- Song-change notifications on Linux name the song instead of showing a blank label.
- A song with no lyrics found before is looked up again, so lyrics added to a service since then
  show up.

## [0.44.2] - 2026-10-25

### Fixed

- Playing YouTube Music videos and looking up lyrics no longer fills your YouTube search history
  with song names. Only what you search for yourself shows up there.
- The fullscreen visualizer keeps moving after a setting such as gapless playback restarts the
  audio, instead of freezing until Sonora is restarted.
- An album or playlist page shows Pause only when you are playing from that album or playlist,
  not whenever the current song happens to be on it. Pressing Play there starts it.
- YouTube Music tracks on an album with a numeric title, such as 17, show their real length
  instead of the album title read as seconds.
- Music sounds right again on 5.1 and 7.1 speakers. The left channel no longer plays from the
  centre speaker with the front left silent, because Sonora now plays in stereo and lets your
  system spread it across the speakers.
- Sign-ins no longer disappear when a cleaner app or the system empties the cache folder.
  Sonora now keeps them with its other data and moves existing ones there on the next launch.
- Switching your sound output, such as picking another default device from the Windows taskbar,
  no longer stops playback until Sonora is restarted.

## [0.44.1] - 2026-10-22

### Added

- Offline mode in Settings → Storage keeps Sonora to what you downloaded. Your library lists only
  downloaded songs, albums, playlists and the artists on them, and a page with nothing
  downloaded says you are offline, with a Go online button that turns the mode off. Turning it
  on stops streaming, downloads and lyrics lookups, and a downloaded song keeps playing. It
  stays on across restarts, and Sonora signs in again once you go online.
- Sonora keeps your previous preferences in `sonora.backup.json` beside `settings.json` each
  time you change them, so you can get them back if something goes wrong.

### Changed

- Every language Sonora ships is now translated in full, so downloads, the equalizer, Jam,
  scrobbling and the newer settings no longer show up in English.
- The download mark beside a song sits on a filled disc, and its ring fades once the download
  lands. The heart of a song you have not saved is dimmed to match.
- Sort and column menus only offer columns the list has something in, so an Apple Music
  playlist no longer offers to sort by a date added it does not have.
- Apple Music signs in about a second after launch instead of taking up to a minute, because
  Sonora now keeps the token it needs between launches.

### Fixed

- Saving preferences no longer risks leaving `settings.json` empty or cut short if Sonora closes
  during the save. If the file is already empty, changing a preference saves it again.
- Songs that cannot play right now, such as Apple Music downloads in offline mode, are greyed
  out and say why when you point at them. Picking one no longer swaps your queue while the
  previous song keeps playing.
- Album and playlist pages opened while Sonora is still signing in, and your library in offline
  mode, show placeholders while they load instead of an empty page or No matches.
- The player bar previews in Settings match the real player bar again, with square covers and
  the centered layout's scrubber.

## [0.44.0] - 2026-10-22

### Added

- Download songs, albums and playlists from Spotify, YouTube Music, Tidal, Deezer, Apple Music
  and your Subsonic server with the button beside the heart on album and playlist pages, or from
  any right-click menu. A ring beside each song shows how far its download has got. Downloads
  play with no connection at all, except Apple Music's, which start at once but still need a
  connection to play, and Sonora tells you so if you try without one. A Downloaded filter on every library page shows only what you saved.
- Sonora keeps the tracks you play from YouTube Music, Tidal, Deezer, Apple Music and your
  Subsonic server, up to 2 GB or whatever you set under Cache size, plus 1 GB from Spotify, so
  playing one again starts at once and downloads nothing. Downloads and kept tracks are locked to
  your computer and no other player can open them. Apple Music and Spotify still check your
  subscription each time a kept track plays. Turn it off with Keep played tracks in Settings →
  Playback, which also deletes them.
- A refresh button beside Back and Forward, or Ctrl+R (Cmd+R on macOS), loads the page you are
  on again from your server, so changes made in another app show up without restarting Sonora.
  The page shows its loading state until the fresh data arrives. Settings and search have no
  refresh button, since there is nothing on them to reload.
- The library, history, artist, genre and profile pages show placeholder rows and cards while
  they load, the way album pages already did.
- With Blur UI on, pages, lyrics, the queue and pinned items scroll beneath a frosted player bar.
  You can turn it off, and choose a Classic, Compact or Centered layout, in Settings → Appearance
  → Player bar. Centered puts the cover and playback buttons on the left, track details in the
  middle and a shorter progress bar below.
- You can pick a streaming quality for Tidal, Deezer, Spotify, YouTube Music and Apple Music in
  Settings → Playback → Streaming. Each level says what it streams as. Go as low as 48 kbps to
  save data, or choose Hi-res on Tidal for 24-bit FLAC. When your plan or a track has nothing at
  that level, Sonora plays the next one down.
- With a Subsonic or Navidrome server, you can pick the format and the highest bitrate tracks
  stream at in Settings → Playback → Streaming. MP3, Opus or AAC at 128 kbps uses far less
  data than lossless files on a metered connection.
- You can rank your lyrics sources by dragging them in Settings → Lyrics → Lyrics sources, and
  Sonora shows the lyrics of the highest one that has them. Word-by-word lyrics still come before
  line-synced ones, and line-synced before plain text, whichever source they come from.
- While you are signed in to Spotify, Sonora shows up in Spotify's device list, so your phone can
  pause, skip, seek, change the volume and start music in Sonora. Turn it off with Show as a
  Spotify device in Settings → Playback.
- A devices button in the player bar moves playback between Sonora and your other Spotify
  devices. While another device plays, the player bar and lyrics follow its song, and Sonora's
  controls and the songs you pick play there, the way Spotify's own apps do.
- Settings → Discord can hide Sonora's status while Spotify Connect plays, for when Discord
  already shows Spotify's own.
- While Show as a Spotify device is on, a song you like or unlike in Spotify's other apps
  updates its heart in Sonora right away, without a restart.
- While Show as a Spotify device is on, pick Join a Jam in the devices menu, paste a friend's
  link and confirm to join. A strip above the player bar shows who is in the Jam. Click their
  faces to see everyone and open their profiles.
- The devices menu can start a Jam, copy its link to share, and end it. Starting one shows a
  code others can scan to join. As host you can remove people from the list.
- You can undo clearing the queue or removing songs from it. Press Undo on the toast that
  appears.
- Adding a whole album, playlist or artist to the queue shows that it is on its way, and
  queueing several selected songs tells you how many went in.
- Sonora tells you when the sleep timer ends, when a radio cannot start, and when a file you
  opened with it cannot be played.
- You can undo taking songs, albums or artists out of your favorites or library, removing
  songs from a playlist, removing a playlist from your library, and unpinning. Press Undo on the
  toast that appears.
- You can undo removing a play from your history or a music folder.
- Copy link tells you it worked. Where there is no link to copy, the entry is greyed out and
  says why.
- Sonora tells you when a library scan you started has finished.
- On macOS, you can move back and forward through history by swiping left or right with two
  or three fingers, depending on your gesture preferences.
- Choose your audio output device in Settings → Playback → Devices. Sonora remembers it, plays on
  your system's default while it is disconnected, forgets it if it stops working, and shows the
  sample rate and buffer size it plays at, with a shortcut to your system's audio settings.
- On Linux, pick the sample rate Sonora plays at in Settings → Playback → Devices, from 32 kHz up
  to 192 kHz, with the − and + buttons beside it. Only rates your device offers are stepped through.
- Pick the buffer size Sonora hands your audio device, from 128 to 4096 frames, the same way. A
  bigger buffer stops crackles on a busy system, and a smaller one makes pause react faster.
- Tidal as a provider: sign in with a code on link.tidal.com, then play your favorites,
  playlists, mixes and search in up to 24-bit FLAC, whatever your plan includes.
- Navidrome and other Subsonic servers are a lyrics provider, so the lyrics a server holds, such
  as ones embedded in the files, show for its tracks.
- On Linux, Direct to hardware in the output picker plays straight to a sound card, past PipeWire
  or PulseAudio, for bit-perfect output.
- The equalizer is now fully parametric, on its own screen: shape up to 20 filters of eight
  kinds, keep several named profiles, and import an AutoEQ or Equalizer APO profile for your
  headphones from a file or the clipboard. You can export a profile the same way.
- The equalizer screen draws your filters' curve, with the preamp as a line across it. Drag a
  filter to move it, scroll over it to make it wider or narrower, double-click to add one and
  right-click to remove it. When the sound clips, the screen says by how much and can lower the
  preamp for you.
- The equalizer screen shows the spectrum of the music behind the curve, as it is before the
  equalizer, so you can see what you are shaping. Its scale on the right reads in dBFS.
- Give your headphones, DAC or speakers their own sound with device rules on the equalizer
  screen. When Sonora starts playing on that output, the equalizer switches to the preset or
  profile its rule names, and one rule can cover every other device.
- The equalizer screen can show the signal path: the track's format, what Sonora does to the
  sound, what it sends to your device, and whether that is bit-perfect or why not.
- Undo and redo your equalizer edits with the buttons next to the profile, or with Ctrl+Z and
  Ctrl+Shift+Z.
- Switch the equalizer's preset or profile straight from Settings → Sound. Each one shows a
  small drawing of its curve before its name.
- Each equalizer filter sits on one line with its switch, type, frequency, gain and Q. Point at
  a filter and its dot lights up on the graph, and the filter you pick on the graph is marked
  in the list.
- Bass and Treble sliders in the equalizer's Simple mode turn the low or high end up or down by
  as much as 12 dB on top of any preset or profile, without changing it. Sonora lowers the level
  to make room, so a boost never clips.
- New themes: Catppuccin (Latte, Frappé, Macchiato and Mocha), Rosé Pine (Main, Moon and Dawn),
  Gruvbox (Dark, Dark Hard, Light and Light Hard), Solarized (Dark and Light), Nord and Dracula.
  Pick one in Settings → Appearance.
- Your own themes can come in variants. Put the theme files in a folder inside the themes
  folder and they show up as one theme with a variant for each file.
- Sonora now opens Apple Music, YouTube Music, Deezer and Tidal links as well as Spotify ones,
  including Deezer's and Spotify's short links. A link to a service you are signed in to but not
  using switches to that service first. Sonora also handles `deezer://` and `tidal://` links, so
  "Open in app" on those websites can open Sonora.
- Opening a Spotify Jam link asks whether to join the Jam, even when it starts Sonora.
- A toast follows each album, playlist or set of songs you download, shows how far it has got
  and says when it is done or what failed. Dismiss it to cancel the download.

### Changed

- Open lyrics, album grids and long text cost less to draw, so scrolling keeps up with high
  refresh rate screens more often. The equalizer page redraws about half as often while music
  plays.
- The explicit filter on track lists now hides explicit songs instead of showing only them.
- Active shuffle and repeat show a dot beneath their icons in the player bar and fullscreen,
  so their state is visible without relying on color alone.
- Adaptive theme is off by default; saved preferences are preserved.
- Settings open on General the first time.
- Ambient motion remains visible but disabled when Ambient background is off, keeping its
  saved choice for when the background is enabled again.
- The setting that caps the frame rate while Sonora is in the background now lists plain FPS
  values.
- The Midnight, Forest, Ocean, Rose, Lavender and Amber themes are no longer built in. If you
  used one, Sonora saved it to your themes folder and keeps it selected, so nothing changes. The
  others can be copied from `themes/legacy` in Sonora's repository.
- Settings are regrouped into six tabs under the search field: General, Providers, Appearance,
  Lyrics, Playback and Integrations. The search finds any setting by name and takes you to it.
  Themes, icon packs, corners, the visualizer and streaming quality are picked from cards that
  show what you get.
- The equalizer, lyrics sources and music folders each have a page of their own inside
  settings, with a link back to the page they open from.
- With YouTube Music Premium, songs stream at 256 kbps instead of 128 kbps.
- An equalizer preset that boosts no longer distorts loud passages. Sonora lowers the level by
  the curve's highest boost, so the balance you chose is what you hear.
- The Prefer local lyrics switch is gone. Lyrics in a file's own tags now compete with the
  online providers, so synced lyrics found online beat plain ones in the file. Rank Local first
  to have it win when both are equally good.
- Toasts have a new look. New ones pile up in front of older ones, and pointing at the pile
  spreads it out and keeps every toast on screen until you move away. Drag a toast to the right
  to dismiss it.
- Sonora now plays at your device's own sample rate and converts each track to it with the
  higher-quality ardftsrc resampler, rather than switching the device's rate between tracks.
- When Apple Music tracks keep failing because the Widevine module Sonora found in your browser
  is out of date, Sonora says so and offers a button to the settings where you can download
  Google's copy.
- Covers in album grids, song lists and the queue start loading half a screen before they scroll
  into view, and a pulsing placeholder shows right away while one is still on its way.
- On Linux, the output picker lists your system's real outputs by the names your desktop gives
  them, and the one you choose is where Sonora plays. An output you picked before goes back to
  System default.

### Fixed

- A Spotify song you skip to, or seek back to the start of, now plays from the start instead of
  sometimes picking up seconds in.
- YouTube Music songs play to the end again instead of skipping after about a minute. YouTube
  stopped serving most songs to the guest stream and now wants a token for each song.
- While controlling another Spotify device, the volume slider follows that device and responds
  immediately to changes. Fullscreen shows its album art and hides the local audio visualizer.
- Spotify liked songs and saved albums now load for accounts with hundreds of playlists, instead
  of failing at startup while Sonora read every playlist at once.
- On macOS, the fullscreen player's controls hide again once you stop moving the pointer. A hand
  resting on the trackpad, or the pointer leaving the window over the seek bar, no longer keeps
  them on screen.
- Translucent menus and the player bar use a denser surface to keep text and controls readable
  over bright artwork underneath.
- Opening or resizing a sidebar no longer changes the player bar's responsive layout. It
  follows the width of the whole window.
- Low-bitrate HE-AAC files, in your local library or on a Subsonic server, play with their full
  sound. They used to play muffled, with everything above about 11 kHz missing.
- When the service you last used cannot sign back in at launch, Sonora switches to another
  service you are connected to, or to guest mode, and tells you, instead of sending you back to
  the sign-in page.
- The minimize, maximize and close buttons on Windows 10 show their icons again instead of empty
  boxes.
- On Windows, dragging the title bar, double-clicking it and the maximize button work every time
  again, including in the fullscreen player.
- Removing several playlists from your library at once no longer stops after the first one.
- Sonora now tells you when your settings could not be saved, or when downloading, installing
  or removing Widevine fails. Both used to fail without a word.
- Show on Discord works with Discord Canary on Linux, including the Flatpak and running it next
  to regular Discord.
- On Linux, Sonora no longer closes on its own after playing for a while.
- The Nix flake can build Sonora from source again, as `packages.<system>.sonora-src`.
  The default package is still the release binary.
- On Windows, Open log in Settings opens the log in Notepad while Sonora runs, and no
  console window flashes. Open theme folder no longer flashes one either.
- Ctrl+F (Cmd+F on macOS) opens the page's filter again after you close it with Escape or the
  close button, and the other shortcuts keep working.
- Pressing play and pause quickly several times in a row no longer leaves the music playing
  while Sonora shows it paused.
- Apple Music songs that Apple has re-released under a new id play again instead of showing as
  unavailable in your library and playlists.
- On Windows, maximizing Sonora on a monitor bigger than your main one fills the whole screen
  instead of stopping at the main monitor's size.
- Songs on YouTube Music and Apple Music no longer sometimes play with left and right swapped
  after you seek or pick up partway through.
- The fullscreen visualizer no longer mixes up the left and right channels after a mono track.
- On Linux, middle-clicking a text field such as the search box pastes the text you last
  selected in any app, and text you select in Sonora's fields can be middle-click pasted
  elsewhere. On GNOME it follows the middle-click paste switch in Tweaks.

## [0.43.0] - 2026-10-13

### Added

- On macOS, you can pick how rounded the window's corners are in Settings, using the corner
  sizes macOS gives its own windows. You can also hide the close, minimize and zoom buttons.
- Songs in your history show a heart when you hover them, so you can save one to your library
  straight from there.
- Ctrl and + or - make the text bigger or smaller, and Ctrl+0 puts it back to the default
  size. On macOS it is Cmd. The size is saved just like the one in Settings.

### Changed

- Autoplay of similar tracks is now on for new installs, so playback carries on with similar songs when a queue ends. You can still turn it off in the queue.
- Fullscreen lyrics grow with a large window, up to twice their size, so they no longer look
  small on a big screen. Small windows keep the size they had.
- On Windows, the minimize, maximize, restore and close buttons now use Windows' own icons, so
  they match other Windows apps.
- Sonora uses less memory while your Apple Music library loads at startup, and it no longer
  frees memory in the background every few seconds to stay small.
- On Linux, Sonora tells you when it cannot be heard because pipewire-alsa or pulseaudio-alsa
  is missing, or when browser sign-in needs webkit2gtk-4.1, and names what to install.
- Every notice in the corner, the update one included, has a Don't show again button. On the
  update notice it turns off Check for updates.

### Fixed

- YouTube Music and Apple Music artist pages now list the artist's whole discography instead
  of stopping at ten albums and ten singles, and Deezer artist pages no longer stop at 50.
- Apple Music artist pages now list the artist's live albums and compilations, which were
  missing even though they opened fine from search. Every edition of an album shows up too,
  such as the standard and deluxe releases side by side, newest first.
- Albums on YouTube Music and Deezer artist pages now name the artist, and a card with no
  artist to show no longer ends its line in a stray dot.
- Artist names on Apple Music album cards now open the artist, in search, charts, home, the
  library and on artist pages.
- Top songs on Apple Music charts now show and play as songs instead of album cards.
- The Appears on row of an artist page no longer sits flush against the Show all button.
- Dragging a track to the top of the queue now moves it whenever the drop line shows, even if
  you let go over the Up next heading or between two rows.
- Seeking in the last few seconds of a song now moves within that song, instead of jumping into
  the next one or doing nothing.
- The fullscreen controls blur away as they hide, instead of leaving the top of the seek bar cut
  off for the last moment.
- Signing in to Spotify on Windows on ARM no longer fails with "Spotify turned down the
  sign-in".
- Spotify and Deezer accounts now show profile picture in Settings instead of initials.
- Spotify playlists that someone else owns but lets you edit can now be edited in Sonora, so
  you can add and remove their songs.
- A song no longer gets stuck on plain lyrics because a lyrics source was down the first time
  it played. Sources that failed are asked again on the next play, and turning a source off
  no longer looks the song up again.

## [0.42.2] - 2026-10-07

### Added

- Press F11 or double-click the fullscreen view to make the window fill the whole screen. Turn on
  Use OS fullscreen in settings to have the fullscreen button do the same.
- AIFF files in a local library now show up and play, including `.aif` and `.aifc`. Opening one
  from the file manager works too.

### Fixed

- Sonora no longer freezes for a moment every second when your audio output cannot be opened.
  It waits quietly and picks the output up as soon as it works.
- The queue's "From" line and the pause button on album, playlist and artist cards and pins now
  follow the track that is playing, so an album you queue after another one shows as the source
  once it starts. When radio takes over, the queue names the song the radio comes from.
- On macOS, the title bar double-click action now follows System Settings instead of always zooming,
  and no longer fires when you double-click a button.
- YouTube Music tracks no longer skip to the next song at 1:04 when they start before Sonora
  has its YouTube token ready.
- Fullscreen shows a local song's own embedded cover instead of the cover of another song
  from the same album.

## [0.42.1] - 2026-10-02

### Added

- Add or remove individual artists with the + button in the local metadata editor.
  Each artist name stays intact, including commas, ampersands and featuring text.

### Changed

- Local tracks that have multiple artist tags now show each one as its own artist. Artist names
  that only differ in capitalization no longer create duplicate entries.
- The song title and artists in fullscreen have a soft shadow, and the visualizer stops short of
  them, so they stay readable over bright artwork and tall peaks.
- Wide blurs behind menus, lyrics and the fullscreen view look smoother and cost less to draw.
- Opening and closing fullscreen now animates in the same way as switching between pages,
  instead of cutting straight to the new view.
- Sonora uses about a third of the memory it did. On Linux it settles around 110 MiB instead of
  400 MiB.

### Fixed

- A long song title in fullscreen truncates instead of pushing the like button off the edge.
- Editing a local song's artists returns you to the artist list if the artist page you were
  viewing no longer has any songs.
- Scrolling through Home stays smooth as new shelves and their covers come into view.
- Deleting a playlist or removing it from your library also removes its sidebar pin. Going back
  no longer shows a stale copy of the playlist.
- With rounded window corners, fullscreen's background, visualizer and controls band follow the
  curve instead of filling the corners square. The top and bottom corners now match too.
- Songs and albums from a Subsonic server show their date added, and sorting by it works.
- Sliders open at their actual value instead of sitting slightly off until you hover them.

## [0.42.0] - 2026-09-29

### Added

- Sonora speaks Czech. Pick it in Language settings.
- Hovering a theme you cannot pick while the adaptive theme is on says why it is unavailable. The
  note appears as soon as you point at the theme and moves with the cursor.
- In guest mode, Show on startup greys out Songs, Albums, Artists and Playlists, which stay empty
  without an account, and says why when you hover them.
- Fullscreen opens on the tab you left it on, whether artwork, lyrics or queue, even after a
  restart.
- On Windows, Sonora shows up in Settings > Apps > Default apps, so you can make it the default
  player for your audio files and for spotify: links.

### Changed

- The French translation is complete, so no screen falls back to English any more.
- YouTube Music tracks start playing as soon as the first seconds arrive, instead of after the
  whole song has downloaded, so a slow connection no longer means a long wait before each song.
- Once the current track has finished downloading, Sonora starts downloading the next one in the
  queue, so skipping ahead or moving on to the next song starts at once.

### Fixed

- The local Songs page is titled Songs during the first library scan, rather than Favorites.
- Pressing play after a long pause no longer jumps to the next track a moment later. After a pause
  of five minutes or more, Sonora reloads the track where you left it.
- Settings and custom theme files saved on Windows with a byte order mark, as Notepad and
  PowerShell can save them, now load instead of being reported as broken.
- The Flatpak now offers the browser sign-in for YouTube, Apple Music and Deezer, and gets YouTube
  its proof-of-origin token. The next update pulls in the GNOME runtime to make this work.
- Pressing play on an album, playlist, artist or track no longer starts it over while it is loading,
  buffering after a seek, or waiting to resume from your last session. It pauses or resumes
  instead, and shows pause as soon as you press it, as the player bar already did.
- Narrowing the window with both sidebars open no longer brings the left sidebar back once the right
  one hides. The left one folds away first and stays folded until the window is wide again.
- Tracks you added to the queue no longer appear twice in it when you turn shuffle on or off after
  restarting Sonora.
- Opening an audio file from your file manager plays it at once, even while the local library is
  still scanning, instead of waiting for the scan to finish.

## [0.41.0] - 2026-09-28

### Added

- Custom color themes can live as separate JSON files in the config themes folder. Sonora lists them
  in Appearance settings and picks up edits, additions, and deletions without a restart.
- Recently played now shows what you played on your other devices, such as your phone, read
  from your Apple Music account. It refreshes each time you bring Sonora back to the front,
  rather than only after a restart.
- Plays you start in Sonora now reach Apple Music's recently played on your other devices.
- On Apple Music, Quick picks on Home open on the albums, playlists and songs you played last on
  any device, the same way they do for Spotify and YouTube Music. An album you played a single
  song from shows as that song.

### Changed

- The Spotify home page is now Spotify's own home feed rather than rows of mixes. Quick picks
  open on the albums, playlists and artists you played lately, and shelves such as Jump back in,
  Your favorite artists and Recommended for today follow.
- When the queue runs out with repeat and radio off, Sonora goes back to its first track and waits
  paused, so pressing play starts the queue over.
- Albums in Quick picks say whether they are an album, EP or single, the way songs and playlists
  already say what they are.
- Quick picks open on at most ten of your recently played items on every service, so the picks
  after them always get room.
- The account shown in Settings > General names the service beside your region, so an Apple
  Music account reads "Apple Music" and your country rather than the country on its own.

### Fixed

- Pausing while a track fails to load now keeps playback paused. Sonora used to skip to the next
  track and start playing it anyway.
- Sonora stops after three tracks in a row fail to play and waits for you to press play, instead of
  skipping through the whole queue when the connection drops.
- When Spotify rate-limits you for skipping through tracks quickly, Sonora says so and tries the
  same track again after a short wait, instead of hanging for ten seconds and skipping it.
- Album pages now say whether a release is an album, EP, single or compilation, instead of calling
  everything an album. Subsonic servers and local files that tag the release type are labelled the
  same way.
- Quick picks no longer flash a handful of random library songs while your account is still
  loading at launch. They wait for the account and fill in once.
- The Apple Music account in Settings shows your Apple Music profile name and picture when
  you have set one up, rather than only "Apple Music" and your country.
- Artist pages show the artist's biography from Apple Music, titles in italics and all,
  rather than placeholder text.
- Songs you have favorited on Apple Music now show as loved in Sonora. They are read from
  your ratings, the same way your favorite albums and artists are, rather than from the
  Favorite Songs playlist an account can be set up without.

## [0.40.0] - 2026-09-25

### Added

- The visualizer can ignore Sonora's volume. Turn on Ignore volume under Fullscreen in
  Appearance settings and the bars stay full height when you turn the music down.
- Album pages now carry recommendations wherever the provider offers them: related
  releases and similar artists under Albums and Artists tabs, and Apple Music artists
  list what they appear on.
- Album pages print the release's copyright line or record label under the tracks, on
  Apple Music, Spotify, Deezer and OpenSubsonic servers that list one.
- Album and playlist pages hold placeholder rows while their tracks load, as many as the
  release has when Sonora already knows the count, so the page no longer jumps when they arrive.
- An album's menu has Add to playlist, which puts the whole album into a playlist and skips
  the tracks it already holds.
- On Linux the desktop media widget shows Sonora's icon and has shuffle and repeat buttons that
  stay in step with the player bar.
- Sonora keeps the computer awake while music plays and if the fullscreen view is active, keeps
  the screen on as well. This can be disabled in settings.
- Navidrome and other Subsonic servers now see what you play. The server's now-playing list
  shows where you are in the track and whether it's paused, and play counts and recently played
  update once you've listened long enough to scrobble.
- Discord shows a cover for local files, Subsonic servers and any other track whose own art
  Discord cannot load, found on Deezer by artist and album. Turn off Artwork for local files in
  Privacy settings to keep your local files' tags on your computer.

### Changed

- Album and playlist menus no longer list Open and Play, which clicking the card already does,
  so they read like a song's menu.
- Every album, playlist, artist and track card opens its right-click menu, including the
  album page's recommendations and an artist's Appears on row.
- Album, playlist, library and history pages give their total length as 46m 15s, or 1h 2m past
  an hour, rather than a clock reading like 46:15.

### Fixed

- Local albums whose files have no album artist tag no longer split into one album per
  featured artist. Tracks in the same folder with the same album name now make one album.
- Loud tracks no longer flatten the top of the visualizer wave.
- Secondary text and table headers in the Dark and Light themes are easier to read, and now
  meet the WCAG AA contrast minimum, with or without the adaptive theme.
- On Linux, playerctl and the desktop media widget read Sonora's real volume instead of always
  seeing 100%.
- A YouTube Music sign-in no longer runs out after about 40 minutes. Likes and playlist edits keep
  working, and Sonora stays signed in across restarts.
- An LRC `[offset:]` tag is applied to every line, so a sheet that starts a few hundred
  milliseconds late or early stays in time.
- An untagged song named like `01. Title - Artist` keeps the title without the track number,
  instead of leaving `01.` on the front.
- An LRC line that ends with its own timestamp, such as `[00:12.00]lyric[00:15.00]`, keeps the
  words and drops the closing stamp from the text.
- Discord shows the cover art of YouTube Music tracks that have no album, such as music videos
  and radio picks.
- Local files keep playing after Spotify refuses the account's audio keys or a provider asks you
  to sign in again.

## [0.39.0] - 2026-09-24

### Added

- The Add to playlist menu has a search field at the top. Type to narrow the list, then use the
  arrow keys and Enter to pick a playlist.
- Sonora picks up changes to `settings.json` while it runs, so a script that rewrites your theme
  colours from the wallpaper recolours the app right away, without a restart. If the file has
  an error, Sonora tells you which line and saves nothing until it is fixed.
- Sonora plays every track at its own sample rate rather than resampling it to the device
  default, so a 96 kHz FLAC leaves the app at 96 kHz. Moving between tracks of different rates
  leaves a short pause.
- Normalize loudness now works for Apple Music, Deezer, local files, and Navidrome and other
  OpenSubsonic servers, using each service's own loudness figure and the tracks' ReplayGain
  tags. A quiet track is raised only as far as it can go without clipping.
- Albanian (Shqip) interface language.
- Guest mode now serves recommendations from your local music collection on the Home screen,
  including Quick picks, recently added albums, local playlists, and artists.

### Changed

- Keep playing when closed is now called Keep running in the background. A new Show in the system
  tray switch next to it hides the tray icon, or the menu bar item on macOS, whether or not Sonora
  keeps running after its window closes. Settings > General > Window

- An artist page opens as soon as their profile and popular tracks arrive, and fills its
  releases in behind that, so an artist with a thousand of them no longer leaves the page
  blank for half a minute.
- Scrolling an artist's releases stays smooth however long the discography is, and resizing
  the window keeps the same releases in view.
- A track played on its own now follows its station past the first batch on YouTube Music,
  rather than starting over from the last track, and never replays what the queue has heard.
- Radio now plays in the order the provider ranks it rather than shuffled.
- Menus, fields and floating panels frost what they cover, and menus sit lighter over it.
- Hovering a menu item, a table row or a sidebar entry now shades what is behind it rather than
  covering it, so a frosted surface keeps its blur under the pointer. Separators and outlines
  read through the same way.
- Settings > Appearance > Blur UI turns that frosting off. The old Blur setting is now Blur
  window, and only shows on macOS and Windows, where it works.
- Menus cast a soft shadow, and dialogs have rounder corners.

### Fixed

- The Playlists page loads for a Spotify account whose username has a letter outside plain
  ASCII, such as ö, instead of failing with a 400 error.
- Playback comes back on its own after your only output device disappears and returns, so a
  Bluetooth headset that drops its link and reconnects picks the track up again rather than
  leaving Sonora silent until you restart it.
- Apple Music plays with the Widevine module an older Chromium keeps, which Sonora found
  before but could not open.
- The Widevine row in Settings shows its whole explanation rather than cutting it off, and
  offers the download from Google even when a browser's copy was found. A copy downloaded that
  way is the one Sonora uses from then on.
- An empty Apple Music playlist opens as an empty playlist rather than a "Could not load" error.
- The library shown at launch from the last session stays whole until the provider has sent
  all of it, rather than shrinking to the first page and filling back in.
- Sonora shows up once in your system's audio mixer, rather than once for your streaming
  service and again for local files.
- Guest mode is remembered again, so choosing it no longer brings the welcome screen
  back on every launch.
- YouTube Music tracks that stopped loading with a 403 now play: Sonora sends the
  proof-of-origin token YouTube asks for, minting it in a hidden browser window, and falls
  back to a second stream when the first one is refused.
- Covers no longer swap places with each other while a grid is scrolled quickly.
- The cover handed to the system media controls is the album artwork rather than the
  64-pixel thumbnail a track carries, so media widgets and lock screens draw it sharp.
- Frosted menus and fields no longer turn grey under their own shadow on the light theme.
- Menus and dialogs show their shadow from the moment they open rather than once they have
  settled.
- The tray icon of the Flatpak and the AppImage shows the Sonora logo in trays such as Dank
  Material Shell, which drew a missing-texture placeholder in its place.
- Updating on Windows no longer puts the Sonora shortcut back on your desktop after you deleted
  it, or overwrites one you made yourself.
- Apple Music pins sync both ways: what is pinned on music.apple.com joins the sidebar,
  and pinning an album, artist or playlist in Sonora pins it there too.
- Editing the track or disc number of a local MP3 now sticks, including in files that carry an
  ID3v1 tag or an older tag stacked behind the first. An ID3v2.3 file stays ID3v2.3, so other
  players and taggers see the new number too.

## [0.38.0] - 2026-09-20

### Added

- Fullscreen fills its background with colours drawn from the cover, and wears a dark palette
  while it does, whatever theme the rest of the app is on. Settings > Appearance > Fullscreen
  switches it off, and Ambient motion holds the colours still.
- A Play last item on track, album, artist and playlist menus queues them for after everything
  else.
- The fullscreen visualizer can be drawn as a smooth wave instead of bars, one line per stereo
  channel, or as both at once. The Visualizer setting under Appearance now picks between them
  and holds the off switch.
- Scanning local music shows how far it has got: a percentage beside Rescan in Settings, and the
  count of files read on a Local Music page that has nothing to show yet. A rescan you asked for
  reports how long it took when it finishes.
- The Windows installer offers a per-user install that needs no administrator privileges,
  alongside the existing machine-wide one.

### Changed

- Sonora now notices the moment it loses the network and says so everywhere at once, rather than
  leaving each page to fail on its own. Search, home, albums, playlists, artists, songs and
  profiles show No connection over a crossed-out wifi mark with a Try again button, playing a
  streamed track says there is no connection instead of failing quietly, and the pages come back
  by themselves once the network does. Local music and an imported library keep working.
- Losing the network no longer reads as a signed-out account. Sonora stays on your library and
  your local music with the account it has, and picks the account back up on its own once the
  network is there. The sign-in page now only appears when you really are signed out.
- Your Library and Local Music open on the songs, albums, artists and playlists they held last
  time, right at startup, and swap them for the fresh ones as the provider answers.
- Local music is scanned on several threads, and only what changed since the last scan is read
  again, so a large library on a disk or a network share opens in a fraction of the time. Rescan
  still reads everything.
- Removing a music folder stops a scan that is still reading it, instead of leaving it to finish
  for nothing.
- The log file is now capped at 16 MiB while Sonora runs, not only at startup, so a fault that
  logs without end can no longer fill the disk.
- Add to queue and Play next now line tracks up right after the current one, ahead of the rest of
  the album or playlist, in the order you added them. The queue panel lists them under Next in
  queue, above what the album or playlist plays next.
- Settings is one page. A search box at the top finds a setting in any category, and the
  categories sit in a bar at the bottom of the page instead of under Settings in the sidebar.
- Radio builds its suggestions from the track that is playing rather than the last one in the
  queue, and asks for the next batch while ten tracks are still left to play, so it never stops
  to load between songs.
- A context menu opens beside the pointer rather than under it, and holding the right button
  down and letting go over an item picks that item.

### Fixed

- Signing in to Spotify works on accounts whose username holds a letter outside ASCII, such as
  an ö, instead of failing straight after authentication.
- The fullscreen button works right after picking a language or a typeface in Settings, instead
  of doing nothing until you clicked elsewhere first.
- An album, playlist or artist stops showing itself as playing once radio has moved past the
  tracks it queued, instead of keeping a pause button over its cover.
- Lyrics timed with hours, such as `[01:02:03.00]`, show at the right moment instead of being
  skipped.
- Lyrics that mark hundredths of a second with a colon, such as `[00:01:50]`, stay on time
  instead of jumping a minute ahead.
- Apple Music dates that include a timezone, such as `2026-09-15T12:03:39+00:00`, keep their
  seconds and convert to UTC, instead of dropping the seconds.
- A local album folder that ends with its year, like `Album - 1999` or `Album 2004`, keeps
  that year instead of leaving the year blank.
- An untagged song named like `01. Title` keeps the title and drops the track number, instead
  of using the whole filename.
- Deezer playlists and favorites show the day they were added or last changed, instead of leaving
  the date column blank.
- A Deezer song whose explicit flag arrives as a number still shows the explicit mark.
- An untagged song whose filename splits title and artist with a fullwidth hyphen keeps both
  names, instead of treating the whole filename as the title.
- Opening a `file:///C:/…` link on Windows plays the file, instead of looking for a path that
  starts with a slash.
- The Play button on a library page no longer sits on Loading while the track you left off on is
  being made ready to resume.
- Listening history shows when you played a song in your own time zone instead of UTC.
- Table filters such as the album year span or Favorites only are kept across restarts, the way
  sorts and views already were.
- Apple Music similar tracks link to their artist and album again.
- Seeking back in a local MP3 with a PNG cover lands where you asked, instead of the song
  starting over while the progress bar runs on.
- An Apple Music library song whose catalog copy Apple has pulled is left out of Favorites,
  and the song count leaves it out too, instead of failing when played.
- Pinning an Apple Music album, artist or playlist to the sidebar works again. The pin is kept
  by Sonora, since Apple Music has no pins of its own.
- Deezer playlists found by search show who made them.
- A Spotify pin past Spotify's own limit is kept by Sonora instead of being refused, so the
  sidebar can hold as many pins as you like.
- A YouTube Music track whose download stalls is tried again and then skipped, instead of
  leaving the player silent until a restart.
- A local album with a damaged tag no longer takes the day and month of its date, like `312`,
  as its year.
- The Modified column of local playlists shows the date they last changed instead of staying
  blank.
- An untagged song sitting directly in your music folder no longer takes the name of the folder
  above it as its artist.
- Saving the tag editor no longer erases a release date it could not read, like `99` or
  `平成11年`, when the year was left alone.
- Lyrics from Apple Music, LrcLib and NetEase no longer go missing when the provider sends
  a timestamp or song length out of range.
- The local library no longer fails to load when a file's date tag is written like `平成11年` or
  `２００４`.

## [0.37.0] - 2026-09-17

### Added

- The AppImage can be updated through AppImageUpdate or an AppImage manager.
- An Open log button under Settings > About opens the file Sonora logs to, for attaching to a
  bug report.
- Deezer as a provider: your favorites, playlists, albums and search, with FLAC playback where
  the account allows it.
- Apple Music as a provider: your library, playlists, search and stations.
  Playback needs Google's Widevine module. Sonora uses the copy a browser on your computer has,
  or offers to download it from Google and shows Google's terms first. Settings can remove a
  downloaded module again.
- Local files are a lyrics provider for the synced or plain lyrics embedded in them or kept in a
  same-name `.lrc` file beside them, and can be preferred over the others.

### Fixed

- On Windows, the window minimizes, restores and closes with the system animations again.
- On Windows, Sonora no longer keeps the installer's administrator privileges after an update,
  so window managers like FancyZones can control it again.
- A local album folder named like 10000 Days keeps its name instead of turning into 0 Days from
  the year 1000.
- Lyrics from a provider no longer go missing when its synced sheet carries a timestamp too large
  to read.
- Opening a file whose link has a `%` before a non-ASCII letter no longer crashes Sonora.
- On Windows, launching Sonora while it sits in the tray brings the window back even when the
  running copy was started with administrator privileges.
- Saving the tag editor keeps the extra genres or artists and the full release date of fields
  you left alone.
- The local library no longer fails to load when a folder holds a tagged file whose name is not
  valid Unicode.

## [0.36.0] - 2026-09-15

### Added

- Sonora is published as an AppImage for `x86_64` and `aarch64`, beside the Flatpak and the
  plain binaries. Make it executable and run it; it needs no installation and stays a single
  file, but it does not update itself.
- On Windows, hovering Sonora's taskbar button puts previous, play/pause and next under the
  thumbnail preview, so a track can be paused or skipped without raising the window. The glyphs
  follow the icon pack chosen under Settings > Appearance.
- Buttons on the Discord status, under Settings, Discord. Pick Provider to link the track on the
  service it plays from, Sonora to link the project page, or both. Discord shows them to your
  friends only, never to you, and the provider button stays off while Hide details is on.
- Sonora scrobbles to Last.fm, Libre.fm, ListenBrainz and Maloja, under Settings > Integrations.
  Last.fm asks for your own API key and secret, Libre.fm only for approval in the browser,
  ListenBrainz for a user token and Maloja for a server address and one of its API keys. Connect as
  many as you like and every one of them gets the listen once you are halfway through a track. Each
  has its own switch, which stops submissions without disconnecting the account.

### Changed

- Every language Sonora ships is translated in full. German, Spanish, French, Italian, Indonesian,
  Japanese, Russian, Ukrainian, Polish, Brazilian Portuguese, Chinese and Turkish no longer fall
  back to English for the equalizer, the sleep timer, the Discord status, pinned items or the
  fullscreen controls.

### Fixed

- On Linux with an NVIDIA GPU, clicking Sign in on YouTube Music under Wayland closed Sonora with
  a Wayland protocol error. The sign-in window now paints through shared memory on that driver,
  the same as setting `WEBKIT_DISABLE_DMABUF_RENDERER=1` by hand. A value you export yourself is
  left alone.
- Libraries stopped at 10000 entries: a local folder with more songs than that listed only
  the first 10000, and the same cap applied to albums, artists, playlists and every streaming
  provider. Every list now loads in full.

## [0.35.0] - 2026-09-14

### Added

- A ten band equalizer under Settings, Playback. Turn it on, pick a preset such as Bass boost or
  Vocal, or drag the bands yourself; changes are heard as you make them, on every provider and on
  local files alike.
- A Hide fullscreen controls setting: Automatic fades the playback controls out while the pointer
  is still, Always hidden keeps them away, and Always shown keeps them on screen.

### Fixed

- Some mp3 files remuxed by an old ffmpeg loaded fine and then played silence from start to end.
  Their VBR header claims zero frames, and the gapless trim believed it; such files now play.
- Switching the theme back to System picks up the light or dark mode the system is in now, even
  if it changed while a fixed theme was selected.
- On Linux under fractional scaling, a window whose size landed on half a device pixel showed a
  thin strip of compositor blur along its right or bottom edge. Sonora now steps such a size down
  by one pixel so the edge sits on the pixel grid.

## [0.34.4] - 2026-09-12

### Changed

- Updated and completed the Indonesian translation.
- Song lengths in tables and track lists use equal-width digits, so the column lines up.
- Settings offers Paste cookies manually for YouTube Music beside the browser sign-in, so an
  account can be connected that way without first removing every other provider.

### Fixed

- The left sidebar stays smooth with a long Pinned section or Show full library on. It used to
  build every entry on every frame, even the ones scrolled out of view. Now it draws only the rows
  on screen and rebuilds the list only when something in it changes.
- On Nix, the YouTube Music sign-in no longer goes black after the email step. The package now
  gives WebKit the GStreamer plugins it needs to play a page's media.
- On Windows, the sign-in window opens when Sonora is installed under Program Files. It used to
  fail with `0x80070005` because the browser it embeds tried to keep its data next to the program,
  where a normal user cannot write. That data now lives under your local app data.
- In the fullscreen view, the volume slider is no longer cut off when you hover the speaker button
  while the controls are still sliding in.

## [0.34.3] - 2026-09-12

### Fixed

- The cookie sign-in window opens natively on Wayland and no longer needs XWayland. It also opens
  on desktops that export `GDK_BACKEND=wayland`, which used to fail with "cannot reach the display
  server".
- The Nix package can open the sign-in window: it now ships webkitgtk and the TLS module the page
  needs, instead of reporting that webkit2gtk is not installed.
- The left sidebar steps aside on the same frame the queue opens or closes, instead of waiting for
  the next redraw.

## [0.34.2] - 2026-09-12

### Added

- You can choose to show the track's artist, title, or both as the Discord status name, in addition
  to Sonora, Provider, and Music.

- Discord status can be configured to stay or hide when the track is paused.

### Fixed

- The Motion setting's System option now follows the operating system's reduced-motion preference
  on Linux, macOS and Windows, refreshing when Sonora comes back to the foreground. Older Linux
  portals that do not expose the standardized setting safely keep normal animations.
- Local M4A files show their embedded cover art.
- On Linux under Wayland, the cookie sign-in window draws its page instead of staying blank.
- The arrow that floats over a scrolled queue brings the now-playing track back into view
  instead of jumping to the top of the history. It only goes to the top when nothing is playing.

## [0.34.1] - 2026-09-11

### Fixed

- The Flatpak can show what you are playing on Discord. It reaches the Discord socket whether
  Discord is installed natively or as a Flatpak.

## [0.34.0] - 2026-09-11

### Added

- Sonora shows up in Open With for audio files. Opening one plays it right away; opening several
  queues them to play next, in order, right after whatever is already playing, whatever provider
  that came from.

- Sonora can put what you are playing on your Discord profile. Turn on Show on Discord under
  Settings > Integrations. The status is called Sonora by default, and can name the service the
  track came from or just say Music instead; it can carry a badge of that service, and it can hide
  the details and say only that music is playing. Cover art reaches Discord only from Spotify and
  YouTube Music, since Discord fetches the image itself and cannot read a local file or a
  self-hosted server.

- Sonora speaks Turkish. Pick Türkçe under Settings > General > Language, or leave the language
  on System and it follows a Turkish desktop on its own.
- Sonora speaks Chinese. Pick 简体中文 under Settings > General > Language, or leave the language on
  System and it follows a Chinese desktop on its own.

- The sidebar keeps one Pinned section for everything you pin, whatever provider it came from, so
  a streamed album can sit between two local playlists. The order is the one you drag, and it
  holds even where the provider cannot reorder its own pins. Click the heading to fold the
  section away; it starts folded.

- Pin sits in the context menu of every album, artist, playlist and song, not only the ones
  already in the sidebar.

- Pinning something from Spotify pins it in Spotify too, and anything pinned there turns up in
  Sonora on its own.

- The button beside Pinned sorts the section alphabetically or by type. Picking the same order
  again turns it around, and once more hands the list back to the order you dragged.

- Show full library, in that same menu, lists the rest of your albums, artists and playlists
  under the pins, with a mark on the pinned ones.

- A Back to top button appears in the sidebar and in the queue once either is scrolled, and
  glides back rather than jumping.

- YouTube Music signs in through a window Sonora opens itself, on macOS, Windows and Linux. Sign
  in with Google there and Sonora takes the cookies it needs; the window keeps nothing, so
  browsing YouTube or Gmail in your regular browser no longer signs Sonora out. On Linux it needs
  webkit2gtk, which most desktops already have.

### Changed

- The tray menu draws the cover of the playing track beside its name, and clicking that row
  opens the song page.
- Hovering the tray icon names the playing track, the way it already did on Linux.
- The sleep timer lives under Settings > Playback. Turn it on there and a Configure button opens
  the slider; the moon button leaves the player bar.
- Pasting a YouTube Music cookie header is gone. The sign-in window replaces it, and where Sonora
  cannot open one only Guest mode is offered.

### Fixed

- A submenu that has no room beside its menu opens over it instead of under its rows, on whichever
  side has more room. The Add to playlist list in a narrow window no longer shows the context menu's
  items through it.
- The song count on an album or playlist page follows a language change. It used to keep the
  language the page was first opened in.

## [0.33.0] - 2026-09-09

### Added

- Appearance settings carry a Blur switch, on by default, that draws the window over a blurred
  desktop once the opacity drops below 100%. At full opacity the window stays plain and the switch
  is greyed out.

### Fixed

- Playlists with more than 200 tracks load in full again. The remaining pages arrive in the
  background after the first one shows.

- Windows no longer draws its own minimize, maximize and close buttons beside the ones Sonora
  draws in its title bar.

- A maximized window on Windows stops at the taskbar instead of covering it.

## [0.32.0] - 2026-09-09

### Added

- Windows on ARM gets a native build: releases carry an `aarch64-pc-windows-msvc` executable and a
  `Sonora-Setup-arm64.exe` installer, and the in-app updater fetches that one on an ARM machine.

- A Shuffle button sits beside Play on every album, playlist, artist and library page. It turns
  shuffle on and starts the collection from a random track.

- On macOS, Sonora follows the platform's shortcuts: `⌘W` closes the window, `⌘M` minimises it,
  `⌃⌘F` toggles native full screen, `⌘H` and `⌥⌘H` hide Sonora or everything else, and `⌘[` / `⌘]`
  step through history. Text fields take the Cocoa conventions too: `⌥` arrows and `⌥⌫` work by
  word, `⌘⌫` and `⌘⌦` clear to either end of the field, `⌘↑`/`⌘↓` jump to the ends, and the Emacs
  control keys (`⌃A`, `⌃E`, `⌃B`, `⌃F`, `⌃D`, `⌃H`, `⌃K`) do what they do everywhere else on a
  Mac. The menu bar gains Edit and Window menus and the usual Settings, Hide and Show All items.

- A sleep timer pauses playback after 1 to 120 minutes, or at the end of the current track. Drag
  the slider under the moon button in the player bar, and hide the button altogether under
  Settings > Playback if you never use it.

- Local albums and artists take a heart too: on their pages, in the library grids and in the
  context menu.

- Play from any Subsonic or OpenSubsonic server: Navidrome, Airsonic, Gonic and more. Sign in under
  Settings > Accounts with the server address, a username and a password. Your Library then lists
  the whole server, songs included, with a Favorites only filter for what you starred.

- Sonora's own window corners can be rounded from Appearance, with the radius picked the same
  way as the UI corner radius: Square, Subtle, Rounded or Round. On Windows this maps onto DWM's
  own rounded presets; on Linux and FreeBSD it applies with client-side decorations, where the
  compositor otherwise leaves the window square.
- Window controls can be drawn as traffic-light dots from Appearance, on Windows and Linux. They
  follow the existing controls-side setting, same as the standard controls.

### Changed

- Local Music lists every imported song, album and artist under the same four tabs as Your Library,
  and a Favorites only filter narrows each of them to what you starred. The separate Favorites tab
  is gone. Spotify and YouTube Music keep showing only what you saved.

### Fixed

- The Flatpak remote and the standalone bundles follow the repository to
  `sonorahq.github.io/sonora`. A remote added before the move needs
  `flatpak remote-modify --user --url=https://sonorahq.github.io/sonora/repo sonora` once.
- The Flatpak shows its tray icon on KDE Plasma and other StatusNotifier desktops, so Close to
  tray keeps Sonora playing after the window closes. The sandbox forbids the well-known bus name
  the tray used to claim, and Sonora now registers under its unique connection name instead.
- A track that fails to load no longer stops playback. Sonora shows a toast, waits out the short
  back-off and moves on to the next track in the queue, skipping the broken one even in repeat-one.
- Local track lists keep each row's own embedded cover art when the table is sorted or recycled.
- Seeking, and starting a track, count as playing only once the audio actually comes out. The
  lyrics and the progress bar wait at the target until then instead of running ahead while the
  track buffers, and the old audio stops the moment you seek or pick another track. Seeking
  repeatedly, as when clicking through the lyrics, no longer queues every position behind the
  last. The play button follows what you asked for and flips the moment you press it.
- On macOS, a socket file left behind by a crash no longer disables single-instance handling: the
  next launch notices nothing is listening, takes the socket over, and later launches and
  `spotify:` links reach that window again instead of opening a second Sonora.
- Local music now carries a date added, taken from when each file was last changed, so the Date
  added column fills in and sorting songs, albums and artists by it works.
- A YouTube Music sign-in now keeps the cookies Google refreshes during a session, and writes them
  to `cookies.json` beside the credential file. The pasted cookies no longer stop working when
  Google rotates them.

## [0.31.0] - 2026-09-05

### Added

- Nix users can manage Sonora through Home Manager. The flake exposes `homeManagerModules.default`
  with a `programs.sonora` option whose `settings` are merged into `settings.json` on each launch.
- Sonora speaks Indonesian. Pick Bahasa Indonesia under Settings > General > Language, or leave the
  language on System and it follows an Indonesian desktop on its own.
- On Linux and FreeBSD, Sonora can switch between server-side and client-side window decorations
  from Appearance and shows its own window controls automatically with client-side decorations.

### Changed

- Window position, sidebar sizes, playback mode, table layouts, pins, listening history and local
  playlists now live in one `state.sqlite` file in the data directory, and `settings.json` keeps
  only preferences. Existing files are migrated on the first start.
- YouTube Music sign-in now opens your default browser from the cookie instructions dialog.
  Browser cookie extraction and automatic refresh from browser profiles have been removed.
- Each provider keeps its sign-in in its own `credentials.json` under the cache folder, readable
  only by you. Existing Spotify and YouTube Music sign-ins move over on the first launch.

### Fixed

- Playback no longer falls silent on PipeWire systems with a large graph quantum, such as a
  default Arch Linux install. The audio stream now keeps 50 ms of buffer regardless of the
  quantum, and a recovered underrun no longer restarts the player.
- Pressing play on an album, playlist or artist with shuffle on now opens with a random track
  instead of always the first one.

## [0.30.0] - 2026-09-04

### Added

- Closing the window no longer stops the music: Sonora stays in the system tray with play/pause,
  previous, next, show and quit at hand, and the Dock icon steps aside on macOS until the window
  is back. Turn it off under Settings → General → Window if you would rather it quit.
- Sonora speaks Spanish. Pick Español under Settings > General > Language, or leave the language on
  System and it follows a Spanish desktop on its own.
- Sonora speaks Japanese. Pick 日本語 under Settings > General > Language, or leave the language on
  System and it follows a Japanese desktop on its own.
- Lyrics have their own size, set separately for each surface. Settings > Playback > Lyrics size
  (panel) and Lyrics size (fullscreen) scale the lyrics text from 60% to 200% on top of the base
  font size.
- Fullscreen artwork now has a real-time spectrum visualizer, which can be switched off under
  Settings > Appearance > Visualizer.
- The playlist library can be filtered to show only playlists you own.
- Opus audio playback.
- Lyrics fetching for local files can be switched off under Settings > Playback.

### Changed

- The fullscreen title and artist names stay on screen while the player is idle. Only the heart
  beside the title fades, the way it already did in the narrow lyrics view.
- YouTube Music cookie onboarding now walks through the browser steps in a clearer checklist.

### Fixed

- Playback now skips deleted or unavailable playlist songs when moving forward or backward.
- Installing the standalone `.flatpak` bundle now registers the Sonora repository, so `flatpak update`
  keeps it current, and it can replace an install made from the repository.
- Emoji in playlist, track, and artist names now render instead of falling back to missing-glyph
  boxes when the UI font has no emoji glyphs.
- Changing the audio output restarts playback on the selected device.
- Artwork uses less memory while images load and remain cached.

### Fixed

- Local music cover thumbnails are cached under `$XDG_CACHE_HOME` instead of `$XDG_CONFIG_HOME`.
- Passwords typed into a server login form are hidden as you type them.
- Local albums list their tracks in playing order, by disc and track number, instead of the order
  the folders happened to be read in.
- A track from a Subsonic server starts as soon as the first seconds have arrived, instead of
  after the whole file has downloaded. Seeking and skipping answer straight away, and the
  progress bar follows the sound rather than the decoder.
- The system Now Playing widget reads cover art from Sonora's own cache, so a cover that fails to
  download no longer takes the app down on macOS, and the widget shows artwork offline.

## [0.29.0] - 2026-09-03

### Added

- Sonora ships as a Flatpak. Every release attaches a bundle for x86_64 and aarch64, and adding
  the Sonora repository once (`flatpak install --user https://sonorahq.github.io/sonora/sonora.flatpakref`)
  keeps it current through `flatpak update`.
- Italian and Brazilian Portuguese translations.

### Changed

- Each section of Your Library appears as soon as it has loaded instead of waiting for the slowest
  one, and a section that fails no longer holds the others back.
- Quick Picks and Listen Again start the chosen song at once and fill the queue behind it with
  recommendations, instead of queuing the rest of the shelf.
- The fullscreen player's controls settle in and out on a spring when it wakes or goes idle.
- Karaoke lines that overlap in time each keep sweeping until they finish, background vocals sing
  through in a softer tone, and a finished line fades to gray instead of snapping.
- Windows uses Sonora's window controls without the native system control strip.
- The best match on the search page carries a play button whatever it is, so an album, artist or
  playlist starts from there just like a song. In the single-column layout it scrolls with the
  results instead of staying pinned above them.

### Fixed

- Large Spotify libraries load again: track and album metadata is fetched in smaller batches
  that stay within what the service accepts.
- Content no longer shows through an overlaid sidebar when window transparency is enabled.
- Building Sonora on Windows no longer requires a separately installed SQLite library.
- A sign-in failure in Settings now appears on the card of the service you were signing in to.
- Running Sonora through Nix on a system other than NixOS finds a Vulkan driver and the ALSA
  plugins it needs for audio.

## [0.28.1] - 2026-09-02

### Changed

- Sonora now uses the SQLite library your system provides instead of compiling in its own copy, so
  SQLite fixes reach it through a normal system update. Windows still carries its own.

## [0.28.0] - 2026-09-01

### Added

- Settings > Appearance can swap the interface icons between four sets: Lucide, Iconoir, Remix and
  Solar. Each entry in the picker previews a few of its own glyphs, and an icon a set does not
  carry falls back to Lucide.

## [0.27.0] - 2026-09-01

### Added

- Local Music stays in the sidebar before a folder is picked, and every one of its pages offers a
  Choose folder button so the library can be set up without opening Settings.
- A toast that names an album, artist, playlist or song turns that name into a link to its page.
- The sign-in screen carries a one-off checkbox that helps count how many people use Sonora. It is
  ticked by default and sends a single anonymous ping with your next action on that screen; untick
  it to send nothing. The checkbox never returns once you have signed in or answered it.

### Changed

- Pinned items keep a single order across providers, so a streaming pin and a local one can sit
  next to each other in the sidebar.
- An empty list or grid now shows a large icon above the message that was already there.
- Menus, dropdowns, dialogs and toasts now appear with the same short fade the page transition
  uses.
- Navigating again while a page is still fading in restarts the fade instead of cutting it short.
- Toasts block clicks on whatever sits under them, and stay up while the pointer is on them.
- The artwork, lyrics and queue pill in fullscreen stays visible while the pointer is on it.
- Episodes for Later no longer shows up among your YouTube Music playlists. Sonora does not play
  podcasts, so the container was never usable.

### Fixed

- Making a Spotify playlist public or private works again. The request was rejected, so the menu
  toggled the label without changing anything on the account.
- A text field no longer keeps its selection highlight after it loses focus.
- Page content no longer shifts by a pixel when a navigation transition finishes.

## [0.26.0] - 2026-08-31

### Added

- Local Music is its own sidebar entry that expands into Songs, Favorites, Albums, Artists and
  Playlists, and it reuses the Your Library screen.
- Imported songs can be hearted. Local favorites are their own section and are kept on this
  machine.
- Local playlists can be created, renamed, deleted and filled with imported songs; they are kept
  in a database beside the rest of the local library.
- Imported songs can be retagged from a dialog with Song, Album and Details tabs. Sonora writes
  the file and rescans the folder.
- An imported album picks up a cover.jpg sitting in the album folder, and an artist folder can
  carry a portrait: artist.jpg wins, then folder.jpg, then cover.jpg, in jpg, jpeg, png or webp.
- Imported albums can be shown as a list as well as a grid.
- Sorting an imported grid groups its cards under headings, the way the library grid does.
- Settings picks which entries the sidebar shows: Home, Search, Your Library, Local Music and
  History.

### Changed

- Imported music is called Local Music.
- Saved songs are called Favorites: the library tab, the page title and the Add to Favorites and
  Remove from Favorites menu items.
- An album card names the release year before the artist, on the artist page, in the library, in
  search and on Home. An imported album takes that year from the track tags or from a year at the
  start of the album folder name.
- A local playlist card counts its tracks where a streamed one names its owner.
- The YouTube Music guest button in Settings reads Use Guest mode, and the browser import button
  there drops the Firefox footnote that only applies on the sign-in screen.

### Fixed

- A dialog taller than the window scrolls instead of running off the edge.
- Pointing at the artist under a card no longer underlines the title above it. A title underlines
  when you point at the title itself.

## [0.25.0] - 2026-08-30

### Added

- YouTube Music listeners see their Listen Again history and personalized Quick Picks on Home.
- Shift-click or Shift-Up/Down selects a range of rows in a table. On songs, the context menu
  acts on all of them.
- Ctrl-click (Cmd-click on macOS) adds or removes individual rows from a table selection.
- Enter play/pauses the selected song when a table has exactly one row selected, or opens the
  selected album, artist or playlist.
- Delete or a Remove from library (or playlist, or history) action asks before it runs.
- Search results can be moved through with the arrow keys, including left and right between
  columns, and Enter play/pauses the selected song.
- Text fields have a Cut, Copy, Paste and Select all context menu.
- Search results for albums and playlists can be saved to the library from the context menu.

### Changed

- The list/grid toggle is labelled Grid instead of Cards.
- Clicking a song, album, artist or playlist in a table selects the row. Double-click or Enter
  still plays a song or opens an album, artist or playlist.
- Dialogs pack the title, copy and buttons more tightly, with a divider above the actions.

### Fixed

- Following and unfollowing an artist now updates the subscription in YouTube Music.
- YouTube Music Quick Picks paginate when the window cannot fit all three columns and never reuse
  recommendations from a previously connected Spotify account.
- Saving or removing a song, album or artist that the service refuses now says so instead of
  quietly flipping the control back.
- Double-clicking a word and dragging selects further words, instead of stopping at the first.
- Opening a settings file this build cannot read no longer replaces it with empty defaults, so pins
  stay on disk.
- Long titles on pinned sidebar items ellipsize instead of drawing past the panel.
- The left sidebar scrolls again when pinned items run past the player bar.

## [0.24.1] - 2026-08-29

### Added

- Hovering an album card's title shows the full name, so two releases that share a truncated title
  can be told apart.

### Fixed

- A track added to the playlist you have open appears in it right away, instead of only after you
  leave the page and come back.

## [0.24.0] - 2026-08-29

### Added

- Sonora keeps a listening history on this device: the last 500 tracks you played and when you
  played them. Open it from the sidebar, play anything back from it, drop a single play from its
  context menu, or clear the whole list.
- The explicit badge sits next to the track title in the player bar and on the fullscreen now
  playing screen, the same way it does in a table.
- Spotify listeners now have a page of their own, with their avatar, display name, follower and
  following counts and public playlists. Open it from a playlist owner, from the person who added a
  track, or from a `spotify:user:` link.
- A playlist on someone's profile answers a right click with the same menu as everywhere else.

### Changed

- The startup screen picker lists screens in sidebar order, with History at the end.
- Lyrics are set three pixels larger on the fullscreen now playing screen. The lyrics panel beside
  the app is unchanged.

### Fixed

- Autoplay of similar tracks is remembered between runs instead of turning itself off at every
  start.
- The fullscreen title holds still while the like button beside it fades in and out.
- Blur is drawn cleanly across a wide surface, so a translucent background no longer smears at its
  edges.
- A song that appears more than once in a list no longer lights up every copy while it plays. Only
  the first row is marked, and in the listening history that is the most recent play.
- A Blend lists who added each track in place of the date, which moves every day and says little.
  Other playlists with more than one contributor keep the date and put that person's avatar next to
  it, and a playlist you built alone looks exactly as it did.
- Imported songs no longer offer Add to playlist. A local file cannot go into a Spotify playlist,
  so the action never did anything.
- The left sidebar scrollbar is easier to hit. Its resize edge starts a few pixels further in, so
  dragging the scrollbar scrolls the list instead of resizing the panel.
- The typeface picker opens at once on a machine with many fonts installed: it previews only the
  names in view, a few families per frame, rather than loading every one up front.
- Enter picks the highlighted typeface, and filtering the list moves the highlight to the first
  match instead of leaving it on a row that is no longer there.
- On Windows, dragging Sonora to a screen edge snaps it, hovering the maximize button opens Snap
  Layouts, and clicking its taskbar icon minimizes the window.
- On Windows, a maximized Sonora no longer runs under the taskbar, so nothing is cut off at the
  bottom of the screen.
- The Windows installer offers to create a desktop shortcut with the box already ticked. Untick it
  before installing to go without.

## [0.23.0] - 2026-08-28

### Added

- A battery saving setting under Appearance caps the frame rate of animations while Sonora is not
  the focused window: light, medium or strong, for 90, 60 or 30 frames a second. It is off by
  default, and a change applies from the next launch.

### Changed

- The karaoke sweep advances on a clock of its own instead of following the display refresh rate,
  so a fast panel no longer spends frames on it, and battery saving paces it too while Sonora is in
  the background.

### Fixed

- Switches appear already on or off when a screen opens, instead of sliding into place after it.
- With the theme set to System, Sonora no longer opens as a light window and fades into the dark
  palette. It remembers what the system last reported and starts there.
- On macOS the lyrics sheet showed only the lines around the one being sung. The rows it blurs
  above and below render again.

## [0.22.0] - 2026-08-28

### Added

- Escape closes any open menu, not only the ones that hold a text field. It watches keystrokes
  rather than the Dismiss action, which the fullscreen and search-field handlers were swallowing
  before it could reach a menu.

### Changed

- The sign-in screen gives each service its own tab instead of standing them side by side, and
  guest sign-in is one button underneath rather than a row of them.
- The lyrics sheet travels on a spring, overshooting a little and settling, where it used to ease to
  a stop. The rows still trail behind it one at a time.
- On Windows the frame no longer carries the system window buttons, leaving only the ones Sonora
  draws.
- Context menu entries that queue something now read "Add to queue" instead of naming the album or
  the artist a second time. The row you right-clicked already says what it is.
- The queue writes "from" in lower case beside Now playing.
- Track titles no longer underline when the pointer is over them, in the queue, on the home page,
  in search results and on the library card grid. Clicking one plays it, it does not open a page,
  so the underline promised a link that was never there.
- The sidebar's nested tabs drop the small dash beside each row, and the vertical guide moves under
  the icon of the row that opened them.
- German, French, Polish, Russian and Ukrainian cover every string again. The font picker, the
  lyrics settings, the romanization list, the sign-in problems and the update prompts had been
  falling back to English.

### Fixed

- A submenu with no room to its right opens to the left of the menu instead of sliding over it.
  0.21.0 claimed this, but a submenu carried a second window-fitting wrapper of its own, and that
  inner wrapper both hid the submenu's size from the outer one, which then had nothing to shift by
  when it flipped, and re-anchored the panel to the top left and slid it back under the window
  edge, on top of the menu it hangs off. A submenu now renders its panel directly and only the
  outer wrapper places it.
- YouTube Music plays on an account without Premium again. Sonora asks for the guest audio streams
  rather than the ones such an account cannot be handed.
- Seeking far into a track scrolls the lyrics to the new verse. The sheet went blank for a moment and
  then dropped the verses in from off screen, because it moved to the destination at once and only
  presented the journey.
- A verse no longer loses its lower half while the sheet is in motion. Rows were drawn where they had
  been laid out and shifted afterwards, so whatever reached past the edge of the panel was cut away
  before it moved.
- A line keeps the colour it already had while it hands over to the next one. It used to flash white
  first, which was wrong for lines lit word by word and for anything on screen while paused.
- A wrapped lyric line no longer starts its second row with a space.

## [0.21.0] - 2026-08-27

### Added

- The queue now says where the music is coming from, next to Now playing, and the name opens that
  album, playlist or artist, your liked songs or the imported tab. Starting a track from a table row
  used to leave no source recorded at all, so there was nothing to show; every way of starting
  playback now carries one, and it is kept with the queue across a restart.
- Artist cards have the play button album and playlist cards already had.

### Changed

- The lyrics sheet drags its rows along when it scrolls itself, on a verse change or after clicking
  a verse. Each row is held back on a spring of its own, so they come to rest one after another
  instead of the sheet arriving all at once. Scrolling the lyrics yourself is left alone: the rows
  stay exactly where you put them.
- Cover art is cached on disk, so images come back without fetching them again after a restart.
- The track title in fullscreen is set semibold, both in the large view and in the strip.
- Lines in the lyrics sheet sit a little further apart.

### Fixed

- Scrolling the "Add to playlist" list no longer closes it. Every row reported hover on its own
  account, so as the list glided under a still cursor the row being left behind could have the last
  word and start the close timer. The submenu now tracks hover for the panel as a whole, and it
  stays open while the pointer is anywhere over it, the gap beside it, its scrollbar, or the row it
  hangs off.
- Moving back from a submenu onto the row that opened it no longer closes the submenu and leaves it
  stuck shut until the pointer has been away and returned.
- A submenu that would run off the right of the window now opens to the left of the menu instead of
  sliding over it.
- Turning the left sidebar off no longer leaves its width behind as empty space. A cached view is
  laid out from the style the cache is given and never consults its own, so hiding itself was not
  enough to give the room back.
- Lyrics no longer jerk at the end of a verse change. Rows are drawn at the exact offset they are
  given rather than rounded to whole pixels, which forced a slowing row either to sit on its last
  pixel for several frames and then hop, or to stop while it was still visibly moving.
- A verse no longer shifts sideways the frame its growth or fade finishes. Both animations now end
  at the size the line is actually set in, so shaping it at one size and scaling it to another can
  no longer disagree by a pixel, which a right-aligned background verse showed as a jump.
- The lyrics blur keeps up with a long jump, such as scrubbing from the end of a track back to the
  start. It is worked out from where a row is drawn instead of where it was laid out, so it no
  longer goes missing at the edge the sheet is coming from.
- A background lane no longer jumps as it finishes opening. The room it needs is measured from the
  line height it inherits and counts the gaps between lanes, so nothing is left clipped until the
  last frame.
- Scrolling the lyrics with a trackpad stops the panel following the sung verse, the same as a mouse
  wheel already did.
- The wider gap above a change of voice no longer stretches that row.

## [0.20.0] - 2026-08-27

### Changed

- Lyrics settle once instead of improving in stages. Sonora asks every source at once, and used to
  put up each answer that beat the last, so the words could change under you two or three times in
  the first seconds of a song. It now shows the first answer that has timings, and swaps at most once
  more: the moment a word-by-word sheet arrives, since nothing beats one, or else when every source
  has answered and the best of them is known. That one change comes in through a blur and a fade
  rather than appearing abruptly. Lyrics without timings are not shown at all until the search is
  over, so a plain sheet no longer flashes up in place of the synced one that was still coming.

### Fixed

- Lyrics blur and dim smoothly as they move rather than in three visible steps. The depth of field
  was rounded to whole pixels so neighbouring lines could share a filter, which left a line jumping
  between a handful of levels instead of following the scroll.
- Scrubbing a track that is still loading no longer starts it from the beginning. The seek was sent
  to an engine that was not ready for it and lost, so playback began wherever the track had loaded
  and the position jumped back a moment later. It is now applied again as soon as playback starts,
  which matters most on YouTube, where a track can take seconds to come up.
- A verse growing into place no longer steps through a few sizes, and the sheet no longer settles
  with a jolt once it has finished. The growth is drawn at the size the verse ends up and scaled into
  place from its leading edge, so the text is measured and drawn once instead of once per frame, and
  every line reserves the room the sung one needs, so becoming the sung line moves nothing around it.
- The word-by-word highlight no longer slips backwards inside a word. Lyrics providers split a word
  where it is sung in two — "nothing" arrives as "no" and "thing" — and the soft trail the highlight
  carries hardened at every one of those boundaries and softened again on the next, which moved the
  visible edge back about half a character. The trail now runs the whole way across a line and only
  sharpens as the line fills.
- A verse growing into place no longer costs a dropped frame. It was animated by setting a slightly
  different text size on every frame, and both the shaped line and every rasterised glyph are keyed
  by size, so the whole verse was measured and redrawn from scratch each frame. The size now lands
  on the pixel grid, which asks for two or three sizes across the whole growth.
- Lyrics no longer hitch as a track loads or as verses scroll into view. Measuring a line asked the
  text system to shape every piece of it separately, which on Japanese, Chinese and Korean lyrics is
  one shaping call per character and, on the frame a sheet first appears, hundreds of them at once.
  A line is shaped once now, and the widths that come back also account for the kerning between one
  piece and the next, so the highlight sits exactly where the glyphs do.

## [0.19.1] - 2026-08-27

### Changed

- Sonora redraws far less of the window at once. A word-by-word lyric line, a melody break and a
  verse change each rebuilt the player bar, the sidebar and the toolbar on every frame they
  animated, and scrolling a busy screen rebuilt the same things again, so the two together could not
  keep pace. Scrolling Home or your songs while the lyrics move is smooth now.
- Sonora looks for a newer version on Linux and macOS too, where the setting for it was already
  offered but never did anything. It only tells you: installing in place stays a Windows-only path,
  because that is the only build Sonora ships an installer for. The setting starts off there, since
  a distribution or a tap can trail a release by weeks and there is nothing to act on until it
  catches up, and the notice says to update Sonora the way you installed it.

### Fixed

- Long descriptions in Settings wrap onto a second line instead of being cut off.
- The lyrics panel measures a line once per panel width rather than on every frame, and a verse well
  outside the panel holds its place without being laid out at all.

## [0.19.0] - 2026-08-27

### Added

- Right-clicking an artist now offers Play artist, Play next, Add artist to queue, Follow and Copy
  link, wherever the artist appears. It only ever offered Copy link before.
- Albums and playlists on Home and on a genre page answer a right-click with the same menu they
  have in Your Library, so a card and a row no longer disagree about what you can do with an item.
- The song page and the now-playing artwork in the player bar answer a right-click with the track
  menu. The song page had no context menu at all, and the artwork ignored the click even though the
  title beside it did not.
- Songs, albums, playlists and artists can be dropped straight onto the queue. Drop between two
  queued songs to slot them in there, or anywhere else in the pane to add them at the end.
- Sonora tells you when a newer version is out. On Windows it asks GitHub once at startup and, if
  a release is newer than the running build, floats a card in the top-left corner with the new
  version number, a link to what changed, and a choice between Later and Update. Update downloads
  the installer, checks it against the release checksums, runs it and starts Sonora again when it
  is done. The card appears once per launch and never nags mid-session, and the check can be turned
  off under Settings, About.
- Sonora reopens at the size and position it had when you closed it, and maximized if you left it
  that way. A saved position that no longer lands on a connected display is dropped, so unplugging
  a monitor cannot leave the window off screen. Wayland does not hand a window its position, so
  there only the size and the maximized state come back.
- Settings, Appearance can pick the interface font. The list is searchable and holds every font
  installed on the machine that can actually set the interface, so the script-only families a system
  carries do not clutter it, and Bundled keeps the Inter that ships with Sonora.

### Changed

- Previous restarts the track you are on once you are more than three seconds into it, and only
  steps back a track if you press it near the start. There is also nothing to step back to on the
  first track of a queue, so there it always restarts.
- New installs start with different defaults. Album art tints the theme, corners are rounded rather
  than subtle, volume normalisation is off, and lyrics are romanized for Japanese, Chinese and
  Korean only. Albums, playlists and artists open as cards, an artist's own page as a list, and both
  sidebars are a little narrower. Anything you have already set is left alone.
- The lyric line being sung is set a little larger than the rest, and grows into that size as it
  arrives instead of only brightening. Entering or leaving fullscreen no longer replays that growth
  for a line that arrived a while ago.
- Background vocals only show on the line being sung. They fade in as the line arrives and fade out
  as it leaves, instead of sitting under every line in the sheet, and the space they take opens and
  closes with them so the lines below do not jump.
- Lyrics blur and dim by how far a line sits from the one being sung on screen, not by how many
  lines away it is. The lines next to the sung one are already slightly soft, and every line further
  out is softer than the one before it, all the way to the edge of the panel. A line never fades so
  far that it cannot be read, and pointing at one still brings it back sharp. The panel also takes
  longer to carry the next line into place. Scrolling the lyrics by hand is unchanged.

### Removed

- The "Karaoke motion" setting is gone. Every word-by-word highlight now travels on the Smooth
  curve, which is what the setting defaulted to, so anyone who left it alone sees no change.

### Fixed

- Lyrics no longer run past the edge of the panel. Japanese, Chinese and Korean lines had no place to
  break, because a line was only ever split where it had a space, so a whole verse was laid out as
  one unbreakable row. They now break between characters, and never before a closing bracket or a
  mark like a comma that has to stay with the character in front of it.
- Non-Latin lyrics are set in the same weight as the rest of the text. Inter carries no Japanese,
  Chinese or Korean glyphs, so those came from whatever the system offered and arrived at regular
  weight next to bold Latin.
- Turning Karaoke lyrics on no longer widens the gaps between words. The line being sung was laid
  out one box per word so it could be highlighted piece by piece, and each box was measured on its
  own; it is now a single run per line with the highlight clipped over it, which is what every other
  line already did.
- The word-by-word highlight keeps pace with Japanese, Chinese and Korean lines, where it used to
  stall and then jump ahead to catch up. It travels on an eased curve, which reads as a flourish
  across a word of Latin letters but not across a single wide character, and lyrics for those
  languages are timed one character at a time or, worse, a whole phrase at a time: the highlight
  raced most of the way over a character and then crawled the rest. Wide characters and phrases now
  fill at an even pace, and the soft edge the highlight carries no longer hardens on every character
  it crosses, which was dragging the visible edge back half a character at a time. A word followed
  by a rest also finishes where it is sung instead of drifting on through the silence.
- Japanese, Chinese and Korean lyrics keep their spacing when a line's word timings do not line up
  with its text. Sonora fell back to spacing the words out as if they were English, which put a gap
  between every character.
- Album covers no longer leave a thin line across the player bar as they scroll past it. Card grids
  and the shelves on Home were drawing one row beyond the edge of what you can see, and a single
  pixel of it fell outside the clip.
- The Songs tab in Your Library no longer stutters on a large collection. Its play button was
  building a copy of every song in the list on every frame, so the bigger the library the worse it
  scrolled.
- A word-by-word lyric line never breaks in the middle of a word. Each word is laid out on its own
  so it would be squeezed rather than moved down when it did not fit, splitting "upon" across two
  lines as "u" and "pon". A word that does not fit now moves to the next line whole. Punctuation
  timed as its own word goes with it, so a line no longer wraps to leave a lone "?" or "," on the
  last row.
- Turning volume normalisation or gapless playback on or off keeps the song you are on. Both
  settings can only take effect on a fresh player, so Sonora used to drop the track and send you
  back to nothing; it now rebuilds the player and puts the song back where it was. A song that was
  paused stays paused rather than starting itself.
- YouTube tracks no longer leave a short silence between them. The audio YouTube serves carries a
  fraction of a second of encoder padding at each end, which nothing in the decoding stack was
  removing, so it played as a gap however early the next track was fetched. Sonora now reads how
  much to drop from the file itself and trims it.
- Imported tracks run into one another with no gap. The next track was already decoded and waiting
  behind the current one, but Sonora tore it down and started it again the moment the song changed,
  so every boundary cost a stumble.
- Spotify playback on Windows no longer hisses in the background, which was loudest at low volume.
  Sonora asked the output device for a stream it could not give and settled for the poorest sample
  format on offer instead of the one the device already runs at, so every track was played through
  a needlessly coarse output. It now opens the device at its own format, the way YouTube and
  imported tracks always have.
- Rows in the list view of Albums, Playlists and Artists can be dragged by their name. The name
  column swallowed the press, so the only place a row could be picked up from was its cover.
- Dropping something in the space between two pinned items in the sidebar, or between two queued
  songs, puts it there instead of at the end.
- The minimize and close buttons work on Windows, where a click on either did nothing. Maximize is
  still handed to Windows itself, which is what lets it restore a maximized window and open the
  Snap Layouts flyout on hover.
- Double-clicking the title bar maximizes the window and restores it when it is already maximized.
  Nothing happened on macOS before, because the first click started a window drag that swallowed
  the second.
- A lyric sheet that only says the song is instrumental is read as instrumental instead of being
  shown as the song's words, whatever case it is written in.

## [0.18.0] - 2026-08-25

### Added

- Word-by-word lyrics now come from Apple Music's own sheets first, through a public catalogue that
  needs no Apple account. They bring background vocals on their own line, the songwriters, and, on a
  duet, which of the two singers holds each line.
- A duet now reads as one. Lines sung by the second voice sit against the right edge of the panel,
  the way Apple Music lays them out, and their background vocals follow to that side. "Shallow",
  "Under Pressure", "Summer Nights" and "Ain't No Mountain High Enough" all split this way.

### Changed

- Lyrics now appear as soon as the first source answers instead of once the slowest one has. In a
  255-track library the words show up after about 50 ms rather than 840 ms, because Spotify and
  LrcLib answer in well under a tenth of a second while Kugou and NetEase take one to three.
- A sheet on screen is only ever replaced by a better one. Plain text gives way to line-by-line
  timing and line-by-line to word-by-word, so a slow karaoke sheet still takes over when it lands.
  Between two sheets of the same kind the better match wins, so Apple's words replace a karaoke
  sheet that arrived first.
- Lyrics are kept between runs, so a song you have played before shows its words with no wait at
  all. The lyrics for the next song in the queue are fetched while the current one is still
  playing, so skipping forward usually costs nothing either.
- A karaoke sheet now borrows its words from the line-synced sheet already on screen and keeps only
  the word timing, so the line breaks, capitalization, punctuation and spelling stay exactly as they
  were and the switch to word-by-word highlighting is barely visible. In a 255-track library 47 of
  the 48 karaoke sheets match up this way; one that cannot be matched is shown as its provider sent
  it. Background vocals stay on their own line under the main one, and a sheet is only reshaped when
  nearly every line of it finds a match, so a song whose two sheets disagree about whole verses keeps
  the timing its provider gave it. A sheet that carries its own background vocals or duet
  voices is left exactly as it came, since reshaping it would flatten them.
- Verses from every source are capitalized the same way, so a sheet that no other source can shape
  still reads consistently.
- A sheet that appears part-way into a song puts the verse being sung straight where it belongs
  instead of scrolling down to it from the top. Verse-to-verse scrolling while a song plays is
  unchanged.
- Verses now ease into and out of focus as the song moves on, rather than snapping between sharp and
  blurred on the frame the line changes. The notes marking an instrumental break blur along with the
  verses around them instead of staying sharp.
- Settings gained "Karaoke motion", which chooses how the word-by-word highlight travels across each
  word: Steady keeps the constant speed it has always used, while Gentle, Smooth, Snappy and Glide
  ease it over a longer stretch, each easing off as it reaches the next word. Words whose timings sit
  on top of each other used to flip instantly; every eased setting sweeps them over about 150 ms
  instead, and a word is still fully lit by the time the next one starts, however long it is held.
- A verse now stays lit until the next one begins, rather than dimming the moment its last word has
  been sung. There is always a current verse on screen, so the gap between two karaoke lines no
  longer leaves the panel with nothing highlighted. An instrumental break still shows its notes in
  place of a verse.
- A karaoke line fades out when it finishes the same way a line-timed one does. It used to drop
  straight to its dimmed colour the moment the word-by-word highlight stopped drawing, and the
  panel briefly treated the pause between two karaoke lines as though the song had gone back to the
  first verse.

### Fixed

- The last word of a karaoke line is fully lit by the time the line ends. Every eased karaoke
  motion stretched the last sweep past the word itself, so a line that handed over to the next one
  mid-sweep lit its remaining words in a single frame.
- The soft edge trailing the karaoke highlight now narrows as the highlight lands on the end of a
  word, rather than disappearing in one frame once the word is fully lit.
- Credits are no longer shown as lyrics. Sheets that opened with a title and artist line, a version
  tag such as "Edited Version", a copyright notice, or a block of "Produced by", "Recorded by" and
  per-instrument credits now start at the first sung line.
- Right-clicking the song title in fullscreen opens the track menu when the window is too narrow to
  show the lyrics beside the artwork. Only the wider layout answered a right-click before.

## [0.17.1] - 2026-08-25

### Added

- The lyrics panel tells an instrumental track apart from one whose lyrics are simply missing: a
  guitar and "This song is instrumental" when a lyrics provider says the track has no words, and a
  crossed-out microphone and "No lyrics found, sorry!" when nobody has them.

### Changed

- Karaoke lyrics now come from Kugou as well as NetEase Cloud Music, and Spotify hands over its
  own lyrics for the track it is playing, matched by track rather than by title. Across a
  255-track library that lifts word-by-word coverage from 55% to 78% and leaves NetEase supplying
  a fifth of it rather than nearly all.
- The AMLL community database is no longer queried: it held a matching sheet for one track in a
  255-track library while costing a request for every track played.
- The lyric line being left behind fades out quicker than the incoming line fades in.

### Fixed

- Japanese romanized lyrics now read as words rather than as fragments: kanji keep their word
  readings (君 is "kimi", not "kun"), verb endings stay attached to their stem ("oshietekureta"
  instead of "oshie tekureta"), particles are romanized as they are spoken ("wa" for は, "o" for
  を), and small つ doubles the next consonant instead of appearing as "tsu".
- NetEase sheets no longer render their own metadata as lyrics: a leading "artist - title" line or
  a Title/Album/By block is dropped, and doubled spacing between words is collapsed.
- A sheet whose header names a different song is rejected, so a mismatched upload no longer
  replaces the right lyrics.
- Lyrics typed with lookalike Cyrillic letters are folded back to Latin, so they read as the words
  they imitate instead of picking up a spurious romanized line beneath them.
- Background vocal lines no longer show doubled spacing once they start being sung, and stray
  markup such as "<-3>" left in an upload is dropped instead of appearing mid-verse.

## [0.17.0] - 2026-08-24

### Added

- The theme picker offers a System option that follows the operating system's light or dark
  appearance, switching automatically when it changes.
- Lyrics now also come from the AMLL community database and NetEase Cloud Music alongside LrcLib,
  and the best match is chosen more reliably: the album is taken into account, truncated uploads
  fall behind, duplicate uploads collapse into one entry, and word-synced lyrics win over
  line-synced ones.
- The lyrics panel names its source and the songwriters beneath the verses.
- Word-synced lyrics light up word by word as they are sung, with a soft sweep across each word.
  Line-synced lyrics keep the existing line highlight.
- Background vocals in parentheses render as their own smaller line beneath the verse, with their
  own timing, and standalone echo lines attach to the verse they answer.
- Lyrics in Japanese, Chinese, Korean, Cyrillic, Greek or Arabic can show a romanized
  pronunciation line, switchable per writing system in Settings → Playback.
- Long instrumental breaks show notes in the lyrics panel that light up as the break plays out;
  clicking them seeks to the start of the break.
- Karaoke word highlighting can be turned off in Settings → Playback.
- Word-synced lyrics appear as soon as the first provider answers instead of waiting for the
  slowest one.
- Windows releases ship an installer alongside the portable binary.

### Changed

- The fullscreen panel switcher and volume popup are solid instead of translucent and frosted, so
  they read clearly over artwork.
- Lyric matching drops hits whose title, artist or length do not fit the playing track, along with
  sheets that are mostly stretched shouting, and section labels such as [Chorus] no longer render
  as verses.
- The playback clock eases toward corrections from the engine instead of snapping, so lyrics and
  the seek bar never jump backwards mid-word.
- The active lyric line brightens in and the previous one dims out with a short transition.

### Fixed

- Audio opens with the device's own output configuration, so devices that reject the previously
  assumed format play again.
- The volume bubble stays put while dragging, and fullscreen seeks preview the target position
  instead of waiting for the engine to catch up.

## [0.16.3] - 2026-08-24

### Fixed

- The About the artist dialog now shows the full biography in a scrollable pane that fades out at
  the bottom, instead of only the artist's name.
- Dialogs no longer spill past the window on narrow viewports; they always keep a margin from the
  edges.
- Synced lyrics hold the first and last line at the same follow position as every other line,
  instead of leaving them stuck at the top or the bottom of the panel.

## [0.16.2] - 2026-08-23

### Added

- Fullscreen controls fade away after a few seconds without mouse or keyboard activity, leaving
  only the cover, the track title and artists, and the lyrics or queue panel; the cover grows into
  the freed space. Any activity brings them back.

### Changed

- Track tables start out with roomier title, artist and album columns, so a fresh install needs
  less dragging before it reads well.
- In fullscreen, the cover column and the lyrics or queue panel now split the window evenly, with
  the same spacing between them as around them.

## [0.16.1] - 2026-08-22

### Added

- Playlists show when each track was added, in a sortable Date added column.

### Fixed

- The play overlay and cover darkening now really do appear on queue rows — the artwork was
  painted over them.
- Long single-artist names in a table are cut with an ellipsis instead of being sliced mid-letter.

## [0.16.0] - 2026-08-22

### Added

- Removing a track from a playlist shows a confirmation toast, mirroring the one for adding.

### Changed

- Track rows look and behave the same everywhere — queue, search results and quick picks share
  one entry: artwork with a play overlay on hover, a hover-underlined title, artist links, and in
  the queue a remove button on the right.
- Album, playlist and artist cards are built from one shared piece, so shelves, the library grid
  and search results no longer drift apart in typography or behaviour.

### Fixed

- The play overlay on track rows appears when you point at the row — including the queue, where it
  never showed — and its tooltip no longer pops over rows that are not being pointed at.
- Clicking the play control on a paused track resumes it from where it stopped; quick picks and
  search used to restart the track from the beginning.
- Queue rows no longer vanish abruptly inside the edge fade — they now dissolve with it — and the
  queue scrollbar is no longer dimmed by that fade.
- The library says when a section failed to load instead of presenting an empty table that looks
  like an empty library, and it says so per section — songs can arrive while artists fail.
- Removing a track from a playlist updates the playlist everywhere at once; the track count and
  the "Add to playlist" menu used to keep the old state until a full reload.
- A failed search no longer leaves its error on screen after signing out.
- Disabled buttons no longer show tooltips.
- Switches sit pixel-exact inside their track.
- YouTube Music plays again. YouTube stopped serving the clients Sonora asked for: the download of
  every track was refused part-way through, and the fallback it tried next was refused outright. A
  signed-in session now streams through the YouTube Music client itself, which also hands over a
  better stream — 256 kbps instead of 128. Without an account Sonora asks as a headset would, with a
  visitor id issued by YouTube rather than one it made up.
- Playing without a YouTube account says so once instead of failing track after track. YouTube now
  turns anonymous listeners away from most music, and Sonora used to work through the whole queue,
  waiting six seconds between refusals. It now stops at the first one and asks you to sign in.
- A signed-in YouTube session survives a restart. Sonora used to keep the cookies it copied from
  your browser the day you signed in, and YouTube rotates those every few hours, so your library
  quietly went missing. When you signed in through a browser, Sonora now re-reads its cookies each
  time it starts and keeps the copy fresh.
- Playing after the app had been open for a long time no longer says the track cannot be played.
  Suspending the machine, or any long enough network break, killed Sonora's connection to Spotify for
  good and every track after that failed to load. Sonora now notices the connection went stale and
  reconnects on its own, keeping the track you were on and resuming it where it stopped.

## [0.15.0] - 2026-08-16

### Added

- Appearance settings carry a Reduce motion choice — follow the system, always or never — so you can
  decide up front whether Sonora animates its interface.
- Appearance settings also carry an Animation speed choice — slow, standard or quick — that stretches
  or tightens every interface animation to taste.
- Fullscreen is a real player now: large artwork that swaps to the album's high-resolution cover as
  soon as it arrives, the track and its artists, a seek bar, transport controls, and a pill that
  puts lyrics or the queue beside the artwork — the same lyrics and queue as the side panel, with
  everything they can do. On a narrow window the chosen panel takes over the whole body instead.
  Press `f` to go fullscreen and Escape to come back to wherever you were.
- Lyrics read like a stage now: the lines around the one being sung are softly blurred, the line
  under the pointer sharpens as you reach for it, and the top and bottom of the list fade out
  instead of being cut off. Hovering a line still seeks to it.
- Appearance settings gained an Advanced group, starting with an adaptive context menu. Turned on,
  a track's menu leaves out what the row already shows — its album or its artist. It ships off.

### Changed

- Switches now slide and fade between on and off instead of snapping, at a fixed control speed that
  the animation speed setting deliberately leaves alone.
- Long lists, grids and the home shelves cost far less to draw, so scrolling them stays smooth
  where it used to stutter. Sorting and filtering a large library got cheaper too.
- A sign-in that fails now explains itself in plain words on a small card, on the login screen and in
  account settings — being outside your account country, an expired session, no connection, a
  cancelled browser approval — instead of showing the raw message from the streaming library. An
  unrecognised failure is trimmed down to one readable sentence too.

### Fixed

- Signing in with an account that has no Spotify Premium closed Sonora outright, and it kept closing
  on every launch until the cached session was deleted by hand. Sonora now stays open, forgets that
  session and explains on the login screen that streaming needs Premium.
- The volume percentage now sits above the slider handle instead of trailing the pointer, so it
  reads as a label on the handle you are dragging.
- A shelf on home — Your Mood Mixes — arrived from Spotify with no names and no covers and drew as a
  row of blank cards. Those mixes are now filled in from the playlists themselves, in the background,
  so the rest of home appears straight away.
- The window buttons on macOS sat in the wrong place.

## [0.14.0] - 2026-08-14

### Added

- Searching now reaches the whole catalogue for albums and playlists, not just the ones your library
  already knows about. The third column of results holds both, tagged so you can tell them apart,
  and a playlist behaves like one everywhere: open it, play it, pin it or right-click it for the
  usual menu. Albums and playlists you have saved still come first. Spotify and YouTube Music both
  answer these searches from their own catalogue.

### Changed

- The songs, artists and albums columns in search scroll smoothly however many matches come back,
  and each column still scrolls on its own.

### Fixed

- Sonora sat redrawing the window as fast as the screen allowed whenever the lyrics panel was open,
  heating the machine and draining the battery while nothing on screen was moving. It now rests when
  there is nothing to draw.
- When Spotify ships a new build of its web player, album, artist and search pages recover on the
  next attempt instead of failing for hours.

## [0.13.0] - 2026-08-14

### Added

- Sonora remembers what you were listening to. Reopen it and the track you left off on is waiting,
  paused where you stopped, with the rest of the queue and the tracks you already heard still in
  place. It is readied silently in the background, so press play and the music starts from that
  second at once, without the progress bar sliding into place first.
- Double-clicking a word in any text field selects it, and a third click selects everything in the
  field.
- The search field carries a clear button while it holds text, so one click empties it and brings
  the full list back.

### Changed

- The home feed, genre pages and the genre grid in search scroll and resize without stuttering,
  however many shelves the feed carries.
- The single-column search results scroll smoothly however many matches come back, because only the
  rows on screen are drawn.

### Fixed

- Switching music service, or signing out, now clears the queue, the history and the current track,
  so nothing from one service is left sitting in the player when you move to another. Music from
  your imported folder keeps playing.
- YouTube tracks that refused to play now do. When YouTube turns down the quick route, Sonora
  works out the stream signature itself and plays the track anyway, often at a higher bitrate.
- Pinned items now belong to the service they came from, so switching service shows that service's
  pins alongside your imported ones instead of dead rows that failed to open. Switching back brings
  the earlier pins straight back, and existing pins are cleared once on this upgrade.
- Search results no longer all look like the track that is playing: only the song actually playing
  is highlighted and shows a pause button.
- Song titles in search results are readable again instead of being cut after a few letters: the
  three columns only appear once there is real room for them, and a song's duration no longer takes
  space away from its title.
- Every search result answers a right-click now, not just songs. Artists and albums open the same
  context menu they have elsewhere in the app, in the combined list as well as the three columns.
- The genre grid on search scrolls all the way to its end, so the last row of plates no longer sits
  flush against the player bar with its bottom cut off.
- Album, playlist and artist lists in your library end with the same breathing room as every other
  page instead of stopping against the player bar.

## [0.12.1] - 2026-08-13

### Fixed

- The queue scrolls with the same glide as the rest of the app instead of jumping.
- The language picker is wide enough for its search field.

## [0.12.0] - 2026-08-13

### Added

- Search now opens on a grid of genres, and every genre leads to its own page of playlists, albums
  and sub-genres, in cards or in a compact list.
- The home page carries a feed from the service you are signed in to — daily and artist mixes,
  editorial playlists and discovery shelves — with placeholder shelves while it loads, so the page
  is useful before you like a single song.
- German and French translations.
- The language picker has a search field, so a language is one keystroke away instead of a scroll.

### Changed

- Scrolling glides to a stop instead of jumping, at the same speed on any refresh rate. Holding
  Shift over a shelf scrolls it sideways, and a shelf no longer steals a plain wheel scroll.
- Searching keeps what is already in your library above the catalogue results, so a match stops
  sinking the moment the service answers.
- Artist names in the narrow search layout are links again, and a table column stays hidden when
  no row carries a value for it.
- Sonora describes itself as a music streaming client rather than a Spotify client.

### Fixed

- Home, the genre pages and the genre grid only build what is on screen, which removes the stall
  on pages with many covers.
- Opening a genre on YouTube Music no longer crashes on the texture atlas.
- Genre pages that carry nothing playable, and podcast-only entries, disappear from the grid by
  themselves.
- The Nix package installs the released binary instead of wrapping the loader, so audio mixers and
  process lists show Sonora rather than ld-linux.

## [0.11.0] - 2026-08-13

### Added

- Importing a YouTube Music session, or pasting cookies, now asks which Google account to use when
  the session is signed in to more than one, and Sonora stays on the account that was picked.
- The "Paste cookies manually" dialog spells out where the value comes from — which request to open
  in the developer tools, which header to copy, and which cookies the value has to carry.

### Changed

- Importing a browser session is limited to Firefox-based browsers, which the login screen now says
  under the button. Chrome, Edge, Brave and the other Chromium browsers are no longer offered;
  paste the cookies manually to sign in from one of those.
- Connecting a service from the settings now happens there: the cookie dialog, the browser and
  account pickers and a cancel button all appear in Manage accounts, and a failed attempt reports
  the reason on that service's card.
- The queue and the lyrics are opened from a pair of buttons in the player bar instead of the
  floating pills inside the sidebar, and pressing the button of the panel already on screen closes
  the sidebar again.
- An artist page opens with the same card deck the home screen uses for quick picks: 30 popular
  songs across paged columns of five, each card playing the artist's popular list from that song and
  showing the track length. Names below a title appear only where the song is shared with someone
  else. A button in the toolbar switches the section back to the old table, and the choice is
  remembered.
- The card deck keeps one height whatever it holds — a short last page leaves empty rows instead of
  shrinking — and quick picks on the home screen now mixes 30 songs to fill it.
- The artist page reads as an overview: the table view lists five songs and expands to ten, releases
  show two rows and expand to the whole discography, and the artist's biography closes the page in
  the same card the song page uses.
- The "About the artist" card clamps the biography to three lines and opens the full text in a
  dialog; from a song page that dialog also offers a jump to the artist.
- The library lists what changed last first: saved albums carry the date they were saved, playlists
  the date they were last edited, and albums, playlists and followed artists all open sorted by that
  date until a different sort is chosen. Both dates are new sortable columns.
- A narrowing table now gives up one column at a time, in order of how much each column matters,
  instead of dropping three of them at one width and squeezing the rest. The artist of a song is the
  first to go, since the album column carries the same information.

### Fixed

- Connecting a service from the settings no longer throws you onto the login screen, and a failure
  no longer signs you out of the service you were already using.
- Waiting for a browser authorization can be cancelled instead of leaving the app stuck until it is
  restarted, and cancelling now shuts the callback server down. Signing in again used to fail with
  "Address already in use" until Sonora was restarted.
- Cancelling a sign-in no longer flashes the empty library behind the login screen.
- Artwork that does not arrive square — an artist portrait, a cover embedded in a local file — is
  cropped to its middle instead of spilling out of its frame, so a round portrait is round again.
- A pinned table header no longer trembles by a pixel while the page scrolls, and the wheel now
  works over the header and over a column edge instead of stopping there.
- An artist page lists the whole discography — every album, single, compilation and alternate
  edition such as a deluxe or anniversary release — instead of only the most recent releases.

## [0.10.0] - 2026-08-12

### Added

- Anything can be pinned to the sidebar. Drag an album, artist, playlist or song out of a grid, a
  table, a search result, the queue or a page header and drop it into the left sidebar; it stays
  there across restarts, reorders by dragging, and opens a context menu that matches what it is.
- Playlists that arrive without artwork get a cover of their own, stitched together from the first
  four tracks and kept on disk so it is built only once.
- Content cards carry a play control on their artwork — a button in the corner of a tile, a dimmed
  cover on a row — and it stays visible while that item is playing.
- The left sidebar scrolls once its contents outgrow the panel.
- Local music reads more formats, gains its own toolbar, and keeps the list header in place while
  scrolling.
- A playlist that already holds a track marks it, and adding a second copy asks first.

### Changed

- Playlist covers are fetched at the largest size the service offers rather than the smallest.
- The appearance settings put the opacity and adaptive theme switches above the font size.

### Fixed

- The edge used to resize a side panel no longer competes with the row sitting underneath it.
- A playlist that lists the same track more than once keeps every copy.
- The lyrics pane returns to the top when a new track starts, and its scrollbar stays asleep until
  it is needed.
- A menu item that carries only a tick no longer reserves room for an icon beside it.
- Rounded corners nest correctly inside the container that clips them.

## [0.9.0] - 2026-08-11

### Added

- Sonora can play the music already on this device: point it at a folder in the settings and its
  files show up as tracks, albums and artists next to the streaming services.
- The right sidebar shows the lyrics of the playing track next to the queue, switched with a pair of
  floating pills at its foot. Timed lyrics highlight the line being sung, scroll along with it, and
  jump playback to a line when it is clicked.

### Changed

- The right sidebar is opened from the toolbar rather than the player bar, and the player bar button
  in its place opens fullscreen instead.
- A narrow window drops the right sidebar entirely rather than letting it cover the page; lyrics and
  the queue live in fullscreen there.

## [0.8.0] - 2026-08-11

### Added

- Sonora can now sign in to YouTube Music as an alternative to Spotify. The login screen offers
  both services; YouTube Music can be browsed as a guest, connected by importing an existing
  browser session, or connected by pasting cookies, and the whole library — liked songs,
  playlists, albums, artists, search, and radio — works through the same interface.
- The general settings gain a "Manage accounts" section: every service is listed with its own sign
  out, switching to a service already connected takes effect immediately, and a service that is not
  connected yet offers its sign-in options right there — including importing from a named browser.
- The login screen puts each service in its own column with guest mode below them, and importing a
  YouTube Music session asks which browser to read it from — Firefox, Zen, LibreWolf, Floorp,
  Waterfox, Mullvad, Tor, Pale Moon, Basilisk, SeaMonkey, Chrome, Chromium, Brave, Edge, Vivaldi,
  Opera, Yandex, Arc, Thorium and Helium are recognised, including Flatpak and Snap installs.
- YouTube Music albums and playlists play the album audio of a song rather than its music video, so
  a track lasts as long as its listed length.
- Switching, pausing, resuming, and seeking a YouTube Music track fade in and out instead of
  clicking, the previous track stops the moment a new one is picked, and the transport stays
  responsive while the next track loads.

### Changed

- Release cards on an artist page show the release year instead of repeating the artist's name.

### Fixed

- A disabled button reads clearly instead of fading its label into its own background.
- Pasting YouTube Music cookies happens in a dialog that can be dismissed, so a sign-in started by
  mistake no longer leaves the login screen waiting for input.
- Signing out of one service switches to another service still connected, and only falls back to the
  login screen once nothing is connected.
- YouTube Music playlists you own are recognised as yours, so renaming, changing visibility and
  deleting are offered instead of an unsupported "remove from library" that always failed.
- Creating a YouTube Music playlist reports success instead of an error, and the new playlist
  appears straight away rather than after a refresh.
- Removing a track from a YouTube Music playlist works for tracks whose music video was swapped for
  its album audio.
- A YouTube Music playlist you own no longer lists its privacy setting as its owner.
- The player switches to the next YouTube Music track the moment the previous one ends, instead of
  lagging up to half a second behind the audio.
- A YouTube Music session whose saved cookies stopped working falls back to guest browsing or the
  login screen instead of failing with an error.

## [0.7.0] - 2026-08-10

### Added

- Sonora keeps a log file at `$XDG_STATE_HOME/sonora/sonora.log`, so a problem noticed after hours of
  use can still be diagnosed without having started the app from a terminal.
- Playback failures explain themselves: a track that cannot be played is named in a toast, and if
  Spotify refuses the account playback keys entirely, Sonora says so once and stops instead of
  failing through track after track.

### Fixed

- Sonora holds on to far less memory during long listening sessions: cover art it has not shown for
  a while is released instead of being kept until the app closes, and cover art whose page was left
  before the download finished no longer stays in memory for the rest of the session.
- The left sidebar keeps the width you gave it. A window too narrow to fit it now hides it and brings
  it back at that same width, instead of squeezing it down to its narrowest and forgetting the width
  you had; it can still be resized while it sits over the content.
- Card views stay responsive in large libraries: album, song and playlist grids now draw only the
  rows on screen, so resizing the window no longer stutters or reloads covers, and an artist's
  discography opens without a pause.

## [0.6.0] - 2026-08-10

### Added

- Sonora answers the system media controls: media keys, the desktop's now-playing widget and
  lock-screen controls can play, pause, skip, seek and set the volume, and they show the current
  track with its cover art.
- Spotify links open in Sonora: a `spotify:` link to a track, album, playlist or artist opens that
  page, handing it to the window already running instead of starting a second one.

### Changed

- The app presents itself as Sonora rather than sonora, in the window title, the application menu
  and the Windows file properties.

## [0.5.0] - 2026-08-09

### Added

- Albums and playlists can be added to and removed from the library, from their context menu and
  from a heart button beside Play on their page.
- A transparent window background, with an opacity slider under Appearance settings.
- Settings are split into General, Appearance, Playback and About tabs, reachable from the sidebar.
- Copy link actions for tracks, albums, playlists and artists.
- Monthly listeners on the artist page, and play counts beside an artist's popular tracks.
- Toasts confirming queue and playlist additions.
- The volume can be set by scrolling the mouse wheel over the volume control.
- Turning on radio appends what it will play to the queue and lists it under a Similar tracks
  section, picked from the last track you queued. Those tracks play, reorder and can be removed like
  any other queue entry.
- Tooltips on icon-only controls across the player, title bar, toolbar and queue.
- The next track is fetched before the current one ends, so it starts without a gap.
- Gapless playback, on by default and switchable under Playback settings: an album runs from one
  track into the next the way it was sequenced, instead of being cut at the track boundary.

### Changed

- Settings that are on or off are switches instead of text buttons.
- Context menu entries are grouped into sections separated by a rule.
- The sidebar always collapses when the window gets narrow; the setting that governed it is gone.
- Skipping quickly through several tracks only loads the one you stop on.
- The seek and volume sliders have a taller grab area, so they are easier to hit without looking
  any thicker.
- Library cards are virtualized, artist release artwork loads only once it is scrolled to, and the
  artwork image cache is bounded, so large libraries stay responsive.
- Headings, quick pick titles and queue track names are lighter and no longer bold.
- Releases ship static Inter faces instead of the variable font.
- Song, artist and album pages load their details in fewer requests.

### Fixed

- Radio builds its set of similar tracks once, instead of replacing it on every track it plays.
- Durations in search results stay on one line.
- Library cards keep their scroll position when you come back to them.
- The settings menu in the sidebar folds away when you navigate off settings.
- The Play button on a page plays the list as it is shown, so filtering or sorting no longer starts
  a track that is not in view.
- An empty library section says so instead of showing a bare table, and a filter that matches
  nothing says that too.
- Quick picks asks you to like a few songs once the library has loaded, instead of pulsing
  placeholders forever.
- The no-matches note in search lines up with the results above it.
- Clicking a dropdown trigger below the title bar closes its menu instead of leaving it open.
- Releases on the artist page answer to a right-click with the album menu.
- The percentage and timecode bubbles no longer appear below a slider, where a click would not land.
- Rows in quick picks, the queue and search results are inset by the same amount on all four sides,
  instead of drifting a pixel between the top and the bottom.
- Timestamps an hour or longer carry an hours field instead of overflowing the minutes.
- Track menus no longer offer a link to the page that is already open.
- A right-click on a table row no longer also opens the menu behind it.
- Artist release artwork no longer disappears while the page scrolls.
- The library card grid is padded on both sides.
- Play counts of zero are treated as unknown rather than shown as zero.

## [0.4.1] - 2026-08-09

### Added

- An About page crediting the team.

### Changed

- Shuffle, repeat and whether the queue panel is open are remembered between sessions.

### Fixed

- Play next inserts after the current track instead of appending to the queue.
- Resizing one side panel no longer resizes the other.
- A panel responds only to its own drag grip.
- A button label truncates instead of overflowing its button.
- Long song metadata is contained rather than spilling out of its row.

## [0.4.0] - 2026-08-09

### Added

- Playlist management: create, rename, delete, change visibility, and add or remove tracks.
- Albums and playlists can be queued as a whole from their menus.
- Library cards are laid out on a grid that adapts its column count to the space available.
- Toasts above the player report playlist changes.

### Changed

- Item menus are built from one shared definition rather than per-screen copies.
- Track columns are composed from one shared set across every table.
- Playlist edits update the library in place instead of reloading it.
- The library Songs tab stays in list mode, where a card grid adds nothing.
- The text input moved into the design system, and side panels are built on one panel primitive.

### Fixed

- Radio started from a search result is seeded with the track that was picked.
- A newly created playlist is named on creation instead of appearing untitled.

## [0.3.0] - 2026-08-08

### Added

- Columns can be reordered by dragging a header and resized by dragging its edge. Widths, order,
  hidden columns and the active sort are remembered per table between sessions.
- Library sections switch between the table and a card grid through a new View control, remembered
  per section.
- A sort control in the toolbar, so sorting works in card mode as well as in the table.
- Card mode groups rows under first-letter or year headings when the active sort is groupable.
- Album and playlist artwork carries a Play button that starts, pauses and resumes in place.
- Go to album and Go to artist in the track context menu; the latter opens a submenu when a track
  has several artists.
- Queued tracks gained clickable artists, a remove button on hover and the full track menu.
- Liked tracks, with like icons shown on tracks inside albums and playlists.

### Changed

- Track, album and playlist cards are now one primitive rather than four parallel implementations.
- Right-click context menus are a separate element from button dropdowns.
- Every icon was refreshed from Lucide 1.30.0, and the sidebar toggle moved to the panel-left family
  so its divider and arrow match a left-hand panel.
- Album cards show the artist instead of the release type.

### Fixed

- Column headers no longer overlap each other; a column either shows its full heading or is dropped.
- Clicking a menu trigger a second time closes the menu instead of reopening it.
- Selecting an option no longer dismisses the filters, columns or sort dropdown, so several options
  can be picked and the duration slider can be dragged.
- Right-clicking another row moves the context menu in one click.
- Submenus no longer block clicks across the whole window.
- Ghost and outline buttons show a visible hover on the player bar, which is painted in the same
  colour their hover used to be.

## [0.2.0] - 2026-08-07

### Added

- Added an About tab in settings carrying the copyright, the warranty disclaimer and links to the
  license and the source.
- Added `THIRD-PARTY.md`, listing every bundled dependency and the full text of every license.
  Packages and release archives now ship it alongside the Inter and Lucide license files.
- Added a Nix package that installs the prebuilt release binary instead of compiling GPUI.

### Changed

- **Licensing.** Sonora is now released under the GNU General Public License version 3 or later.
  Earlier releases carried no license file at all, which left them undistributable; GPUI depends on
  `zlog` and `ztracing` from the Zed repository, both GPL-3.0-or-later, so every binary ever built
  from this tree was already covered by the GPL. Versions 0.1.0 and 0.1.1 are therefore to be read
  as GPL-3.0-or-later as well.

### Fixed

- Spaced the sidebar tabs apart and drew menus on the popover surface.

## [0.1.1] - 2026-08-07

### Added

- Localized the interface with Fluent, shipping English, Russian, Ukrainian and Polish.
- Added a language setting that follows the system locale by default.
- Added an application icon for macOS, Linux and the disk image.

### Changed

- Releases now ship bare executables for Linux and Windows and a universal disk image for macOS.
- Shuffle moved into the queue, so the queue panel shows the order that will actually play.

### Fixed

- Capped the volume taper at unity gain; the top of the slider no longer clips.
- Aligned the scrubber thumb with the pointer across the whole track.

## [0.1.0] - 2026-08-07

Initial release: a native Spotify client with playback, an interactive queue, the saved library,
search, album, playlist, artist and song pages, context menus and adaptive theming.

[unreleased]: https://github.com/sonorahq/sonora/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/sonorahq/sonora/compare/v0.55.2...v1.0.0
[0.55.2]: https://github.com/sonorahq/sonora/compare/v0.55.1...v0.55.2
[0.55.1]: https://github.com/sonorahq/sonora/compare/v0.55.0...v0.55.1
[0.55.0]: https://github.com/sonorahq/sonora/compare/v0.54.0...v0.55.0
[0.54.0]: https://github.com/sonorahq/sonora/compare/v0.53.0...v0.54.0
[0.53.0]: https://github.com/sonorahq/sonora/compare/v0.52.0...v0.53.0
[0.52.0]: https://github.com/sonorahq/sonora/compare/v0.51.1...v0.52.0
[0.51.1]: https://github.com/sonorahq/sonora/compare/v0.51.0...v0.51.1
[0.51.0]: https://github.com/sonorahq/sonora/compare/v0.50.3...v0.51.0
[0.50.3]: https://github.com/sonorahq/sonora/compare/v0.50.2...v0.50.3
[0.50.2]: https://github.com/sonorahq/sonora/compare/v0.50.1...v0.50.2
[0.50.1]: https://github.com/sonorahq/sonora/compare/v0.50.0...v0.50.1
[0.50.0]: https://github.com/sonorahq/sonora/compare/v0.49.1...v0.50.0
[0.49.1]: https://github.com/sonorahq/sonora/compare/v0.49.0...v0.49.1
[0.49.0]: https://github.com/sonorahq/sonora/compare/v0.48.1...v0.49.0
[0.48.1]: https://github.com/sonorahq/sonora/compare/v0.48.0...v0.48.1
[0.48.0]: https://github.com/sonorahq/sonora/compare/v0.47.0...v0.48.0
[0.47.0]: https://github.com/sonorahq/sonora/compare/v0.46.0...v0.47.0
[0.46.0]: https://github.com/sonorahq/sonora/compare/v0.45.0...v0.46.0
[0.45.0]: https://github.com/sonorahq/sonora/compare/v0.44.2...v0.45.0
[0.44.2]: https://github.com/sonorahq/sonora/compare/v0.44.1...v0.44.2
[0.44.1]: https://github.com/sonorahq/sonora/compare/v0.44.0...v0.44.1
[0.44.0]: https://github.com/sonorahq/sonora/compare/v0.43.0...v0.44.0
[0.43.0]: https://github.com/sonorahq/sonora/compare/v0.42.2...v0.43.0
[0.42.2]: https://github.com/sonorahq/sonora/compare/v0.42.1...v0.42.2
[0.42.1]: https://github.com/sonorahq/sonora/compare/v0.42.0...v0.42.1
[0.42.0]: https://github.com/sonorahq/sonora/compare/v0.41.0...v0.42.0
[0.41.0]: https://github.com/sonorahq/sonora/compare/v0.40.0...v0.41.0
[0.40.0]: https://github.com/sonorahq/sonora/compare/v0.39.0...v0.40.0
[0.39.0]: https://github.com/sonorahq/sonora/compare/v0.38.0...v0.39.0
[0.38.0]: https://github.com/sonorahq/sonora/compare/v0.37.0...v0.38.0
[0.37.0]: https://github.com/sonorahq/sonora/compare/v0.36.0...v0.37.0
[0.36.0]: https://github.com/sonorahq/sonora/compare/v0.35.0...v0.36.0
[0.35.0]: https://github.com/sonorahq/sonora/compare/v0.34.4...v0.35.0
[0.34.4]: https://github.com/sonorahq/sonora/compare/v0.34.3...v0.34.4
[0.34.3]: https://github.com/sonorahq/sonora/compare/v0.34.2...v0.34.3
[0.34.2]: https://github.com/sonorahq/sonora/compare/v0.34.1...v0.34.2
[0.34.1]: https://github.com/sonorahq/sonora/compare/v0.34.0...v0.34.1
[0.34.0]: https://github.com/sonorahq/sonora/compare/v0.33.0...v0.34.0
[0.33.0]: https://github.com/sonorahq/sonora/compare/v0.32.0...v0.33.0
[0.32.0]: https://github.com/sonorahq/sonora/compare/v0.31.0...v0.32.0
[0.31.0]: https://github.com/sonorahq/sonora/compare/v0.30.0...v0.31.0
[0.30.0]: https://github.com/sonorahq/sonora/compare/v0.29.0...v0.30.0
[0.29.0]: https://github.com/sonorahq/sonora/compare/v0.28.1...v0.29.0
[0.28.1]: https://github.com/sonorahq/sonora/compare/v0.28.0...v0.28.1
[0.28.0]: https://github.com/sonorahq/sonora/compare/v0.27.0...v0.28.0
[0.27.0]: https://github.com/sonorahq/sonora/compare/v0.26.0...v0.27.0
[0.26.0]: https://github.com/sonorahq/sonora/compare/v0.25.0...v0.26.0
[0.25.0]: https://github.com/sonorahq/sonora/compare/v0.24.1...v0.25.0
[0.24.1]: https://github.com/sonorahq/sonora/compare/v0.24.0...v0.24.1
[0.24.0]: https://github.com/sonorahq/sonora/compare/v0.23.0...v0.24.0
[0.23.0]: https://github.com/sonorahq/sonora/compare/v0.22.0...v0.23.0
[0.22.0]: https://github.com/sonorahq/sonora/compare/v0.21.0...v0.22.0
[0.21.0]: https://github.com/sonorahq/sonora/compare/v0.20.0...v0.21.0
[0.20.0]: https://github.com/sonorahq/sonora/compare/v0.19.1...v0.20.0
[0.19.1]: https://github.com/sonorahq/sonora/compare/v0.19.0...v0.19.1
[0.19.0]: https://github.com/sonorahq/sonora/compare/v0.18.0...v0.19.0
[0.18.0]: https://github.com/sonorahq/sonora/compare/v0.17.1...v0.18.0
[0.17.1]: https://github.com/sonorahq/sonora/compare/v0.17.0...v0.17.1
[0.17.0]: https://github.com/sonorahq/sonora/compare/v0.16.3...v0.17.0
[0.16.3]: https://github.com/sonorahq/sonora/compare/v0.16.2...v0.16.3
[0.16.2]: https://github.com/sonorahq/sonora/compare/v0.16.1...v0.16.2
[0.16.1]: https://github.com/sonorahq/sonora/compare/v0.16.0...v0.16.1
[0.16.0]: https://github.com/sonorahq/sonora/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/sonorahq/sonora/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/sonorahq/sonora/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/sonorahq/sonora/compare/v0.12.1...v0.13.0
[0.12.1]: https://github.com/sonorahq/sonora/compare/v0.12.0...v0.12.1
[0.12.0]: https://github.com/sonorahq/sonora/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/sonorahq/sonora/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/sonorahq/sonora/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/sonorahq/sonora/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/sonorahq/sonora/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/sonorahq/sonora/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/sonorahq/sonora/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/sonorahq/sonora/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/sonorahq/sonora/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/sonorahq/sonora/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/sonorahq/sonora/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/sonorahq/sonora/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/sonorahq/sonora/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/sonorahq/sonora/releases/tag/v0.1.0
