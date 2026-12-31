package email.merle.android

import android.content.Intent
import android.content.pm.ActivityInfo
import androidx.test.ext.junit.rules.ActivityScenarioRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertSame
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** Android ends the printing of an activity that it makes anew. */
@RunWith(AndroidJUnit4::class)
class TurningTest {
    @get:Rule val app = ActivityScenarioRule<MainActivity>(Intent(InstrumentationRegistry.getInstrumentation().targetContext, MainActivity::class.java).putExtra("samples", 20))

    @Test
    fun theAppStaysTheSameWhenThePhoneIsTurned() {
        fun shown(): Pair<MainActivity, Boolean> {
            lateinit var now: Pair<MainActivity, Boolean>
            app.scenario.onActivity { now = it to it.window.decorView.run { width > height } }
            return now
        }
        val before = shown().first
        app.scenario.onActivity { it.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE }
        runBlocking { eventually { shown().second } }
        assertSame(before, shown().first)
    }
}
