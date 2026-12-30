package email.merle.android

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import email.merle.android.design.MerleTheme

open class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val mail = (application as MerleApplication).mail(intent)
        setContent { MerleTheme { MerleApp(mail) } }
    }
}
