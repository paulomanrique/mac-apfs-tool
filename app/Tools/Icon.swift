import SwiftUI

@main
struct Icon {
    @MainActor static func main() throws {
        let artwork = ZStack {
            RoundedRectangle(cornerRadius: 22, style: .continuous)
                .fill(LinearGradient(colors: [Color.indigo, Color.ink, Color.teal], startPoint: .topTrailing, endPoint: .bottomLeading))
                .frame(width: 84, height: 84)
            Sprout().frame(width: 58, height: 58)
        }.frame(width: 100, height: 100)
        for points in [16, 32, 128, 256, 512] {
            for factor in [1, 2] {
                let renderer = ImageRenderer(content: artwork)
                renderer.scale = CGFloat(points * factor) / 100
                guard let image = renderer.cgImage,
                      let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
                else { throw CocoaError(.fileWriteUnknown) }
                let filename = "icon_\(points)x\(points)" + (factor == 2 ? "@2x" : "") + ".png"
                try png.write(to: URL(fileURLWithPath: "target/mac-apfs-tool.iconset/" + filename))
            }
        }
    }
}
