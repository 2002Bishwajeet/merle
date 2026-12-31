package email.merle.android.settings

import android.content.ActivityNotFoundException
import android.content.Intent
import android.provider.Settings
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R
import email.merle.android.design.CardHeading
import email.merle.android.design.CardPage
import email.merle.android.design.QuietButton
import email.merle.android.design.RadioRow
import email.merle.android.design.isLargeText
import email.merle.android.design.themeIn
import email.merle.core.Accent
import email.merle.core.Appearance
import email.merle.core.Density
import email.merle.core.Looks

@Composable
fun AppearanceScreen(viewModel: AppearanceViewModel, close: () -> Unit) {
    val looks by viewModel.looks.collectAsStateWithLifecycle()
    AppearanceContent(looks, viewModel::choose, close)
}

/** How Merle looks. A choice shows at once, here and on every other screen. */
@Composable
fun AppearanceContent(looks: Looks, choose: (Looks) -> Unit, close: () -> Unit) =
    CardPage(stringResource(R.string.appearance), stringResource(R.string.back_to, stringResource(R.string.settings)), close) {
        val inset = Modifier.padding(horizontal = 24.dp)
        Column(inset.padding(top = 8.dp), Arrangement.spacedBy(16.dp)) {
            for (pair in Appearance.entries.chunked(if (isLargeText) 1 else 2)) {
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    for (appearance in pair) ThemeTile(appearance, looks.accent, looks.appearance == appearance, Modifier.weight(1f)) { choose(looks.copy(appearance = appearance)) }
                }
            }
        }
        CardHeading(stringResource(R.string.colour))
        val theme = looks.appearance.themeIn(LocalConfiguration.current)
        FlowRow(Modifier.padding(horizontal = 16.dp), Arrangement.spacedBy(8.dp)) {
            for (accent in Accent.entries) AccentButton(accent, theme, looks.accent == accent) { choose(looks.copy(accent = accent)) }
        }
        CardHeading(stringResource(R.string.rows))
        RadioRow(stringResource(R.string.comfortable), looks.density == Density.COMFORTABLE, stringResource(R.string.comfortable_line)) { choose(looks.copy(density = Density.COMFORTABLE)) }
        RadioRow(stringResource(R.string.compact), looks.density == Density.COMPACT, stringResource(R.string.compact_line)) { choose(looks.copy(density = Density.COMPACT)) }
        CardHeading(stringResource(R.string.text_size))
        Text(stringResource(R.string.text_size_line), inset, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        val context = LocalContext.current
        QuietButton(stringResource(R.string.open_system_settings), inset.padding(top = 12.dp), R.drawable.ic_external_link) {
            // Newer Androids have a page of their own for it.
            try {
                context.startActivity(Intent("android.settings.TEXT_READING_SETTINGS"))
            } catch (_: ActivityNotFoundException) {
                context.startActivity(Intent(Settings.ACTION_DISPLAY_SETTINGS))
            }
        }
    }
