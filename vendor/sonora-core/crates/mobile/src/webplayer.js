// Runs on every page of music.apple.com that the app's hidden web view opens, before Apple's own
// scripts. It drives the MusicKit instance Apple's web player sets up there and reports what that
// one does. `webplayer.rs` calls `window.sonoraPlayer` and reads the reports.
(() => {
  if (window !== window.top || location.hostname !== 'music.apple.com' || window.sonoraPlayer) return;

  // How long MusicKit gets to go on to a lined up song by itself after the one before it ended.
  const JOIN = 4000;
  // How long one start may keep the next one waiting.
  const LONGEST = 15000;
  // How long a signed-in page may take to notice its account.
  const ACCOUNT = 8000;
  const REPORT = 450;

  const tell = report => window.webkit.messageHandlers.sonora.postMessage(JSON.stringify(report));
  const sleep = time => new Promise(done => setTimeout(done, time));

  // The lock screen's buttons reach the page while it sounds. They belong to Sonora's queue, so
  // MusicKit's own handlers are kept from replacing these.
  const session = navigator.mediaSession;
  const handle = session?.setActionHandler.bind(session);
  if (session) session.setActionHandler = () => {};
  const takeButtons = () => {
    for (const name of ['play', 'pause', 'nexttrack', 'previoustrack', 'seekto']) {
      try {
        handle?.(name, details => tell({ what: 'button', name, at: details.seekTime ?? 0 }));
      } catch {}
    }
  };

  let music = null;
  // The song the core asked for last. `item` is MusicKit's own object for it once it has one.
  let now = null;
  // The id of the song queued behind it.
  let lined = null;
  // The lined up song once MusicKit went on to it before the core asked.
  let ahead = null;
  // Whether a lined up song was taken back, which MusicKit may go on to all the same.
  let withdrawn = false;
  let turns = Promise.resolve();
  let sound = null;
  let base = 0;
  let reported = 0;

  // The position to a fraction of a second. MusicKit rounds its own to whole seconds, and the
  // element's keeps counting through a gapless join.
  const clock = () => {
    const rounded = music.currentPlaybackTime || 0;
    if (!sound) return rounded;
    const exact = sound.currentTime - base;
    if (Math.abs(exact - rounded) <= 1) return Math.max(0, exact);
    base = sound.currentTime - rounded;
    return rounded;
  };

  const report = (what, more) => now && tell({ what, serial: now.serial, at: clock(), ...more });

  const describe = () => {
    const length = music.currentPlaybackDuration;
    if (length > 0) report('length', { length });
    if (music.bitrate > 0) report('bitrate', { kbps: music.bitrate });
  };

  const sounds = () => {
    takeButtons();
    describe();
    report('playing');
  };

  const finish = () => {
    if (!now || now.over) return;
    now.over = true;
    report('ended');
  };

  const fail = (error, serial = now?.serial) => {
    if (!now || serial !== now.serial || now.over) return;
    now.over = true;
    report('failed', {
      reason: String(error?.reason ?? error?.errorCode ?? error?.name ?? 'UNKNOWN_ERROR'),
      message: String(error?.message ?? error?.description ?? error),
    });
  };

  const begin = async mine => {
    mine.started = true;
    mine.item = null;
    mine.queued = false;
    base = 0;
    await music.setQueue({ song: mine.id, startTime: mine.at });
    mine.queued = true;
    if (mine === now && mine.wants) await music.play();
  };

  // Starts `mine` once the start before it settled, unless another song was asked for since.
  const inTurn = mine => {
    turns = turns
      .then(() => mine === now && Promise.race([begin(mine), sleep(LONGEST)]))
      .catch(error => fail(error, mine.serial));
  };

  const player = {
    load(serial, id, at, wants, seamless) {
      const joined = seamless && ahead?.id === id ? ahead : null;
      const joining = seamless && !joined && lined === id;
      ahead = null;
      lined = null;
      withdrawn = false;
      const mine = { serial, id, at, wants, item: null, started: false, queued: false, over: false };
      now = mine;
      if (joined) {
        mine.started = true;
        mine.item = joined.item;
        if (music.isPlaying) sounds();
      } else if (joining) {
        mine.started = true;
        sleep(JOIN).then(() => mine === now && !mine.item && inTurn(mine));
      } else {
        // A page in the background may not get the output back once it let go of it, so there the
        // old song goes on until the new one replaces it.
        if (document.visibilityState === 'visible' && music.isPlaying) music.pause();
        if (wants) inTurn(mine);
        else report('paused', { at });
      }
    },
    play() {
      if (!now) return;
      now.wants = true;
      if (!now.started) return inTurn(now);
      const mine = now;
      Promise.resolve(music.play()).catch(error => fail(error, mine.serial));
    },
    pause() {
      if (!now) return;
      now.wants = false;
      if (now.started) music.pause();
    },
    seek(at) {
      if (!now) return;
      if (!now.started) {
        now.at = at;
        return report('seeked', { at });
      }
      const mine = now;
      Promise.resolve(music.seekToTime(at)).then(() => mine === now && report('seeked', { at }), () => {});
    },
    line(id) {
      if (!now) return;
      lined = id;
      music.playNext({ song: id }, true).catch(() => {
        if (lined === id) lined = null;
      });
    },
    unline() {
      withdrawn ||= lined !== null;
      lined = null;
      music.queue?.clearAfterCurrent?.();
    },
    stop() {
      now = null;
      lined = null;
      ahead = null;
      Promise.resolve(music.stop()).catch(() => {});
    },
  };

  const listen = () => {
    const kit = window.MusicKit;
    const { playing, paused, waiting, stalled, ended, completed } = kit.PlaybackStates;
    music.addEventListener(kit.Events.nowPlayingItemDidChange, event => {
      const item = event?.item ?? music.nowPlayingItem;
      if (!item || !now || !now.started || item === now.item) return;
      if (!now.item) {
        now.item = item;
        if (music.isPlaying) sounds();
      } else if (lined) {
        ahead = { id: lined, item };
        lined = null;
        finish();
      } else if (withdrawn) {
        withdrawn = false;
        finish();
        music.pause();
      }
    });
    music.addEventListener(kit.Events.playbackStateDidChange, ({ state }) => {
      // MusicKit does not announce the item of a song that plays twice in a row.
      if (state === playing && now?.queued && !now.item) now.item = music.nowPlayingItem;
      // Until the new song has its item, a state still belongs to the one it replaces.
      if (!now?.item || ahead) return;
      if (state === playing) sounds();
      else if (state === paused) report('paused');
      else if (state === waiting || state === stalled) report('waiting');
      else if (state === ended || state === completed) finish();
    });
    music.addEventListener(kit.Events.playbackDurationDidChange, () => now?.item && !ahead && describe());
    music.addEventListener(kit.Events.mediaPlaybackError, error => fail(error));
    document.addEventListener(
      'timeupdate',
      event => {
        sound = event.target;
        const time = Date.now();
        if (!now?.item || ahead || now.over || !music.isPlaying || time - reported < REPORT) return;
        reported = time;
        report('position');
      },
      true,
    );
  };

  const settle = async () => {
    const started = Date.now();
    while (!(music = window.MusicKit?.getInstance?.())) await sleep(100);
    while (!music.isAuthorized && Date.now() - started < ACCOUNT) await sleep(100);
    // What follows what is the core's to say.
    music.autoplayEnabled = false;
    music.repeatMode = 0;
    music.shuffleMode = 0;
    if (music.isAuthorized) {
      // The page opens in the storefront of the address, and a song's id is only good in its own.
      const answer = await music.api.music('/v1/me/storefront');
      const storefront = answer?.data?.data?.[0]?.id;
      if (storefront) music.storefrontId = storefront;
    }
    listen();
    window.sonoraPlayer = player;
    tell({ what: 'ready', authorized: music.isAuthorized, version: String(window.MusicKit.version ?? '') });
  };

  settle().catch(error => tell({ what: 'broken', message: String(error?.message ?? error) }));
})();
