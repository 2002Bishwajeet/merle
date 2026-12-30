package email.merle.android

import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.addCallback
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import email.merle.android.design.MerleTheme

open class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        // Newer Androids keep the app at Back; older ones would end it, and with it what is being sent.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) onBackPressedDispatcher.addCallback(this) { moveTaskToBack(true) }
        val mail = (application as MerleApplication).mail(intent)
        setContent { MerleTheme { MerleApp(mail) } }
    }
}
