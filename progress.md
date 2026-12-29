# 827, attempt 2
Done: needs-fix 2 (a message offers installed dictionaries only); `merle --check-spelling` runs in CI's platforms jobs; a silent macOS checker no longer blocks a message. macOS passed in CI run 52494717973, as did gate, test and ui.
Open: Windows still marked a word right after `ISpellChecker::Add`. The check now waits up to 10 s and prints Merle's warnings.
- Green: Windows applies it late; nothing to do, `Spelling::learn` marks it right in the open message at once.
- Red: read the "Ask the system's spell checker" step of platforms (windows-2025). "can't add a word" in it means Add failed; without it, Add said yes and the word stayed marked.
