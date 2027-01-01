package email.merle.android

import android.app.UiModeManager
import android.content.Intent
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.PixelCopy
import android.view.Window
import android.view.WindowManager.LayoutParams.FLAG_SECURE
import androidx.compose.ui.graphics.Color as Paint
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import androidx.compose.ui.text.TextLinkStyles
import androidx.core.graphics.createBitmap
import androidx.core.view.WindowCompat
import androidx.lifecycle.Lifecycle
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.data.MailRepository
import email.merle.android.data.usualLooks
import email.merle.android.design.colorsOf
import email.merle.android.design.isDark
import email.merle.android.settings.LicenceNotice
import email.merle.android.settings.licenceNotices
import email.merle.android.settings.lineOf
import email.merle.core.Accent
import email.merle.core.Appearance
import email.merle.core.Density
import email.merle.core.Looks
import email.merle.core.MailStore
import email.merle.core.reportDetails
import email.merle.core.thirdPartyNotices
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith

/** How the app looks from its first frame on, and what it says of itself. */
@RunWith(AndroidJUnit4::class)
class LooksTest {
    private val place = TestMail()
    private val app = createEmptyComposeRule()

    @get:Rule val rules: RuleChain = RuleChain.outerRule(place).around(app)

    private val phone = InstrumentationRegistry.getInstrumentation()
    private val context = phone.targetContext
    private val application = context.applicationContext as MerleApplication
    private val dusk = Looks(Appearance.DUSK, Accent.ORANGE, Density.COMPACT)

