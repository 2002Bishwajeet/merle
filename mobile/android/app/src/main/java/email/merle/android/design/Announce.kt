package email.merle.android.design

import android.view.View

/** Has TalkBack say [words], which nothing on screen that it could read changes to. */
@Suppress("DEPRECATION")
fun View.announce(words: String) = announceForAccessibility(words)
