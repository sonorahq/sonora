package org.sonorahq.mobile

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.os.SystemClock
import androidx.core.content.ContextCompat

private const val CHANNEL = "playback"
private const val NOTE = 1
/** The cover on the lock screen needs no more than this, and a larger one may not fit a parcel. */
private const val ART = 640

/**
 * Keeps the app alive while music plays and puts it on the lock screen, in the notifications and on
 * headphone buttons. The core plays. This only shows what it says and passes on what is pressed.
 */
class PlaybackService : Service() {
  private lateinit var session: MediaSession
  private lateinit var audio: AudioManager
  private lateinit var focus: AudioFocusRequest
  private lateinit var awake: PowerManager.WakeLock
  private lateinit var wifi: WifiManager.WifiLock
  private var focused = false
  /** Whether the music stopped for something short and goes on after it. */
  private var resumes = false
  private var artPath: String? = null
  private var art: Bitmap? = null

  private val unplugged = object : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) = Phone.report("interrupted")
  }

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onCreate() {
    super.onCreate()
    running = this
    val notes = getSystemService(NotificationManager::class.java)
    notes.createNotificationChannel(
      NotificationChannel(CHANNEL, getString(R.string.playback), NotificationManager.IMPORTANCE_LOW)
        .apply { setShowBadge(false) }
    )
    session = MediaSession(this, "sonora").apply {
      setSessionActivity(front())
      setCallback(object : MediaSession.Callback() {
        override fun onPlay() = Phone.report("play")
        override fun onPause() = Phone.report("pause")
        override fun onStop() = Phone.report("pause")
        override fun onSkipToNext() = Phone.report("next")
        override fun onSkipToPrevious() = Phone.report("previous")
        override fun onSeekTo(position: Long) = Phone.report("seek") { put("positionMs", position) }
      })
      isActive = true
    }
    audio = getSystemService(AudioManager::class.java)
    focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
      .setAudioAttributes(
        AudioAttributes.Builder()
          .setUsage(AudioAttributes.USAGE_MEDIA)
          .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
          .build()
      )
      .setOnAudioFocusChangeListener(::focusChanged)
      .build()
    awake = getSystemService(PowerManager::class.java)
      .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "sonora:playback")
      .apply { setReferenceCounted(false) }
    @Suppress("DEPRECATION")
    wifi = (applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager)
      .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "sonora:playback")
      .apply { setReferenceCounted(false) }
    ContextCompat.registerReceiver(
      this, unplugged, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY),
      ContextCompat.RECEIVER_NOT_EXPORTED,
    )
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    draw(Phone.playing)
    return START_NOT_STICKY
  }

  /** The listener swiped the app away, which ends the music with it. */
  override fun onTaskRemoved(rootIntent: Intent?) {
    Phone.report("pause")
    stopSelf()
  }

  override fun onDestroy() {
    running = null
    unregisterReceiver(unplugged)
    audio.abandonAudioFocusRequest(focus)
    session.release()
    if (awake.isHeld) awake.release()
    if (wifi.isHeld) wifi.release()
    super.onDestroy()
  }

  private fun focusChanged(change: Int) {
    // Apple's player is a web view, which takes the sound for itself while it plays for Sonora.
    if (elsewhere) return
    when (change) {
      AudioManager.AUDIOFOCUS_GAIN -> {
        focused = true
        if (resumes) Phone.report("play")
        resumes = false
      }
      AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> {
        focused = false
        resumes = Phone.playing.playing || Phone.playing.loading
        if (resumes) Phone.report("interrupted")
      }
      AudioManager.AUDIOFOCUS_LOSS -> {
        focused = false
        resumes = false
        Phone.report("interrupted")
      }
    }
  }

  fun draw(playing: NowPlayingArgs) {
    val sounding = playing.playing || playing.loading
    if (sounding && !focused && !elsewhere) {
      focused = audio.requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
    }
    if (sounding) {
      awake.acquire(6 * 60 * 60 * 1000L)
      wifi.acquire()
    } else {
      if (awake.isHeld) awake.release()
      if (wifi.isHeld) wifi.release()
    }

    if (playing.art != artPath) {
      artPath = playing.art
      art = playing.art?.let(::decode)
    }
    session.setMetadata(
      MediaMetadata.Builder()
        .putString(MediaMetadata.METADATA_KEY_TITLE, playing.title)
        .putString(MediaMetadata.METADATA_KEY_ARTIST, playing.artist)
        .putString(MediaMetadata.METADATA_KEY_ALBUM, playing.album)
        .putLong(MediaMetadata.METADATA_KEY_DURATION, playing.durationMs)
        .putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, art)
        .build()
    )
    val state = when {
      playing.loading -> PlaybackState.STATE_BUFFERING
      playing.playing -> PlaybackState.STATE_PLAYING
      else -> PlaybackState.STATE_PAUSED
    }
    val next = if (playing.hasNext) PlaybackState.ACTION_SKIP_TO_NEXT else 0
    session.setPlaybackState(
      PlaybackState.Builder()
        .setActions(
          PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or
            PlaybackState.ACTION_PLAY_PAUSE or PlaybackState.ACTION_STOP or
            PlaybackState.ACTION_SEEK_TO or PlaybackState.ACTION_SKIP_TO_PREVIOUS or next
        )
        .setState(
          state, playing.positionMs, if (playing.playing) 1f else 0f, SystemClock.elapsedRealtime(),
        )
        .build()
    )

    val note = note(playing)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      startForeground(NOTE, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
    } else {
      startForeground(NOTE, note)
    }
    // Paused it stays as an ordinary notification, which the listener can swipe away.
    if (!sounding) stopForeground(STOP_FOREGROUND_DETACH)
  }

  private fun note(playing: NowPlayingArgs) = Notification.Builder(this, CHANNEL)
    .setSmallIcon(R.drawable.ic_playing)
    .setContentTitle(playing.title)
    .setContentText(playing.artist)
    .setLargeIcon(art)
    .setContentIntent(front())
    .setVisibility(Notification.VISIBILITY_PUBLIC)
    .setOngoing(playing.playing)
    .setStyle(Notification.MediaStyle().setMediaSession(session.sessionToken))
    .build()

  private fun front(): PendingIntent = PendingIntent.getActivity(
    this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
  )

  private fun decode(path: String): Bitmap? {
    val size = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(path, size)
    val halved = BitmapFactory.Options().apply {
      inSampleSize = Integer.highestOneBit((size.outWidth / ART).coerceAtLeast(1))
    }
    return BitmapFactory.decodeFile(path, halved)
  }

  companion object {
    private var running: PlaybackService? = null
    /** Whether a web view sounds in place of the core. */
    @Volatile var elsewhere = false

    fun show(context: Context, playing: NowPlayingArgs) {
      val service = running
      when {
        !playing.active -> {
          service?.stopForeground(STOP_FOREGROUND_REMOVE)
          service?.stopSelf()
        }
        service != null && !playing.playing && !playing.loading -> service.draw(playing)
        // The first song is always started from the app, so it may start a service.
        playing.playing || playing.loading -> try {
          ContextCompat.startForegroundService(context, Intent(context, PlaybackService::class.java))
        } catch (error: IllegalStateException) {
          service?.draw(playing)
        }
      }
    }
  }
}
