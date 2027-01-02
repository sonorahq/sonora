package org.sonorahq.mobile

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import androidx.core.content.ContextCompat

private const val CHANNEL = "saving"
private const val NOTE = 2
/** The system stops a service of this kind after six hours, so nothing is held for longer. */
private const val LONGEST = 6 * 60 * 60 * 1000L

/** Keeps the app alive while songs are saved and shows how far that is. Rust does the saving. */
class SavingService : Service() {
  private lateinit var awake: PowerManager.WakeLock

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onCreate() {
    super.onCreate()
    running = this
    getSystemService(NotificationManager::class.java).createNotificationChannel(
      NotificationChannel(CHANNEL, getString(R.string.saving), NotificationManager.IMPORTANCE_LOW)
        .apply { setShowBadge(false) }
    )
    awake = getSystemService(PowerManager::class.java)
      .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "sonora:saving")
      .apply { setReferenceCounted(false) }
    awake.acquire(LONGEST)
    // The system wants to see this even from a service that has nothing left to do.
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      startForeground(NOTE, note(), ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
    } else {
      startForeground(NOTE, note())
    }
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    if (now.total == 0) stopSelf()
    return START_NOT_STICKY
  }

  /** The system's patience is over. What is left is saved while the app is open. */
  override fun onTimeout(startId: Int, type: Int) = stopSelf()

  /** The listener swiped the app away. Saving again goes on where this ends. */
  override fun onTaskRemoved(rootIntent: Intent?) = stopSelf()

  override fun onDestroy() {
    running = null
    if (awake.isHeld) awake.release()
    super.onDestroy()
  }

  private fun note(): Notification = Notification.Builder(this, CHANNEL)
    .setSmallIcon(android.R.drawable.stat_sys_download)
    .setContentTitle(now.note)
    .setContentText("${now.done} / ${now.total}")
    .setProgress(now.total, now.done, false)
    .setOnlyAlertOnce(true)
    .setOngoing(true)
    .setContentIntent(
      PendingIntent.getActivity(
        this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
      )
    )
    .build()

  companion object {
    private var running: SavingService? = null
    private var now = SavingArgs()

    /** Shows `next`, and ends the service once nothing is left. Called on the main thread. */
    fun show(context: Context, next: SavingArgs) {
      val fresh = now.total == 0
      now = next
      val service = running
      when {
        next.total == 0 -> service?.stopSelf()
        service != null -> service.getSystemService(NotificationManager::class.java)
          .notify(NOTE, service.note())
        // Only the start of it: one the system ended is not forced back.
        fresh -> try {
          ContextCompat.startForegroundService(context, Intent(context, SavingService::class.java))
        } catch (error: IllegalStateException) {
          Log.w("sonora", "songs are saved without a service: $error")
        }
      }
    }
  }
}
