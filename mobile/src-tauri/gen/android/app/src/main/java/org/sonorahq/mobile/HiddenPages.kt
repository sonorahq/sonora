package org.sonorahq.mobile

import android.annotation.SuppressLint
import android.app.Activity
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.JavascriptInterface
import android.webkit.PermissionRequest
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature

/** What gives a page the message handler it finds on an iPhone, which the core's scripts post to. */
private const val HANDLER =
  "window.webkit = { messageHandlers: { sonora: { postMessage: text => SonoraPhone.post(text) } } };"

/** The web views behind the app's own: one that mints YouTube's tokens, one that plays Apple Music. */
class HiddenPages(private val activity: Activity) {
  private val open = HashMap<String, WebView>()
  /** What each open page was opened with. */
  private val given = HashMap<String, PageArgs>()

  @SuppressLint("SetJavaScriptEnabled")
  fun open(page: PageArgs, ready: () -> Unit) {
    close(page.id)
    val view = WebView(activity)
    open[page.id] = view
    view.settings.apply {
      javaScriptEnabled = true
      domStorageEnabled = true
      mediaPlaybackRequiresUserGesture = false
    }
    view.addJavascriptInterface(
      object {
        @JavascriptInterface
        fun post(message: String) = Phone.report("pageSaid") { put("message", message) }
      },
      "SonoraPhone",
    )
    view.webViewClient = object : WebViewClient() {
      override fun onReceivedError(
        view: WebView, request: WebResourceRequest, error: WebResourceError,
      ) {
        if (request.isForMainFrame) lost(page.id, error.description.toString())
      }

      override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
        close(page.id)
        lost(page.id, "the page's process ended")
        return true
      }
    }
    view.webChromeClient = object : WebChromeClient() {
      override fun onPermissionRequest(request: PermissionRequest) {
        // Playing a protected song, and nothing else a page may ask for.
        val wanted = PermissionRequest.RESOURCE_PROTECTED_MEDIA_ID
        if (wanted in request.resources) request.grant(arrayOf(wanted)) else request.deny()
      }
    }
    if (WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
      WebViewCompat.addDocumentStartJavaScript(view, HANDLER + page.script, setOf("*"))
    }
    // A view that is not attached gets no frames, and some pages wait for one.
    view.alpha = 0f
    val root = activity.findViewById<ViewGroup>(android.R.id.content)
    root.addView(view, 0, ViewGroup.LayoutParams(320, 320))

    val cookies = CookieManager.getInstance()
    cookies.setAcceptThirdPartyCookies(view, true)
    given[page.id] = page
    giveCookies()
    view.loadUrl(page.url)
    ready()
  }

  /** Puts the cookies the open pages came with into the store all pages share, but for those that a
   *  page of the domain `except` would be sent. */
  fun giveCookies(except: String? = null) {
    val spared = except?.trimStart('.')
    for (page in given.values) {
      val domain = page.cookieDomain ?: continue
      val own = domain.trimStart('.')
      if (spared != null && (own == spared || own.endsWith(".$spared") || spared.endsWith(".$own"))) continue
      for (cookie in page.cookie?.split(';').orEmpty().map(String::trim).filter(String::isNotEmpty)) {
        CookieManager.getInstance()
          .setCookie("https://${domain.trimStart('.')}", "$cookie; Domain=$domain; Path=/; Secure")
      }
    }
  }

  fun run(id: String, script: String) {
    open[id]?.evaluateJavascript(script, null)
  }

  fun close(id: String) {
    given.remove(id)
    val view = open.remove(id) ?: return
    (view.parent as? ViewGroup)?.removeView(view)
    view.destroy()
  }

  private fun lost(id: String, why: String) = Phone.report("pageLost") {
    put("id", id)
    put("why", why)
  }
}
