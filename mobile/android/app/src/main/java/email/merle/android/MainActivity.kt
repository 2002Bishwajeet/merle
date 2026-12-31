package email.merle.android

import android.app.UiModeManager
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.view.WindowManager.LayoutParams.FLAG_SECURE
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.addCallback
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.toArgb
import androidx.lifecycle.lifecycleScope
import email.merle.android.data.MailRepository
import email.merle.android.data.NoticeTarget
import email.merle.android.design.colorsOf
import email.merle.android.design.isDark
import email.merle.android.design.themeIn
import email.merle.core.Appearance
import email.merle.core.Looks
import kotlinx.coroutines.launch

/** What lies under the buttons of a phone that has them: as light or as dark as the system makes it. */
private val LIGHT_VEIL = Color.argb(0xE6, 0xFF, 0xFF, 0xFF)
private val DARK_VEIL = Color.argb(0x80, 0x1B, 0x1B, 0x1B)

open class MainActivity : ComponentActivity() {
    /** Whether Merle itself opened what is over it now, as to pick a file: the user comes back from there. */
    var hasOpenedAnother = false
        private set

    /** Whether the user is in the app switcher, which shows the app that was in front itself, not a picture of it. */
    private var isElsewhere by mutableStateOf(false)

    private lateinit var mail: MailRepository

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Newer Androids keep the app at Back; older ones would end it, and with it what is being sent.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) onBackPressedDispatcher.addCallback(this) { moveTaskToBack(true) }
        mail = (application as MerleApplication).mail(intent)
        // Both hold before the first frame.
        lifecycleScope.launch { mail.looks.collect(::dress) }
        lifecycleScope.launch { mail.hidesMail.collect(::hideMail) }
        // Back from the recent apps, it was opened before.
        if (savedInstanceState == null && intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0) open(intent)
        setContent { MerleApp(mail, isElsewhere = isElsewhere) }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        open(intent)
    }

    private fun open(intent: Intent) {
        NoticeTarget.from(intent)?.let { mail.tapped.value = it }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        dress(mail.looks.value)
    }

    /** Has the system's bars, and the window before and behind the app's own colours, follow [looks]. */
    private fun dress(looks: Looks) {
        val theme = looks.appearance.themeIn(resources.configuration)
        // Asked again whenever the phone's own theme changes, also of the styles that were set before.
        val bars = { light: Int, dark: Int -> SystemBarStyle.auto(light, dark) { mail.looks.value.appearance.themeIn(it.configuration).isDark } }
        enableEdgeToEdge(bars(Color.TRANSPARENT, Color.TRANSPARENT), bars(LIGHT_VEIL, DARK_VEIL))
        window.decorView.setBackgroundColor(colorsOf(theme, looks.accent).surfaceContainer.toArgb())
        // What the system shows as the app starts.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            getSystemService(UiModeManager::class.java).setApplicationNightMode(
                when (looks.appearance) {
                    Appearance.SYSTEM -> UiModeManager.MODE_NIGHT_AUTO
                    Appearance.LIGHT -> UiModeManager.MODE_NIGHT_NO
                    Appearance.DARK, Appearance.DUSK -> UiModeManager.MODE_NIGHT_YES
                },
            )
        }
    }

    /** Older Androids can't do it without forbidding screenshots as well. */
    private fun hideMail(hides: Boolean) = when {
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU -> setRecentsScreenshotEnabled(!hides)
        hides -> window.addFlags(FLAG_SECURE)
        else -> window.clearFlags(FLAG_SECURE)
    }

    override fun onTopResumedActivityChanged(isTopResumedActivity: Boolean) {
        // Beside another app it stays readable while that one is used.
        isElsewhere = !isTopResumedActivity && !isInMultiWindowMode
    }

    override fun onResume() {
        super.onResume()
        hasOpenedAnother = false
    }

    /** Every way to open another app's screen comes through here. */
    @Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
    override fun startActivityForResult(intent: Intent, requestCode: Int, options: Bundle?) {
        super.startActivityForResult(intent, requestCode, options)
        hasOpenedAnother = true
    }
}
