package email.merle.android.reader

import android.annotation.SuppressLint
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.view.ViewGroup.LayoutParams
import android.webkit.CookieManager
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.viewinterop.AndroidView

/**
 * An HTML email. Rust made [page] safe and gave it a policy that lets nothing run; the web view holds to it as well:
 * no scripts, no files, nothing kept, no network unless its images are to load, and links open outside the app.
 */
@Composable
fun MailPage(page: String, loadsImages: Boolean, modifier: Modifier = Modifier) = AndroidView(
    factory = ::mailWebView,
    modifier = modifier,
    update = { view ->
        view.settings.blockNetworkLoads = !loadsImages
        if (view.tag != page) {
            view.tag = page
            view.loadDataWithBaseURL(null, page, "text/html", "utf-8", null)
        }
    },
    onRelease = WebView::destroy,
)

@SuppressLint("SetJavaScriptEnabled")
private fun mailWebView(context: Context) = WebView(context).apply {
    layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT)
    isVerticalScrollBarEnabled = false
    CookieManager.getInstance().setAcceptCookie(false)
    settings.apply {
        javaScriptEnabled = false
        allowFileAccess = false
        allowContentAccess = false
        cacheMode = WebSettings.LOAD_NO_CACHE
        mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        // A page wider than the phone is made to fit it.
        useWideViewPort = true
        loadWithOverviewMode = true
    }
    webViewClient = object : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            if (request.hasGesture() && opens(request.url)) {
                try {
                    context.startActivity(Intent(Intent.ACTION_VIEW, request.url).addCategory(Intent.CATEGORY_BROWSABLE))
                } catch (_: ActivityNotFoundException) {
                    // No app on this phone opens such a link.
                }
            }
            return true
        }
    }
}

fun opens(url: Uri): Boolean = url.scheme?.lowercase() in setOf("http", "https", "mailto")
