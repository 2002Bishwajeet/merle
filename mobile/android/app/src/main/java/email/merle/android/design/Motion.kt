package email.merle.android.design

import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.material3.MotionScheme

/** How a screen comes in: from the end going on, which is a [way] of 1, and from the start going back, which is -1. */
fun MotionScheme.enter(way: Int): EnterTransition = slideInHorizontally(defaultSpatialSpec()) { way * it / 8 } + fadeIn(defaultEffectsSpec())

/** How the screen before it goes, the same way. */
fun MotionScheme.exit(way: Int): ExitTransition = slideOutHorizontally(defaultSpatialSpec()) { -way * it / 8 } + fadeOut(fastEffectsSpec())
