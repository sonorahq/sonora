package org.sonorahq.mobile

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.webkit.CookieManager
import android.webkit.WebView
import androidx.activity.result.ActivityResult
import androidx.browser.customtabs.CustomTabsIntent
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.util.concurrent.Executors
import org.json.JSONArray

@InvokeArg
class ListenArgs {
  lateinit var channel: Channel
}

@InvokeArg
class NowPlayingArgs {
  var title = ""
  var artist = ""
  var album = ""
  var art: String? = null
  var active = false
  var playing = false
  var loading = false
  var positionMs = 0L
  var durationMs = 0L
  var hasNext = false
}

@InvokeArg
class SignInArgs {
  lateinit var url: String
  lateinit var landing: String
  lateinit var domain: String
  var proof: Array<String> = emptyArray()
  var agent: String? = null
  var style: String? = null
  var script: String? = null
  /** Whether the page must not know an account that was signed in before. */
  var fresh: Boolean = false
}

@InvokeArg
class PageArgs {
  lateinit var id: String
  var url = ""
  var script = ""
  var cookie: String? = null
  var cookieDomain: String? = null
}

@InvokeArg
class TextArgs {
  var text = ""
  var url = ""
  var needed = ""
  var percent = 0
}

@InvokeArg
class FileArgs {
  var tree = ""
  var folder: String? = null
  var name = ""
  var path = ""
}

@InvokeArg
class SavingArgs {
  var note = ""
  var done = 0
  var total = 0
}

/** What of the app outlives a call: where reports go and what the media controls show. */
object Phone {
  @Volatile var channel: Channel? = null
  var playing = NowPlayingArgs()

  fun report(kind: String, fill: JSObject.() -> Unit = {}) {
    channel?.send(JSObject().apply { put("kind", kind); fill() })
  }
}

/** The Kotlin half of `phone.rs`. Tauri calls the commands on the main thread. */
@TauriPlugin
class PhonePlugin(private val activity: Activity) : Plugin(activity) {
  private val pages by lazy { HiddenPages(activity) }
  private var webView: WebView? = null
  private val files by lazy { SavedFiles(activity.applicationContext) }
  /** Files are read and written here, one after the other, and never on the main thread. */
  private val disk = Executors.newSingleThreadExecutor()

  override fun load(webView: WebView) {
    this.webView = webView
  }

  @Command
  fun listen(invoke: Invoke) {
    Phone.channel = invoke.parseArgs(ListenArgs::class.java).channel
    watchNetwork()
    invoke.resolve()
  }

  @Command
  fun nowPlaying(invoke: Invoke) {
    val playing = invoke.parseArgs(NowPlayingArgs::class.java)
    Phone.playing = playing
    if (playing.playing) askForNotifications()
    PlaybackService.show(activity, playing)
    invoke.resolve()
  }

  @Command
  fun output(invoke: Invoke) {
    PlaybackService.elsewhere = invoke.parseArgs(TextArgs::class.java).needed == "sounding"
    invoke.resolve()
  }

