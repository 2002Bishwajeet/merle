package email.merle.android.account

import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.graphics.Rect
import java.io.ByteArrayOutputStream
import kotlin.math.roundToInt

/** Twice what the largest avatar takes on most phones. */
private const val SIDE = 176

/** A picture this much longer than wide has no middle worth showing, and would take all the memory. */
private const val LONGEST = 50

/** The middle of [picture] as a PNG, small enough to keep with an account. */
fun squarePhoto(picture: ImageDecoder.Source): ByteArray {
    val square = ImageDecoder.decodeBitmap(picture) { decoder, info, _ ->
        val (width, height) = info.size.width to info.size.height
        val short = minOf(width, height)
        require(maxOf(width, height) <= short * LONGEST) { "$width x $height is no photo." }
        val scaled = { side: Int -> (side.toDouble() * SIDE / short).roundToInt() }
        decoder.setTargetSize(scaled(width), scaled(height))
        val (left, top) = (scaled(width) - SIDE) / 2 to (scaled(height) - SIDE) / 2
        decoder.crop = Rect(left, top, left + SIDE, top + SIDE)
        decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
    }
    return ByteArrayOutputStream().also { square.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
}
