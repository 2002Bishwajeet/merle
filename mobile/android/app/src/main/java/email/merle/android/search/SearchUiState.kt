package email.merle.android.search

import androidx.compose.runtime.Immutable
import email.merle.core.Folder

/** The search screen, but for what is typed. */
@Immutable
data class SearchUiState(
    val folders: List<Folder> = emptyList(),
    /** The one the search was opened from. */
    val folder: Folder? = null,
    /** Whether every folder is searched, rather than [folder] alone. */
    val isEverywhere: Boolean = true,
    /** The last searches, the latest first. */
    val recent: List<String> = emptyList(),
    /** What the search on screen has found; null before anything is searched for. */
    val found: Found? = null,
)
