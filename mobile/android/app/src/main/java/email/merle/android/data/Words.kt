package email.merle.android.data

/** What went wrong, as a sentence to show. */
val Exception.words: String get() = message?.takeIf(String::isNotEmpty) ?: toString()
