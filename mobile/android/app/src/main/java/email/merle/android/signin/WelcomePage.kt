package email.merle.android.signin

import android.content.res.Configuration.ORIENTATION_LANDSCAPE
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import email.merle.android.R
import email.merle.android.design.MainButton
import email.merle.android.design.isLargeText

@Composable
fun WelcomePage(start: () -> Unit) = Box(Modifier.fillMaxSize()) {
    val isLandscape = LocalConfiguration.current.orientation == ORIENTATION_LANDSCAPE
    // The words lie over the etching when they are large or the phone is on its side.
    Image(painterResource(R.drawable.art_welcome), null, Modifier.fillMaxSize(), Alignment.BottomCenter, ContentScale.Crop, if (isLargeText || isLandscape) 0.25f else 1f)
    Column(Modifier.safeDrawingPadding().padding(horizontal = 24.dp)) {
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
            Image(painterResource(R.drawable.wordmark), stringResource(R.string.app_name), Modifier.padding(top = 40.dp).height(44.dp))
            Text(
                stringResource(R.string.welcome_title),
                Modifier.padding(top = 40.dp).semantics { heading() },
                style = MaterialTheme.typography.headlineLarge.copy(fontSize = 40.sp, lineHeight = 46.sp, letterSpacing = (-0.02).em),
                color = MaterialTheme.colorScheme.onSurface,
            )
            Text(
                stringResource(R.string.welcome_line),
                Modifier.padding(vertical = 16.dp).widthIn(max = if (isLandscape) 560.dp else 320.dp),
                style = MaterialTheme.typography.bodyLarge.copy(fontSize = 17.sp, lineHeight = 26.sp),
                color = MaterialTheme.colorScheme.onSurface,
            )
        }
        MainButton(stringResource(R.string.get_started), start, Modifier.padding(vertical = 24.dp))
    }
}
