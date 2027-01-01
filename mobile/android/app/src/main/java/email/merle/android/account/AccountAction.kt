package email.merle.android.account

import android.graphics.ImageDecoder

/** What can be done with an account. */
sealed interface AccountAction {
    data object Back : AccountAction

    data class UsePhoto(val picture: ImageDecoder.Source) : AccountAction

    data object RemovePhoto : AccountAction

    data object OpenServers : AccountAction

    data object TestConnection : AccountAction

    data object AskToRemove : AccountAction

    /** The answer to that. */
    data class Remove(val removes: Boolean) : AccountAction
}
