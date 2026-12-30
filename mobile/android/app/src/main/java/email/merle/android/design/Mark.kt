package email.merle.android.design

import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

/** An icon beside a word that says the same, so TalkBack skips it. */
@Composable
fun Mark(@DrawableRes icon: Int, color: Color, modifier: Modifier = Modifier, size: Dp = 22.dp) =
    Icon(painterResource(icon), null, modifier.size(size.scaled), color)
