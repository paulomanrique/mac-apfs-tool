import SwiftUI

// Use the property wrapper on Command Line Tools SDKs without SwiftUIMacros.
typealias LocalState<Value> = SwiftUI.State<Value>

extension Color {
    static let aqua = Color(red: 0.30, green: 0.96, blue: 0.81)
    static let lilac = Color(red: 0.73, green: 0.62, blue: 1)
    static let muted = Color(red: 0.69, green: 0.70, blue: 0.80)
    static let ink = Color(red: 0.041, green: 0.044, blue: 0.084)
    static let line = Color.white.opacity(0.115)
    static let amber = Color(red: 1, green: 0.79, blue: 0.36)
}

func bytes(_ n: Int64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB"]
    var value = Double(n)
    var unit = 0
    while value >= 1000 && unit < units.count - 1 { value /= 1000; unit += 1 }
    let digits = unit == 0 ? 0 : (value < 10 ? 2 : 1)
    return value.formatted(.number.precision(.fractionLength(0...digits))) + " " + units[unit]
}

// Counts with the digit grouping of the active locale. The app's language
// decides the locale (the `AppleLanguages` preference), never a fixed one.
func grouped(_ n: Int) -> String {
    n.formatted(.number.grouping(.automatic))
}

// The text of a key with plural forms (Localizable.stringsdict). The arguments
// follow the entry's own order: by convention the count that selects the form
// first, and its grouped rendering second where the text shows the number.
func plural(_ key: String, _ arguments: CVarArg...) -> String {
    String(format: NSLocalizedString(key, comment: ""), locale: Locale.current, arguments: arguments)
}

struct ActionStyle: ButtonStyle {
    var primary = false
    @Environment(\.isEnabled) var enabled
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 13, weight: .semibold))
            // The height is fixed: a long translation shrinks a little, never wraps.
            .lineLimit(1).minimumScaleFactor(0.8)
            .foregroundStyle(primary ? Color.ink : Color.white)
            .padding(.horizontal, 13).frame(height: 35)
            .background(primary ? Color.aqua : Color.white.opacity(0.07), in: .rect(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).stroke(.white.opacity(0.13)))
            .opacity(!enabled ? 0.38 : configuration.isPressed ? 0.65 : 1)
            .contentShape(Rectangle())
    }
}

struct Sprout: View {
    var body: some View {
        Canvas { context, size in
            context.scaleBy(x: size.width / 40, y: size.height / 40)
            var p = Path()
            for points: [(CGFloat,CGFloat)] in [
                [(20,38),(20,4)], [(20,31),(13,23),(7,23),(2,18)],
                [(20,31),(27,23),(33,23),(38,18)], [(13,23),(8,15),(8,9)],
                [(27,23),(32,15),(32,9)], [(20,17),(14,11),(14,6)], [(20,17),(26,11),(26,6)]
            ] {
                p.addLines(points.map { CGPoint(x: $0.0, y: $0.1) })
            }
            context.stroke(p, with: .color(.aqua), style: StrokeStyle(lineWidth: 2.7, lineCap: .round, lineJoin: .round))
        }.aspectRatio(1, contentMode: .fit).shadow(color: .aqua.opacity(0.55), radius: 8)
    }
}