  @Command
  fun volume(invoke: Invoke) {
    val percent = invoke.parseArgs(TextArgs::class.java).percent
    val audio = activity.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    val most = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC)
    audio.setStreamVolume(AudioManager.STREAM_MUSIC, (most * percent + 50) / 100, 0)
    invoke.resolve()
  }

  @Command
  fun openPage(invoke: Invoke) {
    pages.open(invoke.parseArgs(PageArgs::class.java)) { invoke.resolve() }
  }

  @Command
  fun runScript(invoke: Invoke) {
    val page = invoke.parseArgs(PageArgs::class.java)
    pages.run(page.id, page.script)
    invoke.resolve()
  }

  @Command
  fun closePage(invoke: Invoke) {
    pages.close(invoke.parseArgs(PageArgs::class.java).id)
    invoke.resolve()
  }

  @Command
  fun cookies(invoke: Invoke) {
    val url = invoke.parseArgs(TextArgs::class.java).url
    invoke.resolve(JSObject().apply { put("cookies", CookieManager.getInstance().getCookie(url)) })
  }

  @Command
  fun signIn(invoke: Invoke) {
    val ask = invoke.parseArgs(SignInArgs::class.java)
    val show = { startActivityForResult(invoke, SignInActivity.intent(activity, ask), "signedIn") }
    if (!ask.fresh) return show()
    // The pages share one store of cookies, and those of the last account would end the sign-in at
    // once. The pages behind the app get back the ones they were opened with, those of this very
    // service only when nobody signed in.
    activity.runOnUiThread {
      CookieManager.getInstance().removeAllCookies {
        pages.giveCookies(except = ask.domain)
        show()
      }
    }
  }

  @ActivityCallback
  fun signedIn(invoke: Invoke, result: ActivityResult) {
    val cookies = result.data?.getStringExtra(SignInActivity.COOKIES)
    if (cookies == null) pages.giveCookies()
    invoke.resolve(JSObject().apply { put("cookies", cookies) })
  }

  @Command
  fun openUrl(invoke: Invoke) {
    val url = Uri.parse(invoke.parseArgs(TextArgs::class.java).text)
    if (url.scheme != "https" && url.scheme != "http") {
      return invoke.reject("only web pages open")
    }
    try {
      CustomTabsIntent.Builder().setShowTitle(true).build().launchUrl(activity, url)
      invoke.resolve()
    } catch (error: Exception) {
      invoke.reject(error.message)
    }
  }

  @Command
  fun share(invoke: Invoke) {
    val send = Intent(Intent.ACTION_SEND).apply {
      type = "text/plain"
      putExtra(Intent.EXTRA_TEXT, invoke.parseArgs(TextArgs::class.java).text)
    }
    activity.startActivity(Intent.createChooser(send, null))
    invoke.resolve()
  }

  @Command
  fun returnHere(invoke: Invoke) {
    val home = Intent(activity, MainActivity::class.java)
      .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
    activity.startActivity(home)
    invoke.resolve()
  }

  @Command
  fun leave(invoke: Invoke) {
    activity.moveTaskToBack(true)
    invoke.resolve()
  }

  @Command
  fun bars(invoke: Invoke) {
    val light = invoke.parseArgs(TextArgs::class.java).text == "light"
    WindowCompat.getInsetsController(activity.window, activity.window.decorView).apply {
      isAppearanceLightStatusBars = light
      isAppearanceLightNavigationBars = light
    }
    webView?.let(Insets::apply)
    invoke.resolve()
  }

  @Command
  fun folder(invoke: Invoke) = onDisk(invoke) { answer(files.chosen()) }

  @Command
  fun pickFolder(invoke: Invoke) {
    val ask = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
    try {
      startActivityForResult(invoke, ask, "pickedFolder")
    } catch (error: ActivityNotFoundException) {
      invoke.reject("this phone has nothing to choose a folder with")
    }
  }

  @ActivityCallback
  fun pickedFolder(invoke: Invoke, result: ActivityResult) = onDisk(invoke) {
    val tree = result.data?.data
    tree?.let(files::choose)
    answer(tree)
  }

  @Command
  fun names(invoke: Invoke) {
    val ask = invoke.parseArgs(FileArgs::class.java)
    onDisk(invoke) {
      JSObject().apply { put("names", JSONArray(files.names(Uri.parse(ask.tree), ask.folder))) }
    }
  }

  @Command
  fun saveFile(invoke: Invoke) {
    val ask = invoke.parseArgs(FileArgs::class.java)
    onDisk(invoke) {
      files.save(Uri.parse(ask.tree), ask.folder, ask.name, ask.path)
      JSObject()
    }
  }

  @Command
  fun saving(invoke: Invoke) {
    val now = invoke.parseArgs(SavingArgs::class.java)
    if (now.total > 0) askForNotifications()
    SavingService.show(activity.applicationContext, now)
    invoke.resolve()
  }

  private fun answer(tree: Uri?) = JSObject().apply {
    put("folder", tree?.let {
      JSObject().apply { put("tree", it.toString()); put("name", files.nameOf(it)) }
    })
  }

  private fun onDisk(invoke: Invoke, work: () -> JSObject) = disk.execute {
    try {
      invoke.resolve(work())
    } catch (error: Exception) {
      Log.w("sonora", "${invoke.command} failed", error)
      invoke.reject(error.toString())
    }
  }

  /** The media controls are a notification, which newer systems ask the listener about once. */
  private fun askForNotifications() {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
    val permission = Manifest.permission.POST_NOTIFICATIONS
    val seen = activity.getSharedPreferences("phone", Context.MODE_PRIVATE)
    val granted = ContextCompat.checkSelfPermission(activity, permission)
    if (granted == PackageManager.PERMISSION_GRANTED || seen.getBoolean(permission, false)) return
    seen.edit().putBoolean(permission, true).apply()
    ActivityCompat.requestPermissions(activity, arrayOf(permission), 0)
  }

  private fun watchNetwork() {
    val manager = activity.applicationContext
      .getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
    fun tell(reachable: Boolean, metered: Boolean) = Phone.report("network") {
      put("reachable", reachable)
      put("metered", metered)
    }
    if (manager.activeNetwork == null) tell(reachable = false, metered = false)
    manager.registerDefaultNetworkCallback(
      object : ConnectivityManager.NetworkCallback() {
        override fun onCapabilitiesChanged(network: Network, can: NetworkCapabilities) =
          tell(true, !can.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED))

        override fun onLost(network: Network) = tell(reachable = false, metered = false)
      },
      Handler(Looper.getMainLooper()),
    )
  }
}
