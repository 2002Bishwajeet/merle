package email.merle.android.data

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** Does [work], and hands [failed] what went wrong. Being cancelled is no failure. */
fun CoroutineScope.attempt(failed: (Exception) -> Unit, work: suspend () -> Unit): Job = launch {
    try {
        work()
    } catch (stopped: CancellationException) {
        throw stopped
    } catch (error: Exception) {
        failed(error)
    }
}

fun ViewModel.attempt(failed: (Exception) -> Unit, work: suspend () -> Unit): Job = viewModelScope.attempt(failed, work)
