package email.merle.android.data

import android.content.Context
import androidx.work.CoroutineWorker
import androidx.work.WorkerParameters
import email.merle.android.MerleApplication

/** Looks for new mail while the app is closed. What goes wrong is said by the sync, once the app is opened. */
class CheckWorker(context: Context, parameters: WorkerParameters) : CoroutineWorker(context, parameters) {
    override suspend fun doWork(): Result {
        (applicationContext as MerleApplication).mail().check()
        return Result.success()
    }
}
