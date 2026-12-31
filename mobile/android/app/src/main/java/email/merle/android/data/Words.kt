package email.merle.android.data

import android.content.Context
import androidx.annotation.PluralsRes
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalContext
import email.merle.android.R
import email.merle.android.design.counted
import email.merle.android.design.momentOf
import java.time.Instant

/** A sentence to show: what the Rust side said, or the app's own words. */
sealed interface Words {
    data class Said(val text: String) : Words

    /** A string of the app, which may have places for what it is [about]. */
    data class Own(@param:StringRes val id: Int, val about: List<Words>) : Words {
        constructor(@StringRes id: Int, vararg about: Words) : this(id, about.toList())
    }

    /** What the app says of [count] things: the first place is the count's, the next for what it is [about]. */
    data class Counted(@param:PluralsRes val id: Int, val count: Int, val about: List<Words>) : Words {
        constructor(@PluralsRes id: Int, count: Int, vararg about: Words) : this(id, count, about.toList())
    }

    data class Moment(val at: Instant) : Words

    fun text(context: Context): String = when (this) {
        is Said -> text
        is Own -> context.resources.getString(id, *about.texts(context))
        is Counted -> context.resources.getQuantityString(id, count, count.counted, *about.texts(context))
        is Moment -> momentOf(context, at)
    }
}

private fun List<Words>.texts(context: Context) = map { it.text(context) }.toTypedArray()

val Words.shown: String @Composable get() = text(LocalContext.current)

/** What went wrong, as a sentence to show. */
val Exception.words: Words get() = message?.takeIf(String::isNotEmpty)?.let(Words::Said) ?: Words.Own(R.string.unexpected, Words.Said(javaClass.simpleName))
