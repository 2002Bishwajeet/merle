package email.merle.android.signin

/** What can be done while signing in. */
sealed interface SignInAction {
    data object Start : SignInAction

    data object LookUp : SignInAction

    data object SignIn : SignInAction

    data object ChangeServers : SignInAction

    data object OpenInbox : SignInAction

    data object Back : SignInAction
}
