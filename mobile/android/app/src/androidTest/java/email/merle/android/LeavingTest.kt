package email.merle.android

import android.accessibilityservice.AccessibilityService
import android.content.Intent
import androidx.activity.result.contract.ActivityResultContracts.OpenMultipleDocuments
import androidx.lifecycle.Lifecycle
import androidx.test.ext.junit.rules.ActivityScenarioRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** The app knows whether the user went to another, or comes back from what it opened itself. */
@RunWith(AndroidJUnit4::class)
class LeavingTest {
    private val phone = InstrumentationRegistry.getInstrumentation()

    @get:Rule val app = ActivityScenarioRule<MainActivity>(Intent(phone.targetContext, MainActivity::class.java).putExtra("samples", 20))

    @Test
    fun pickingAFileIsNotLeavingTheApp() = runBlocking {
        lateinit var activity: MainActivity
        app.scenario.onActivity { activity = it }
        suspend fun becomes(state: Lifecycle.State) = eventually { activity.lifecycle.currentState == state }
        becomes(Lifecycle.State.RESUMED)
        app.scenario.onActivity { it.activityResultRegistry.register("files", OpenMultipleDocuments()) {}.launch(arrayOf("*/*")) }
        becomes(Lifecycle.State.CREATED)
        assertTrue(activity.hasOpenedAnother)
        phone.uiAutomation.performGlobalAction(AccessibilityService.GLOBAL_ACTION_BACK)
        becomes(Lifecycle.State.RESUMED)
        phone.uiAutomation.performGlobalAction(AccessibilityService.GLOBAL_ACTION_HOME)
        becomes(Lifecycle.State.CREATED)
        assertFalse(activity.hasOpenedAnother)
    }
}
