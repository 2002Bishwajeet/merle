package email.merle.android.design

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext

/**
 * One of Meryon's etchings (crates/app/assets/quiet), printed in the accent: the file is a mask, bright where the
 * ink is, so its brightness becomes the ink's opacity.
 */
@Composable
fun Etching(name: String, modifier: Modifier = Modifier) {
    val assets = LocalContext.current.assets
    val mask = remember(name) { assets.open("$name.webp").use(BitmapFactory::decodeStream).asImageBitmap() }
    val ink = MaterialTheme.colorScheme.primary
    val print = ColorMatrix(
        floatArrayOf(
            0f, 0f, 0f, 0f, ink.red * 255,
            0f, 0f, 0f, 0f, ink.green * 255,
            0f, 0f, 0f, 0f, ink.blue * 255,
            1f, 0f, 0f, 0f, 0f,
        ),
    )
    Image(mask, null, modifier, contentScale = ContentScale.Fit, alignment = Alignment.BottomEnd, colorFilter = ColorFilter.colorMatrix(print))
}
