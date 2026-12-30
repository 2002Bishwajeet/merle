package email.merle.android.compose

import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.OutputTransformation
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.insert
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import email.merle.core.Look
import email.merle.core.Mark
import email.merle.core.RichText
import email.merle.core.TextEdit
import email.merle.core.afterReturn
import email.merle.core.isList
import email.merle.core.toggleList

/** The text of a message and how it looks. The text field holds the text, and the marks follow what is typed in it. */
@Stable
class Letter(body: RichText) {
    val text = TextFieldState(body.text)

    private var marks by mutableStateOf(body.marks)

    /** The text the marks belong to. */
    private var marked = body.text

    /** Whether what is typed at a place is bold and italic, once that was chosen there. */
    private data class Next(val at: Int, val looks: Set<Look>)

    private var next by mutableStateOf<Next?>(null)

    val body: RichText get() = RichText(text.text.toString(), marks)

    /** How the chosen text looks, or the text typed next. */
    val looks: Set<Look>
        get() {
            val (start, end) = text.selection.min to text.selection.max
            next?.let { if (start == end && it.at == start) return it.looks }
            return listOf(Look.Bold, Look.Italic).filterTo(mutableSetOf()) { look ->
                marks.any { it.look == look && it.from <= start && end <= it.to && (start < end || it.from < start) }
            }
        }

    val isInList: Boolean get() = isList(text.text.toString(), text.selection.min.toUInt(), text.selection.max.toUInt())

    /** The address of the link the cursor is in or behind, or of the first in what is chosen. */
    val link: String? get() = linkHere?.let { (it.look as Look.Link).address }

    private val linkHere: Mark?
        get() = text.selection.run { marks.find { it.look is Look.Link && it.from <= max && min <= it.to && (collapsed || it.from < max && min < it.to) } }

    /** Moves the marks along with what is typed, and goes on with a list, or ends it, at Return. */
    val input = InputTransformation {
        val change = follow(toString(), selection.end) ?: return@InputTransformation
        if (change.isInsertion && charAt(change.start) == '\n' && change.end == change.start + 1) {
            afterReturn(toString(), change.end.toUInt())?.let {
                replace(it.start.toInt(), it.end.toInt(), it.text)
                follow(toString(), selection.end)
            }
        }
    }

    /** Draws the marks, links in [link]. */
    fun output(link: SpanStyle) = OutputTransformation {
        for (mark in marks) {
            val style = when (mark.look) {
                Look.Bold -> SpanStyle(fontWeight = FontWeight.Bold)
                Look.Italic -> SpanStyle(fontStyle = FontStyle.Italic)
                is Look.Link -> link
            }
            // Undo changes the text without the marks, which follow a moment later.
            if (mark.from < length) addStyle(style, mark.from, mark.to.coerceAtMost(length))
        }
    }

    /** Moves the marks along with a change that came another way than by typing, such as Undo. */
    fun catchUp() {
        follow(text.text.toString(), text.selection.end)
    }

    private fun follow(now: String, cursor: Int): Change? {
        val change = changeOf(marked, now, cursor) ?: return null
        marked = now
        marks = marks.after(change)
        next?.let { chosen ->
            if (chosen.at == change.start && change.end > change.start) {
                for (look in listOf(Look.Bold, Look.Italic)) {
                    marks = if (look in chosen.looks) marks.with(look, change.start, change.end) else marks.without(change.start, change.end) { it == look }
                }
            }
            next = null
        }
        return change
    }

    fun toggle(look: Look) {
        val (start, end) = text.selection.min to text.selection.max
        val looks = looks
        when {
            start == end -> next = Next(start, if (look in looks) looks - look else looks + look)
            look in looks -> marks = marks.without(start, end) { it == look }
            else -> marks = marks.with(look, start, end)
        }
    }

    fun toggleList() = edit(toggleList(text.text.toString(), text.selection.min.toUInt(), text.selection.max.toUInt()))

    /** Makes [edits], the last one first. */
    private fun edit(edits: List<TextEdit>) {
        for (edit in edits) {
            val (start, end) = edit.start.toInt() to edit.end.toInt()
            text.edit { replace(start, end, edit.text) }
            marked = text.text.toString()
            marks = marks.after(Change(start, end, start + edit.text.length))
        }
    }

    /** Links the chosen text to [address], or writes [words] there as the link when none is chosen. */
    fun link(address: String, words: String) {
        val (start, end) = text.selection.min to text.selection.max
        val here = linkHere
        when {
            start < end -> marks = marks.without(start, end) { it is Look.Link }.with(Look.Link(address), start, end)
            here != null -> marks = marks - here + here.copy(look = Look.Link(address))
            else -> {
                edit(listOf(TextEdit(start.toUInt(), start.toUInt(), words)))
                text.edit { placeCursorBeforeCharAt(start + words.length) }
                marks = marks.with(Look.Link(address), start, start + words.length)
            }
        }
    }

    fun unlink() {
        val (start, end) = text.selection.min to text.selection.max
        marks = if (start < end) marks.without(start, end) { it is Look.Link } else marks - setOfNotNull(linkHere)
    }
}

/** What is from [start] to [old] became what is from [start] to [end]. */
data class Change(val start: Int, val old: Int, val end: Int) {
    val isInsertion get() = old == start && end > start
}

/** What makes [now] of [before]. The cursor, which is behind what was typed, tells which of two equal letters is new. */
fun changeOf(before: String, now: String, cursor: Int): Change? {
    if (before == now) return null
    val shorter = minOf(before.length, now.length)
    var after = 0
    while (after < minOf(shorter, now.length - cursor) && before[before.length - 1 - after] == now[now.length - 1 - after]) after++
    var start = 0
    while (start < shorter - after && before[start] == now[start]) start++
    // What was changed behind the cursor.
    while (after < shorter - start && before[before.length - 1 - after] == now[now.length - 1 - after]) after++
    return Change(start, before.length - after, now.length - after)
}

private val Mark.from get() = start.toInt()
private val Mark.to get() = end.toInt()

private fun List<Mark>.sorted() = sortedBy(Mark::start)

/** The marks where they are after [change]: what is typed behind bold text is bold, and behind a link isn't linked. */
fun List<Mark>.after(change: Change): List<Mark> = mapNotNull { mark ->
    val longer = change.end - change.old
    val from = when {
        mark.from < change.start || mark.from == change.start && !change.isInsertion -> mark.from
        mark.from < change.old -> change.end
        else -> mark.from + longer
    }
    val to = when {
        mark.to < change.start || mark.to == change.start && (!change.isInsertion || mark.look is Look.Link) -> mark.to
        mark.to < change.old -> change.start
        else -> mark.to + longer
    }
    if (from < to) mark.copy(start = from.toUInt(), end = to.toUInt()) else null
}.sorted()

/** With [look] from [start] to [end], as one mark with those of the same look it meets. */
fun List<Mark>.with(look: Look, start: Int, end: Int): List<Mark> {
    val (met, others) = partition { it.look == look && it.from <= end && start <= it.to }
    return (others + Mark(minOf(start, met.minOfOrNull { it.from } ?: start).toUInt(), maxOf(end, met.maxOfOrNull { it.to } ?: end).toUInt(), look)).sorted()
}

/** Without the looks that are [gone] from [start] to [end]. */
fun List<Mark>.without(start: Int, end: Int, gone: (Look) -> Boolean): List<Mark> = flatMap { mark ->
    if (!gone(mark.look) || mark.to <= start || end <= mark.from) return@flatMap listOf(mark)
    listOf(mark.copy(end = start.toUInt()), mark.copy(start = end.toUInt())).filter { it.start < it.end }
}.sorted()
