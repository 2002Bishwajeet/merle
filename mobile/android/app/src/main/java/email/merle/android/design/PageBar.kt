package email.merle.android.design

import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.painterResource
import email.merle.android.R

/** The way [back] over a page that says itself what it is. */
@Composable
fun PageBar(back: String, close: () -> Unit) = TopAppBar(
    title = {},
    navigationIcon = { IconButton(close, IconButtonDefaults.shapes()) { Icon(painterResource(R.drawable.ic_arrow_left), back) } },
    colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
)
