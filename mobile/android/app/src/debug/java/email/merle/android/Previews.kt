package email.merle.android

import android.content.Context
import android.content.res.Configuration

/** The app in a look the test phone isn't set to, so that nobody has to change its settings to see it. */
open class PreviewActivity(private val night: Int, private val textSize: Float) : MainActivity() {
    /** What the system was told last, which can't be asked for it. */
    var isShownInRecents = true
        private set

    override fun setRecentsScreenshotEnabled(enabled: Boolean) {
        super.setRecentsScreenshotEnabled(enabled)
        isShownInRecents = enabled
    }

    override fun attachBaseContext(base: Context) {
        val look = Configuration().apply {
            uiMode = night
            fontScale = textSize
        }
        super.attachBaseContext(base)
        // A base context of the look would do too, but Android prints only over an activity's own.
        applyOverrideConfiguration(look)
    }
}

class LightActivity : PreviewActivity(Configuration.UI_MODE_NIGHT_NO, 1f)

class DarkActivity : PreviewActivity(Configuration.UI_MODE_NIGHT_YES, 1f)

class LargeTextActivity : PreviewActivity(Configuration.UI_MODE_NIGHT_NO, 2f)
