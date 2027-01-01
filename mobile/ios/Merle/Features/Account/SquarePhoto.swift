import ImageIO
import UIKit

/// The middle of a picture as the small square an account is drawn with, and nothing the file said about it.
enum SquarePhoto {
    struct Unreadable: LocalizedError {
        var errorDescription: String? { String(localized: "Merle can't open this picture. Pick another one.") }
    }

    static let side = 176

    static func png(of data: Data) throws -> Data {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
            let about = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
            let width = about[kCGImagePropertyPixelWidth] as? Double, let height = about[kCGImagePropertyPixelHeight] as? Double,
            min(width, height) > 0
        else { throw Unreadable() }
        // Read no larger than its short side needs: a photo is 48 million pixels.
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: (Double(side) * max(width, height) / min(width, height)).rounded(.up),
        ]
        guard let picture = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { throw Unreadable() }
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let square = CGSize(width: side, height: side)
        return UIGraphicsImageRenderer(size: square, format: format).pngData { _ in
            let (width, height) = (CGFloat(picture.width), CGFloat(picture.height))
            let scale = CGFloat(side) / min(width, height)
            let size = CGSize(width: width * scale, height: height * scale)
            let corner = CGPoint(x: (square.width - size.width) / 2, y: (square.height - size.height) / 2)
            UIImage(cgImage: picture).draw(in: CGRect(origin: corner, size: size))
        }
    }
}