    @After
    fun clear() {
        application.mail = null
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) context.getSystemService(UiModeManager::class.java).setApplicationNightMode(UiModeManager.MODE_NIGHT_AUTO)
    }

    @Test
    fun aChosenLookIsKept() = onMain {
        val mail = place.open(samples = 5u)
        assertEquals(usualLooks, mail.looks.value)
        mail.read {}
        mail.choose(dusk)
        assertEquals(dusk, mail.read(MailStore::looks))
        assertEquals("known before the store is open", dusk, place.open().looks.value)
        // The store knows better than the copy.
        mail.read { it.setAccent(Accent.GREEN) }
        val again = place.open()
        assertEquals(dusk, again.looks.value)
        again.read {}
        assertEquals(dusk.copy(accent = Accent.GREEN), again.looks.value)
        assertEquals(Accent.GREEN, place.open().looks.value.accent)
    }

    /** The store never opens here: what is seen is what there is before it. */
    @Test
    fun theFirstFrameHasTheChosenColours() {
        onMain { place.open().run { read {}; choose(dusk) } }
        val opens = CountDownLatch(1)
        application.mail = MailRepository(place.directory, place.passwords, { opens.await(); KEY })
        try {
            ActivityScenario.launch<MainActivity>(Intent(context, MainActivity::class.java)).use { app ->
                app.onActivity { activity ->
                    assertEquals(colorsOf(Appearance.DUSK, Accent.ORANGE).surfaceContainer.toArgb(), (activity.window.decorView.background as ColorDrawable).color)
                    assertEquals(Color.TRANSPARENT, @Suppress("DEPRECATION") activity.window.statusBarColor)
                }
            }
        } finally {
            opens.countDown()
        }
    }

    /** Off until it is turned on, for the app that is open and for its next start. */
    @Test
    fun theAppSwitcherShowsNoMailWhileItIsHidden() {
        fun activity(mail: MailRepository, use: (() -> Boolean) -> Unit) {
            application.mail = mail
            ActivityScenario.launch<LightActivity>(Intent(context, LightActivity::class.java)).use { app ->
                use {
                    var isHidden = false
                    app.onActivity { activity ->
                        val isSecure = activity.window.attributes.flags and FLAG_SECURE != 0
                        isHidden = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) !activity.isShownInRecents else isSecure
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) assertFalse("screenshots still work", isSecure)
                    }
                    isHidden
                }
            }
        }
        val mail = place.open(samples = 5u)
        activity(mail) { isHidden ->
            assertFalse(isHidden())
            onMain {
                mail.hideMail(true)
                eventually { isHidden() }
            }
        }
        activity(place.open()) { isHidden ->
            assertTrue("after a restart", isHidden())
            onMain {
                application.mail!!.hideMail(false)
                eventually { !isHidden() }
            }
        }
        assertFalse(place.open().hidesMail.value)
    }

    /** What was in front is shown there itself, so it is covered. */
    @Test
    fun aCoverHidesTheMailWhileTheUserIsElsewhere() {
        val mail = place.open(samples = 20u)
        application.mail = mail
        ActivityScenario.launch<LightActivity>(Intent(context, LightActivity::class.java)).use { scenario ->
            // Its own window: Android 12 and older give no picture of the screen while mail is hidden.
            fun isPlain(): Boolean? {
                lateinit var window: Window
                scenario.onActivity { window = it.window }
                val picture = window.decorView.run { createBitmap(width, height) }
                val copied = CompletableFuture<Int>()
                PixelCopy.request(window, picture, copied::complete, Handler(Looper.getMainLooper()))
                if (copied.get(10, TimeUnit.SECONDS) != PixelCopy.SUCCESS) return null
                // Not where the system draws its bars.
                return picture.run { (0..<width step 16).flatMap { x -> (height / 8..height * 7 / 8 step 16).map { y -> getPixel(x, y) } }.toSet().size == 1 }
            }
            app.waitFor(hasContentDescription("Accounts"))
            onMain { mail.hideMail(true) }
            app.waitUntil(SLOW) { isPlain() == false }
            scenario.moveToState(Lifecycle.State.STARTED)
            app.waitUntil(SLOW) { isPlain() == true }
            scenario.moveToState(Lifecycle.State.RESUMED)
            app.waitUntil(SLOW) { isPlain() == false }
            onMain { mail.hideMail(false) }
            scenario.moveToState(Lifecycle.State.STARTED)
            app.waitUntil("only when it is wanted", SLOW) { isPlain() == false }
        }
    }

    /** The clock and the battery can be read on what was chosen, whatever the phone's own theme is. */
    @Test
    fun theSystemsBarsFollowAChoice() {
        val mail = place.open(samples = 5u)
        application.mail = mail
        ActivityScenario.launch<MainActivity>(Intent(context, MainActivity::class.java)).use { scenario ->
            onMain {
                mail.read {}
                for (appearance in listOf(Appearance.DUSK, Appearance.LIGHT, Appearance.DARK)) {
                    mail.choose(usualLooks.copy(appearance = appearance))
                    // The phone's own theme changes a moment after that.
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) eventually {
                        var isNight = false
                        scenario.onActivity { isNight = it.resources.configuration.isNightModeActive }
                        isNight == appearance.isDark
                    }
                    withContext(Dispatchers.IO) { phone.waitForIdleSync() }
                    scenario.onActivity {
                        val bars = WindowCompat.getInsetsController(it.window, it.window.decorView)
                        assertEquals("$appearance", listOf(!appearance.isDark, !appearance.isDark), listOf(bars.isAppearanceLightStatusBars, bars.isAppearanceLightNavigationBars))
                    }
                }
            }
        }
    }

    @Test
    fun anAccentChangesOnlyWhatIsPressedAndUnreadAndIsReadable() {
        fun contrast(one: Paint, other: Paint) = listOf(one, other).map { it.luminance() + 0.05f }.let { it.max() / it.min() }
        for (theme in Appearance.entries - Appearance.SYSTEM) for (accent in Accent.entries) {
            val colors = colorsOf(theme, accent)
            assertTrue("text on $accent, $theme", contrast(colors.primary, colors.onPrimary) >= 4.5f)
            assertTrue("$accent on $theme", contrast(colors.primary, colors.surface) >= 4.5f)
            val blue = colorsOf(theme, Accent.BLUE)
            assertEquals("$theme", blue.toString(), colors.copy(primary = blue.primary, secondary = blue.secondary).toString())
        }
        assertEquals(9, (Appearance.entries - Appearance.SYSTEM).flatMap { theme -> Accent.entries.map { colorsOf(theme, it).run { primary to surface } } }.toSet().size)
        assertTrue(Appearance.DUSK.isDark)
    }

    @Test
    fun theCopiedNoticesAreShownRowByRow() {
        val notices = licenceNotices("# Notices\n\nCopied *code*:\n\n| Where | From | Licence |\n|---|---|---|\n| `a.rs` | [Zed](https://zed.dev) | **MIT** |\n")
        assertEquals(listOf(LicenceNotice.Heading("Notices"), LicenceNotice.Text("Copied *code*:"), LicenceNotice.Code("[Zed](https://zed.dev)", "**MIT**")), notices)
        assertEquals("Zed and MIT", lineOf("[Zed](https://zed.dev) and **MIT**", TextLinkStyles()).text)
        assertTrue(licenceNotices(thirdPartyNotices()).filterIsInstance<LicenceNotice.Code>().size > 5)
    }

    @Test
    fun theReportNamesTheModelNotThePhone() {
        val report = reportDetails("Android 16", "Google Pixel 9")
        assertTrue(report, "Android 16" in report && "Google Pixel 9" in report)
        assertFalse("@" in report)
    }
}
