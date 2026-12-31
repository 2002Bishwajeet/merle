package email.merle.android.design

import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource

/** An icon in a bar that does what its [label] says. */
@Composable
fun BarButton(@DrawableRes icon: Int, @StringRes label: Int, isEnabled: Boolean = true, onClick: () -> Unit) =
    IconButton(onClick, IconButtonDefaults.shapes(), enabled = isEnabled) { Icon(painterResource(icon), stringResource(label)) }
