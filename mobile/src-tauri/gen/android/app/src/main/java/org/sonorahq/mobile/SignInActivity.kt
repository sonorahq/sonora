package org.sonorahq.mobile

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.Message
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.WebChromeClient
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.appcompat.app.AppCompatActivity
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONObject

/** How often the cookies are looked at, and how long a sign-in may take to land once they are in. */
private const val LOOK = 400L
private const val LANDING_LOOKS = 20

/**
 * A service's own sign-in page. It ends with the cookies for the service's domain once one of them
 * proves the sign-in, or with nothing when the listener goes back.
 */
class SignInActivity : AppCompatActivity() {
  private lateinit var root: FrameLayout
  private lateinit var page: WebView
  private val clock = Handler(Looper.getMainLooper())
  private val landing by lazy { intent.getStringExtra("landing").orEmpty() }
  private val domain by lazy { intent.getStringExtra("domain").orEmpty().trimStart('.') }
  private val proof by lazy { intent.getStringArrayExtra("proof").orEmpty() }
  private var host: String? = null
  private var looks = 0

  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    enableEdgeToEdge()
    root = FrameLayout(this)
    setContentView(root)
    ViewCompat.setOnApplyWindowInsetsListener(root) { view, insets ->
      val room = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or
          WindowInsetsCompat.Type.ime()
      )
      view.setPadding(room.left, room.top, room.right, room.bottom)
      WindowInsetsCompat.CONSUMED
    }
    page = view()
    root.addView(page)
    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        val top = root.getChildAt(root.childCount - 1) as WebView
        when {
          top.canGoBack() -> top.goBack()
          top !== page -> drop(top)
          else -> end(null)
        }
      }
    })
    page.loadUrl(intent.getStringExtra("url").orEmpty())
    clock.postDelayed(::look, LOOK)
  }

  override fun onDestroy() {
    clock.removeCallbacksAndMessages(null)
    while (root.childCount > 0) drop(root.getChildAt(0) as WebView)
    super.onDestroy()
  }

  @SuppressLint("SetJavaScriptEnabled")
  private fun view(): WebView = WebView(this).apply {
    settings.javaScriptEnabled = true
    settings.domStorageEnabled = true
    settings.setSupportMultipleWindows(true)
    settings.javaScriptCanOpenWindowsAutomatically = true
    // Google turns down an agent that says it is a web view inside an app.
    settings.userAgentString = intent.getStringExtra("agent")
      ?: settings.userAgentString.replace("; wv", "").replace(Regex("Version/\\S+ "), "")
    CookieManager.getInstance().setAcceptThirdPartyCookies(this, true)
    layoutParams = FrameLayout.LayoutParams(
      ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT,
    )
    val script = intent.getStringExtra("script")
    if (script != null && WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
      WebViewCompat.addDocumentStartJavaScript(this, script, setOf("*"))
    }
    webViewClient = object : WebViewClient() {
      override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
        if (view === page) host = null
      }

      override fun onPageFinished(view: WebView, url: String) {
        val at = Uri.parse(url).host
        if (view === page) host = at
        val style = intent.getStringExtra("style") ?: return
        if (at == domain || at?.endsWith(".$domain") == true) {
          view.evaluateJavascript(
            "document.head.appendChild(document.createElement('style')).textContent = " +
              JSONObject.quote(style),
            null,
          )
        }
      }
    }
    webChromeClient = object : WebChromeClient() {
      // Some services sign in through a window of Google or Apple.
      override fun onCreateWindow(
        view: WebView, dialog: Boolean, gesture: Boolean, result: Message,
      ): Boolean {
        val popup: WebView = view()
        root.addView(popup)
        (result.obj as WebView.WebViewTransport).webView = popup
        result.sendToTarget()
        return true
      }

      override fun onCloseWindow(window: WebView) = drop(window)
    }
  }

  private fun drop(view: WebView) {
    root.removeView(view)
    view.destroy()
  }

  /** The proof can arrive before the last of the cookies, which the landing page brings. */
  private fun look() {
    val manager = CookieManager.getInstance()
    val cookies = manager.getCookie("https://$landing/") ?: manager.getCookie("https://$domain/")
    val names = cookies.orEmpty().split(';').map { it.substringBefore('=').trim() }
    if (proof.any(names::contains)) {
      looks += 1
      if (host == landing || looks > LANDING_LOOKS) {
        manager.flush()
        return end(cookies)
      }
    }
    clock.postDelayed(::look, LOOK)
  }

  private fun end(cookies: String?) {
    setResult(
      if (cookies == null) Activity.RESULT_CANCELED else Activity.RESULT_OK,
      Intent().putExtra(COOKIES, cookies),
    )
    finish()
  }

  companion object {
    const val COOKIES = "cookies"

    fun intent(context: Context, ask: SignInArgs) =
      Intent(context, SignInActivity::class.java)
        .putExtra("url", ask.url)
        .putExtra("landing", ask.landing)
        .putExtra("domain", ask.domain)
        .putExtra("proof", ask.proof)
        .putExtra("agent", ask.agent)
        .putExtra("style", ask.style)
        .putExtra("script", ask.script)
  }
}
