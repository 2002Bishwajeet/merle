package email.merle.android.settings

import android.content.ClipData
import android.os.Build
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.toClipEntry
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.fromHtml
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.CardPage
import email.merle.android.design.PageRow
import email.merle.android.design.rowMark
import email.merle.core.reportDetails
import email.merle.core.sourceLink
import email.merle.core.version
import kotlinx.coroutines.launch

/** What Merle is, and which one this is. */
@Composable
fun AboutScreen(openLicences: () -> Unit, close: () -> Unit) =
    CardPage(stringResource(R.string.about), stringResource(R.string.back_to, stringResource(R.string.settings)), close, header = { Header() }) {
        val muted = MaterialTheme.colorScheme.onSurfaceVariant
        val links = LocalUriHandler.current
        PageRow(stringResource(R.string.version), Modifier.semantics(mergeDescendants = true) {}, value = remember { version() })
        Rule()
        PageRow(stringResource(R.string.source_code), Modifier.clickable { links.openUri(sourceLink()) }, end = rowMark(R.drawable.ic_external_link))
        Rule()
        PageRow(stringResource(R.string.licences), Modifier.clickable(onClick = openLicences), end = rowMark())
        Rule()
        CopyRow()
        Text(AnnotatedString.fromHtml(stringResource(R.string.about_print)), Modifier.padding(start = 24.dp, top = 12.dp, end = 24.dp), style = MaterialTheme.typography.bodyMedium, color = muted)
    }

@Composable
private fun Header() = Column {
    Image(painterResource(R.drawable.art_welcome), null, Modifier.fillMaxWidth().height(216.dp), Alignment.BottomCenter, ContentScale.Crop)
    Column(Modifier.padding(start = 24.dp, top = 20.dp, end = 24.dp, bottom = 8.dp)) {
        Image(painterResource(R.drawable.wordmark), stringResource(R.string.app_name), Modifier.height(40.dp).semantics { heading() })
        Text(stringResource(R.string.about_title), Modifier.padding(top = 12.dp), style = MaterialTheme.typography.bodyLarge)
        Text(stringResource(R.string.about_line), Modifier.padding(top = 8.dp), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun CopyRow() {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var isCopied by remember { mutableStateOf(false) }
    val title = stringResource(R.string.copy_details)
    val copy: () -> Unit = {
        // The model, never the name its owner gave the phone.
        val details = reportDetails("Android ${Build.VERSION.RELEASE}", "${Build.MANUFACTURER} ${Build.MODEL}")
        scope.launch {
            clipboard.setClipEntry(ClipData.newPlainText(title, details).toClipEntry())
            isCopied = true
        }
    }
    PageRow(
        title,
        Modifier.clickable(onClick = copy).semantics { liveRegion = LiveRegionMode.Polite },
        stringResource(R.string.copy_details_line),
        if (isCopied) stringResource(R.string.copied) else null,
        end = rowMark(if (isCopied) R.drawable.ic_check else R.drawable.ic_copy),
    )
}

@Composable
private fun Rule() = HorizontalDivider(Modifier.padding(horizontal = 24.dp))
