package email.merle.android.search

import androidx.compose.runtime.Immutable
import email.merle.android.data.Words
import email.merle.android.list.KEPT
import email.merle.android.list.PAGE
import email.merle.core.FoundEmail

/** What a search has found so far: the emails from top to bottom, and the rows near the ones on screen. */
@Immutable
data class Found(
    val text: String,
    val isEverywhere: Boolean,
    private val ids: List<ULong>,
    /** How many of [ids] the phone had. The rest came from the servers. */
    private val fromPhone: Int,
    val anyWord: Boolean,
    /** The accounts whose server may have more. */
    val unfinished: List<ULong>,
    /** Those whose server is being asked. */
    val asking: Set<ULong>,
    /** Why the others couldn't be asked. */
    val refusals: Map<ULong, Words> = emptyMap(),
    val rows: Map<ULong, FoundEmail> = emptyMap(),
    /** Those deleted since, or moved out of the folder searched. */
    val gone: Set<ULong> = emptySet(),
) {
    private val shown = if (gone.isEmpty()) ids else ids.filterNot(gone::contains)

    val here: List<ULong> = shown.subList(0, fromPhone - ids.subList(0, fromPhone).count(gone::contains))

    /** What the servers added, below [here]. */
    val added: List<ULong> = shown.subList(here.size, shown.size)

    val isNothing get() = shown.isEmpty() && unfinished.isEmpty()

    /** The emails of the page around the one at [position]. */
    fun pageAt(position: Int): List<ULong> = between(position / PAGE * PAGE, position / PAGE * PAGE + PAGE)

    /** With the [read] rows of those [asked] for, and without the rows far from [position] once there are many. */
    fun with(asked: Collection<ULong>, read: List<FoundEmail>, position: Int): Found {
        val all = with(asked, read)
        if (all.rows.size <= 2 * KEPT) return all
        val near = all.between(position - KEPT, position + KEPT).toSet()
        return all.copy(rows = all.rows.filterKeys(near::contains))
    }

    fun with(asked: Collection<ULong>, read: List<FoundEmail>): Found {
        val its = read.associateBy(FoundEmail::id)
        return copy(rows = rows - asked.toSet() + its, gone = gone + asked - its.keys)
    }

    private fun between(from: Int, to: Int): List<ULong> = shown.subList(from.coerceIn(0, shown.size), to.coerceIn(0, shown.size))
}
