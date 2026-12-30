package email.merle.android.design

import java.text.NumberFormat

/** "3,120", as the phone's language writes it. */
val ULong.counted: String get() = NumberFormat.getIntegerInstance().format(toLong())
