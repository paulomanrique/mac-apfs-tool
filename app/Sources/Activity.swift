import SwiftUI

struct ActivityBanner: View {
    @ObservedObject var store: Store

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                ProgressView().controlSize(.small).tint(Color.aqua)
                Text(store.busy ?? "").font(.headline).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 4)
                Text(store.started, style: .timer).monospacedDigit()
                    .foregroundStyle(Color.aqua).fixedSize()
                if store.canCancel {
                    let title: LocalizedStringKey = store.cancelling ? "Canceling…" : "Cancel"
                    Button(title) { store.cancelRefresh() }
                        .buttonStyle(ActionStyle()).disabled(store.cancelling)
                        .help("Stop the analysis. Previous results are kept.")
                }
            }
            if let progress = store.progress {
                HStack {
                    Text(progress.stage).foregroundStyle(Color.aqua)
                    Spacer(minLength: 6)
                    Text(progress.detail).monospacedDigit()
                }.font(.callout).lineLimit(1).minimumScaleFactor(0.82)
                if let fraction = progress.fraction {
                    GeometryReader { geo in
                        Capsule().fill(Color.white.opacity(0.13))
                            .overlay(alignment: .leading) {
                                Capsule().fill(Color.aqua).frame(width: geo.size.width * fraction)
                            }
                    }.frame(height: 5)
                        .accessibilityLabel(progress.replacing ? Text("Candidates reviewed") : Text("Step progress"))
                        .accessibilityValue(fraction.formatted(.percent))
                }
                Text(progress.path.isEmpty ? String(localized: "Preparing replacements…") : progress.path)
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(Color.muted).lineLimit(1).truncationMode(.middle)
                    .help(progress.path)
            } else if store.activeRepo != nil {
                Text("Finding worktrees and checking the repository…")
                    .foregroundStyle(Color.muted).font(.callout)
            }
        }
        .padding(14).background(Color.aqua.opacity(0.075), in: .rect(cornerRadius: 13))
        .overlay(RoundedRectangle(cornerRadius: 13).stroke(Color.aqua.opacity(0.25)))
        .accessibilityElement(children: .combine)
    }
}

struct OutcomeBanner: View {
    let result: Outcome
    let dismiss: () -> Void
    @LocalState private var details = false
    private var color: Color { result.failed ? .amber : .aqua }

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: result.failed ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .font(.title3).foregroundStyle(color)
            VStack(alignment: .leading, spacing: 4) {
                Text(result.title).font(.headline).foregroundStyle(color).lineLimit(1).truncationMode(.middle)
                Text(result.detail).font(.callout).lineLimit(3).textSelection(.enabled).help(result.detail)
            }
            Spacer(minLength: 0)
            if result.failed {
                Button("Details") { details = true }
                    .popover(isPresented: $details) {
                        ScrollView {
                            Text(result.detail).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                        }.padding(16).frame(width: 440, height: 190)
                    }
            }
            Button(action: dismiss) { Image(systemName: "xmark.circle.fill").font(.title3) }
                .buttonStyle(.plain).foregroundStyle(Color.muted).help("Dismiss result")
        }.padding(14).background(color.opacity(0.075), in: .rect(cornerRadius: 13))
            .overlay(RoundedRectangle(cornerRadius: 13).stroke(color.opacity(0.25)))
    }
}
