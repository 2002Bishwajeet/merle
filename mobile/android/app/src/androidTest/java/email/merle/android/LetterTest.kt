package email.merle.android

import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.selectAll
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.compose.Change
import email.merle.android.compose.Letter
import email.merle.android.compose.after
import email.merle.android.compose.changeOf
import email.merle.core.Look
import email.merle.core.Mark
import email.merle.core.RichText
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** The text of a message, typed as a keyboard types it. */
@RunWith(AndroidJUnit4::class)
class LetterTest {
    @get:Rule val app = createComposeRule()

    private fun shown(body: RichText = RichText("", emptyList())): Letter {
        val letter = Letter(body)
        app.setContent {
            BasicTextField(
                letter.text,
                Modifier.semantics { contentDescription = "Message" },
                inputTransformation = letter.input,
                outputTransformation = letter.output(SpanStyle()),
            )
        }
        return letter
    }

    private fun type(text: String) = app.onNodeWithContentDescription("Message").performTextInput(text)

    private fun mark(start: Int, end: Int, look: Look) = Mark(start.toUInt(), end.toUInt(), look)

    @Test
    fun whatIsTypedNextTakesTheLookThatWasChosen() {
        val letter = shown()
        type("on ")
        app.runOnIdle { letter.toggle(Look.Bold) }
        type("Thurs")
        type("day")
        app.runOnIdle { letter.toggle(Look.Bold) }
        type(", then")
        assertEquals(RichText("on Thursday, then", listOf(mark(3, 11, Look.Bold))), app.runOnIdle { letter.body })
    }

    @Test
    fun aChosenLookGoesOnAndOffAndLeavesTheRest() {
        val letter = shown(RichText("one two three", emptyList()))
        app.runOnIdle {
            letter.text.edit { selectAll() }
            letter.toggle(Look.Italic)
            letter.text.edit { selection = TextRange(4, 7) }
            assertTrue(Look.Italic in letter.looks)
            letter.toggle(Look.Italic)
            letter.toggle(Look.Bold)
        }
        assertEquals(listOf(mark(0, 4, Look.Italic), mark(4, 7, Look.Bold), mark(7, 13, Look.Italic)), app.runOnIdle { letter.body.marks })
    }

    @Test
    fun returnGoesOnWithAListAndEndsIt() {
        val letter = shown()
        type("eggs")
        app.runOnIdle { letter.toggleList() }
        type("\n")
        type("milk")
        assertEquals("• eggs\n• milk", app.runOnIdle { letter.body.text })
        type("\n")
        type("\n")
        type("bye")
        assertEquals("• eggs\n• milk\nbye", app.runOnIdle { letter.body.text })
    }

    @Test
    fun aLinkIsWrittenChangedAndTakenAway() {
        val letter = shown()
        type("see ")
        app.runOnIdle { letter.link("https://merle.email", "merle.email") }
        type(" soon")
        assertEquals(RichText("see merle.email soon", listOf(mark(4, 15, Look.Link("https://merle.email")))), app.runOnIdle { letter.body })
        app.runOnIdle {
            letter.text.edit { selection = TextRange(8) }
            letter.link("https://example.org", "unused")
            assertEquals("https://example.org", letter.link)
            letter.unlink()
            assertNull(letter.link)
            assertEquals(RichText("see merle.email soon", emptyList()), letter.body)
        }
    }

    @Test
    fun undoTakesTheMarksAlong() {
        val letter = shown(RichText("a bold word", listOf(mark(2, 6, Look.Bold))))
        app.runOnIdle {
            letter.text.edit { replace(0, 2, "") }
            letter.catchUp()
            assertEquals(listOf(mark(0, 4, Look.Bold)), letter.body.marks)
            letter.text.undoState.undo()
            letter.catchUp()
            assertEquals(RichText("a bold word", listOf(mark(2, 6, Look.Bold))), letter.body)
        }
    }

    @Test
    fun aChangeIsWhereTheCursorSaysItIs() {
        assertNull(changeOf("aa", "aa", 1))
        assertEquals(Change(0, 0, 1), changeOf("aa", "aaa", 1))
        assertEquals(Change(2, 2, 3), changeOf("aa", "aaa", 3))
        assertEquals(Change(4, 6, 6), changeOf("a thrusday", "a thursday", 10))
        assertEquals(Change(1, 3, 1), changeOf("abca", "aa", 1))
    }

    @Test
    fun marksStayOnTheirWords() {
        val bold = listOf(mark(2, 6, Look.Bold))
        assertEquals("before", listOf(mark(3, 7, Look.Bold)), bold.after(Change(0, 0, 1)))
        assertEquals("at its start", listOf(mark(3, 7, Look.Bold)), bold.after(Change(2, 2, 3)))
        assertEquals("at its end", listOf(mark(2, 7, Look.Bold)), bold.after(Change(6, 6, 7)))
        assertEquals("the word put right", listOf(mark(2, 7, Look.Bold)), bold.after(Change(2, 6, 7)))
        assertEquals("over its start", listOf(mark(3, 5, Look.Bold)), bold.after(Change(0, 4, 3)))
        assertEquals("over its end", listOf(mark(2, 4, Look.Bold)), bold.after(Change(4, 8, 5)))
        assertEquals("all of it", emptyList<Mark>(), bold.after(Change(0, 8, 0)))
        val link = listOf(mark(2, 6, Look.Link("https://merle.email")))
        assertEquals("behind a link", link, link.after(Change(6, 6, 7)))
    }
}
