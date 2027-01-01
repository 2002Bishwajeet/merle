import XCTest

extension XCUIElement {
    /// How much of what it looks like is painted in `color`, from 0 to 1.
    func share(of color: Int) -> Double {
        guard let image = screenshot().image.cgImage, let space = CGColorSpace(name: CGColorSpace.sRGB),
            let page = CGContext(
                data: nil, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
                space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            )
        else { return 0 }
        page.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        let bytes = UnsafeRawBufferPointer(start: page.data, count: image.width * image.height * 4)
        let wanted = [16, 8, 0].map { color >> $0 & 0xFF }
        let painted = stride(from: 0, to: bytes.count, by: 4).count { pixel in
            // The screen's colours are not quite these.
            (0..<3).allSatisfy { abs(Int(bytes[pixel + $0]) - wanted[$0]) <= 2 }
        }
        return Double(painted) / Double(image.width * image.height)
    }
}
