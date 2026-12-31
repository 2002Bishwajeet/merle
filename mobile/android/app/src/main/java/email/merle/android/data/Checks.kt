package email.merle.android.data

import android.content.Context
import androidx.work.Constraints
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import java.time.Duration
import java.time.Instant

private const val REGULAR = "check"
private const val AT = "check-at"

/** When the mail is looked after while the app is closed: every quarter of an hour, [at] a time, both or not at all. */
data class CheckPlan(val isRegular: Boolean = false, val at: Instant? = null)

/** Has the system do as [plan] says, in place of what was planned before. */
fun plan(plan: CheckPlan, context: Context) {
    val work = WorkManager.getInstance(context)
    val online = Constraints(requiredNetworkType = NetworkType.CONNECTED)
    if (plan.isRegular) {
        // The system allows no shorter time.
        val every = Duration.ofMinutes(15)
        val regular = PeriodicWorkRequestBuilder<CheckWorker>(every).setInitialDelay(every).setConstraints(online).build()
        work.enqueueUniquePeriodicWork(REGULAR, ExistingPeriodicWorkPolicy.KEEP, regular)
    } else {
        work.cancelUniqueWork(REGULAR)
    }
    if (plan.at != null) {
        val delay = Duration.between(Instant.now(), plan.at).coerceAtLeast(Duration.ZERO)
        val once = OneTimeWorkRequestBuilder<CheckWorker>().setInitialDelay(delay).setConstraints(online).build()
        work.enqueueUniqueWork(AT, ExistingWorkPolicy.REPLACE, once)
    } else {
        work.cancelUniqueWork(AT)
    }
}
