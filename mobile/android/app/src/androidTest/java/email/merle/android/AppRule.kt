package email.merle.android

import android.content.res.Configuration
import androidx.activity.ComponentActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.ComposeTimeoutException
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.isSelectable
import androidx.compose.ui.test.junit4.AndroidComposeTestRule
import androidx.compose.ui.test.junit4.ComposeTestRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.printToString
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.Density
import email.merle.android.design.MerleTheme
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue

// What the tests that use the app as people do have in common.

/** How long a busy phone may take. */
const val SLOW = 30_000L

/** Says what was on the screen instead when [matcher] doesn't come. */
@OptIn(ExperimentalTestApi::class)
fun ComposeTestRule.waitFor(matcher: SemanticsMatcher) = try {
    waitUntilAtLeastOneExists(matcher, SLOW)
} catch (late: ComposeTimeoutException) {
    throw AssertionError("${late.message}\n${onAllNodes(isRoot()).printToString(maxDepth = Int.MAX_VALUE)}", late)
}

/** A sheet moves with the keyboard, and a tap meant for its button lands beside it meanwhile. */
fun ComposeTestRule.waitUntilStill(node: SemanticsNodeInteraction) {
    var before = node.fetchSemanticsNode().positionOnScreen
    var still = 0
    repeat(50) {
        if (still == 3) return
        Thread.sleep(100)
        waitForIdle()
        val now = node.fetchSemanticsNode().positionOnScreen
        still = if (now == before) still + 1 else 0
        before = now
    }
}

/** One of the mailboxes beside the list, which are there only while they are shown. */
fun mailbox(name: String) = hasText(name) and isSelectable()

fun ComposeTestRule.chooseMailbox(name: String) {
    onNodeWithContentDescription("Mailboxes").performClick()
    waitFor(mailbox(name))
    onNode(mailbox(name)).performScrollTo().performClick()
}

/** Text at 200%. */
@Composable
fun LargestText(content: @Composable () -> Unit) =
    CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, fontScale = 2f)) { MerleTheme(content = content) }

/** What a sheet or a dialog shows goes by the activity's size of text, which the activities of later tests share. */
fun AndroidComposeTestRule<*, ComponentActivity>.textSize(scale: Float) = runOnUiThread {
    activity.resources.run { @Suppress("DEPRECATION") updateConfiguration(Configuration(configuration).apply { fontScale = scale }, displayMetrics) }
}

/** That all of [text] is drawn, and none of it beside the screen or its dialog. */
fun ComposeTestRule.assertIsNotCutOff(text: String) {
    val drawn = mutableListOf<TextLayoutResult>()
    val node = onNodeWithText(text, useUnmergedTree = true)
    node.performSemanticsAction(SemanticsActions.GetTextLayoutResult) { assertTrue(it(drawn)) }
    assertFalse(text, drawn.single().run { didOverflowHeight || (0..<lineCount).any { isLineEllipsized(it) || getLineRight(it) > size.width } })
    val its = node.fetchSemanticsNode()
    val screen = generateSequence(its) { it.parent }.last()
    assertTrue(text, its.positionInRoot.x >= 0 && its.positionInRoot.x + its.size.width <= screen.size.width)
}
