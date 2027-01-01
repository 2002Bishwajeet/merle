package email.merle.android.settings

import androidx.annotation.StringRes
import email.merle.android.R
import email.merle.core.Accent
import email.merle.core.Appearance

@get:StringRes
val Appearance.title: Int
    get() = when (this) {
        Appearance.SYSTEM -> R.string.theme_system
        Appearance.LIGHT -> R.string.theme_light
        Appearance.DARK -> R.string.theme_dark
        Appearance.DUSK -> R.string.theme_dusk
    }

@get:StringRes
val Accent.title: Int
    get() = when (this) {
        Accent.BLUE -> R.string.blue
        Accent.GREEN -> R.string.green
        Accent.ORANGE -> R.string.orange
    }
