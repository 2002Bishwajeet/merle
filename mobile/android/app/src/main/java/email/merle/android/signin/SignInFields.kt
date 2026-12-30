package email.merle.android.signin

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.runtime.Stable
import email.merle.core.ServerForm

/** What is typed while signing in. */
@Stable
class SignInFields(address: String) {
    val address = TextFieldState(address)
    val password = TextFieldState()
    val imapHost = TextFieldState()
    val imapPort = TextFieldState()
    val username = TextFieldState()
    val smtpHost = TextFieldState()
    val smtpPort = TextFieldState()

    var servers: ServerForm
        get() = ServerForm(imapHost.typed, imapPort.typed, username.typed, smtpHost.typed, smtpPort.typed)
        set(form) {
            imapHost.setTextAndPlaceCursorAtEnd(form.imapHost)
            imapPort.setTextAndPlaceCursorAtEnd(form.imapPort)
            username.setTextAndPlaceCursorAtEnd(form.username)
            smtpHost.setTextAndPlaceCursorAtEnd(form.smtpHost)
            smtpPort.setTextAndPlaceCursorAtEnd(form.smtpPort)
        }
}

val TextFieldState.typed: String get() = text.toString()
