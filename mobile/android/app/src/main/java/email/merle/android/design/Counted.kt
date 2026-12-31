package email.merle.android.design

import java.text.NumberFormat

/** "3,120", as the phone's language writes it. */
val ULong.counted: String get() = toLong().counted
val Int.counted: String get() = toLong().counted

private val Long.counted: String get() = NumberFormat.getIntegerInstance().format(this)
