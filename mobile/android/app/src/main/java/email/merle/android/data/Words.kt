package email.merle.android.data

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalResources
import email.merle.android.R

/** A sentence to show: what the Rust side said, or the app's own words. */
sealed interface Words {
    data class Said(val text: String) : Words

    /** A string of the app, which may have a place for what it is [about]. */
    data class Own(@StringRes val id: Int, val about: Words? = null) : Words

    fun text(resources: Resources): String = when (this) {
        is Said -> text
        is Own -> if (about == null) resources.getString(id) else resources.getString(id, about.text(resources))
    }
}

val Words.shown: String @Composable get() = text(LocalResources.current)

/** What went wrong, as a sentence to show. */
val Exception.words: Words get() = if (this is Unreadable) Words.Own(R.string.cannot_read_file, Words.Said(name)) else message?.takeIf(String::isNotEmpty)?.let(Words::Said) ?: Words.Own(R.string.unexpected, Words.Said(javaClass.simpleName))