struct Layers: View {
    var body: some View {
        Canvas { c, size in
            let scale = min(size.width / 360, size.height / 180)
            c.translateBy(x: size.width/2, y: size.height/2)
            c.scaleBy(x: scale, y: scale)
            let colors: [Color] = [.aqua, .cyan, .indigo, .purple, .lilac]
            for i in (0...2).reversed() {
                let w = CGFloat(128 + i * 7), y = CGFloat(i-1) * 34 - 8
                let a = CGPoint(x: -w, y: y+1), b = CGPoint(x: 18, y: y-33)
                let d = CGPoint(x: w, y: y-4), e = CGPoint(x: -17, y: y+35)
                func down(_ p: CGPoint) -> CGPoint { CGPoint(x:p.x,y:p.y+18) }
                func polygon(_ points: [CGPoint]) -> Path {
                    var path = Path()
                    path.addLines(points)
                    path.closeSubpath()
                    return path
                }
                let top = polygon([a,b,d,e])
                let left = polygon([a,e,down(e),down(a)])
                let right = polygon([e,d,down(d),down(e)])
                let rim = GraphicsContext.Shading.linearGradient(Gradient(colors: [.white,.aqua,.white,.lilac,.white]), startPoint:a, endPoint:d)
                c.drawLayer { glow in
                    glow.addFilter(.blur(radius: 12))
                    glow.stroke(top, with: .linearGradient(Gradient(colors:colors),startPoint:a,endPoint:d), lineWidth: 11)
                }
                c.fill(top, with:.linearGradient(Gradient(colors:[.aqua.opacity(0.75), .teal.opacity(0.38), .ink.opacity(0.76), .purple.opacity(0.5), .lilac]),startPoint:a,endPoint:d))
                c.fill(left, with:.linearGradient(Gradient(colors:[.aqua, .teal.opacity(0.25), .ink.opacity(0.6), .aqua]),startPoint:a,endPoint:e))
                c.fill(right, with:.linearGradient(Gradient(colors:[.aqua, .indigo.opacity(0.25), .purple.opacity(0.5), .lilac]),startPoint:e,endPoint:d))
                for face in [top,left,right] {
                    c.stroke(face,with:rim,style:StrokeStyle(lineWidth:1,lineJoin:.round))
                }
            }
        }.accessibilityHidden(true)
    }
}

struct Hero: View {
    let totals: Totals
    var body: some View {
        ZStack(alignment: .leading) {
            LinearGradient(colors: [.aqua.opacity(0.115), .ink, .indigo.opacity(0.17)], startPoint: .topLeading, endPoint: .bottomTrailing)
            HStack { Spacer(); Layers().frame(width: 336).padding(.trailing, 10) }
            VStack(alignment: .leading, spacing: 6) {
                Text("Estimated APFS savings").foregroundStyle(Color.muted).font(.system(size: 16, weight: .medium))
                Text(bytes(totals.shared)).font(.system(size: 52, weight: .bold, design: .rounded)).foregroundStyle(Color.aqua)
                    .minimumScaleFactor(0.7).lineLimit(1)
                HStack(spacing: 8) {
                    Image(systemName: "arrow.down.right.circle.fill").foregroundStyle(Color.amber)
                    Text(bytes(totals.potential)).bold().foregroundStyle(Color.amber)
                    Text("in duplicates").foregroundStyle(Color.muted)
                    Text("·  \(bytes(totals.size)) logical").foregroundStyle(Color.muted)
                }.font(.system(size: 13)).lineLimit(1).minimumScaleFactor(0.8)
            }.padding(.leading, 25).padding(.trailing, 288)
        }
        .frame(height: 166)
        .clipShape(.rect(cornerRadius: 19))
        .overlay(RoundedRectangle(cornerRadius: 19).stroke(LinearGradient(colors: [.aqua.opacity(0.33),.lilac.opacity(0.28)],startPoint:.leading,endPoint:.trailing)))
        .help("Logical bytes shared between the analyzed files. Physical savings and the eligible total may differ.")
    }
}

struct Issues: View {
    @ObservedObject var store: Store
    var excluding: String? = nil
    var body: some View {
        ForEach(store.errors.keys.filter { $0 != excluding }.sorted(), id: \.self) { path in
            HStack {
                Image(systemName: "exclamationmark.triangle").foregroundStyle(Color.amber)
                Text(verbatim: "\((path as NSString).lastPathComponent) · \(store.errors[path] ?? "")")
                    .font(.callout).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                if !store.repos.contains(where: { $0.path == path }) {
                    Button("Forget") { store.forget(path) }.disabled(store.busy != nil)
                }
            }.padding(12).background(Color.amber.opacity(0.09), in: .rect(cornerRadius: 10))
        }
    }
}
