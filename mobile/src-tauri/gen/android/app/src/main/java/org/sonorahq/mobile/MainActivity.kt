package org.sonorahq.mobile

import android.os.Bundle
import android.system.Os
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.io.File

/** Where Android keeps the certificates it trusts, the current place first. */
private val TRUST = listOf("/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts")

class MainActivity : TauriActivity() {
  /** The page decides what back does, through `onBackButtonPress`. */
  override val handleBackNavigation = false

  override fun onCreate(savedInstanceState: Bundle?) {
    // The core looks its folders and the certificates up in the environment. It starts with the
    // activity below, so this is the last moment nothing else reads it.
    Os.setenv("HOME", filesDir.path, true)
    Os.setenv("XDG_DATA_HOME", filesDir.path, true)
    Os.setenv("XDG_CACHE_HOME", cacheDir.path, true)
    Os.setenv("TMPDIR", cacheDir.path, true)
    TRUST.firstOrNull { File(it).isDirectory }?.let { Os.setenv("SSL_CERT_DIR", it, true) }
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
  }

  override fun onWebViewCreate(webView: WebView) {
    webView.overScrollMode = WebView.OVER_SCROLL_NEVER
    webView.isVerticalScrollBarEnabled = false
    // Long presses open Sonora's own menus.
    webView.isHapticFeedbackEnabled = true
    // Older web views leave `env(safe-area-inset-*)` at zero, so the page is told the room the
    // system's bars, a cutout and the keyboard take.
    ViewCompat.setOnApplyWindowInsetsListener(webView) { view, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      val keyboard = insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
      val scale = view.resources.displayMetrics.density
      Insets.say(bars.top / scale, bars.bottom / scale, keyboard / scale)
      Insets.apply(webView)
      insets
    }
  }
}

/** The room the system takes, kept for a page that loads after it was measured. */
object Insets {
  private var script = ""

  fun say(top: Float, bottom: Float, keyboard: Float) {
    script = "(s=>{s.setProperty('--inset-top','${top}px');" +
      "s.setProperty('--inset-bottom','${bottom}px');" +
      "s.setProperty('--keyboard','${keyboard}px')})(document.documentElement.style)"
  }

  fun apply(webView: WebView) {
    if (script.isNotEmpty()) webView.evaluateJavascript(script, null)
  }
}
