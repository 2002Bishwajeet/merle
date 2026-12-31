package email.merle.android

import android.content.Intent
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.addCallback
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import email.merle.android.design.MerleTheme

open class MainActivity : ComponentActivity() {
    /** Whether Merle itself opened what is over it now, as to pick a file: the user comes back from there. */
    var hasOpenedAnother = false
        private set

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        // Newer Androids keep the app at Back; older ones would end it, and with it what is being sent.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) onBackPressedDispatcher.addCallback(this) { moveTaskToBack(true) }
        val mail = (application as MerleApplication).mail(intent)
        setContent { MerleTheme { MerleApp(mail) } }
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
