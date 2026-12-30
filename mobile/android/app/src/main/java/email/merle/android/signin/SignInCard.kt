package email.merle.android.signin

import androidx.annotation.DrawableRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import email.merle.android.R

/**
 * A question of signing in: its etching, its words and what to answer it with, on a white sheet that runs off the
 * bottom of the screen. Without [back] there is no way back.
 */
@Composable
fun SignInCard(
    step: Int,
    title: String,
    line: String? = null,
    back: (() -> Unit)? = null,
    canGoBack: Boolean = true,
    @DrawableRes picture: Int? = null,
    pictureHeight: Dp = 112.dp,
    content: @Composable ColumnScope.() -> Unit,
) = Column(
    Modifier.fillMaxSize().semantics { paneTitle = title }.statusBarsPadding().imePadding().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal)),
) {
    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = 4.dp, end = 24.dp), verticalAlignment = Alignment.CenterVertically) {
        if (back != null) {
            IconButton(back, IconButtonDefaults.shapes(), enabled = canGoBack) { Icon(painterResource(R.drawable.ic_arrow_left), stringResource(R.string.back)) }
        }
        Spacer(Modifier.weight(1f))
        StepMark(step)
    }
    Surface(
        Modifier.weight(1f).fillMaxWidth().padding(horizontal = 8.dp),
        RoundedCornerShape(topStart = 16.dp, topEnd = 16.dp),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding()) {
            picture?.let { Image(painterResource(it), null, Modifier.fillMaxWidth().height(pictureHeight), contentScale = ContentScale.Crop) }
            Column(Modifier.padding(start = 24.dp, top = 24.dp, end = 24.dp, bottom = 32.dp)) {
                Text(title, Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineMedium)
                line?.let {
                    Text(it, Modifier.padding(top = 8.dp), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                content()
            }
        }
    }
}
