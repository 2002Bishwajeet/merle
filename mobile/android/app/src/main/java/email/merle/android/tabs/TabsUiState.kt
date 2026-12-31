package email.merle.android.tabs

import androidx.compose.runtime.Immutable
import email.merle.core.TabSettings

/** The Inbox's tabs from top to bottom, hidden or not. Primary is always the first. */
@Immutable
data class TabsUiState(val tabs: List<TabSettings> = emptyList()) {
    /** Whether [tab] can go [steps] further down. */
    fun canMove(tab: String, steps: Int): Boolean {
        val from = placeOf(tab)
        return from > 0 && from + steps in 1..tabs.lastIndex
    }

    fun placeOf(tab: String): Int = tabs.indexOfFirst { it.id == tab }

    /** With [tab] at [place], which is Primary's for none but itself. */
    fun moved(tab: String, place: Int): TabsUiState {
        val from = placeOf(tab)
        if (from < 1) return this
        val rest = tabs.toMutableList()
        val moving = rest.removeAt(from)
        rest.add(place.coerceIn(1, tabs.lastIndex), moving)
        return copy(tabs = rest)
    }
}
