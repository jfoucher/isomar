#if os(macOS)
import AppKit
#else
import UIKit
#endif
import SwiftUI

// Route sharing (design/route-sharing.md, §7): a route or a weather-route result written by the engine as a
// `.mar` file (`route_share`, `result_share`, a job), then offered to the system's share sheet when the
// engine says it is written (ISOMAR_UI_SHARE_FILE). A `.mar` or GPX file opened here (Finder, AirDrop,
// "Open in Isomar") is copied out of where it came and handed to the engine's `open_file`.

/// The view behind a Share button, for the share sheet to hang from (an iPad's popover, the Mac's picker).
final class ShareSource {
    #if os(macOS)
    weak var view: NSView?
    #else
    weak var view: UIView?
    #endif
}

#if os(macOS)
private struct ShareAnchor: NSViewRepresentable {
    let source: ShareSource
    func makeNSView(context: Context) -> NSView {
        let v = NSView()
        source.view = v
        return v
    }
    func updateNSView(_ v: NSView, context: Context) { source.view = v }
}
#else
private struct ShareAnchor: UIViewRepresentable {
    let source: ShareSource
    func makeUIView(context: Context) -> UIView {
        let v = UIView()
        v.isUserInteractionEnabled = false
        source.view = v
        return v
    }
    func updateUIView(_ v: UIView, context: Context) { source.view = v }
}
#endif

/// Sends what the engine wrote and opens what arrives.
final class Sharing {
    static let shared = Sharing()

    /// The button that asked for the file last: the sheet opens from it.
    fileprivate var source: ShareSource?
    /// A file the user asked to be written where they chose (Export Route…): it is not offered to send.
    var exportTarget: String?

    /// The engine wrote `path`: the share sheet for it, from the button that asked.
    func present(path: String, warning: String?) {
        let model = IsomarModel.shared
        if let target = exportTarget, target == path {
            exportTarget = nil
            model.show(toast: warning ?? "Saved \(URL(fileURLWithPath: path).lastPathComponent)")
            return
        }
        let url = URL(fileURLWithPath: path)
        #if os(macOS)
        if let w = warning { model.show(toast: w) }
        guard let view = source?.view.flatMap({ $0.window == nil ? nil : $0 })
            ?? (NSApp.keyWindow ?? NSApp.windows.first(where: { $0.isVisible && $0.canBecomeMain }))?.contentView else { return }
        // Without the button (its page closed meanwhile), from the top of the window.
        let rect = view === source?.view ? view.bounds : NSRect(x: view.bounds.midX, y: view.bounds.maxY - 40, width: 1, height: 1)
        NSSharingServicePicker(items: [url]).show(relativeTo: rect, of: view, preferredEdge: .minY)
        #else
        let share: () -> Void = { [weak self] in self?.sheet(url) }
        guard let w = warning, let p = Platform.presenter else { share(); return }
        // The share sheet covers the toasts: a big file is said before it opens.
        let a = UIAlertController(title: nil, message: w, preferredStyle: .alert)
        a.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        a.addAction(UIAlertAction(title: "Share", style: .default) { _ in share() })
        p.present(a, animated: true)
        #endif
    }

    #if !os(macOS)
    private func sheet(_ url: URL) {
        guard let presenter = Platform.presenter else { return }
        let vc = UIActivityViewController(activityItems: [url], applicationActivities: nil)
        if let pop = vc.popoverPresentationController {
            if let v = source?.view, v.window != nil {
                pop.sourceView = v
                pop.sourceRect = v.bounds
            } else {
                pop.sourceView = presenter.view
                pop.sourceRect = CGRect(x: presenter.view.bounds.midX, y: presenter.view.bounds.midY, width: 1, height: 1)
                pop.permittedArrowDirections = []
            }
        }
        presenter.present(vc, animated: true)
    }
    #endif

    /// A file opened here from elsewhere: copied into a folder of the app's own (the original may be
    /// readable only for now, or be deleted by whoever sent it), then opened by the engine by what it
    /// holds. The copy goes once the engine has had time to read it.
    func receive(_ url: URL) {
        guard url.isFileURL else { return }
        let fm = FileManager.default
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let dir = fm.temporaryDirectory.appendingPathComponent("Incoming").appendingPathComponent(UUID().uuidString)
        let dest = dir.appendingPathComponent(url.lastPathComponent)
        do {
            try fm.createDirectory(at: dir, withIntermediateDirectories: true)
            try fm.copyItem(at: url, to: dest)
        } catch {
            IsomarModel.alert("Could not open the file", error.localizedDescription)
            return
        }
        // iOS puts what it copies for the app in Documents/Inbox: the copy here is the one kept.
        if url.path.contains("/Documents/Inbox/") { try? fm.removeItem(at: url) }
        #if os(iOS)
        // What was tapped on a phone's chart would hide the route or weather route the file opens.
        IsomarModel.shared.closeChartItem()
        #endif
        if let e = IsomarModel.shared.send("open_file", ["path": dest.path]) {
            IsomarModel.alert("Could not open the file", e)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 300) { try? fm.removeItem(at: dir) }
    }
}

extension IsomarModel {
    /// Route `id` written as a `.mar` file and offered to send.
    func shareRoute(_ id: Int64) { send("route_share", ["id": id]) }

    /// The weather route previewed written as a `.mar` file and offered to send.
    func shareResult() { send("result_share") }

    #if os(macOS)
    /// Route `id` (0: the weather route previewed) written as a `.mar` file where the user says.
    func exportShared(_ id: Int64) {
        let name = call("share_file_name", ["id": id], as: String.self) ?? "route.mar"
        choose(open: false, types: ["mar"], name: name) { path in
            Sharing.shared.exportTarget = path
            if id > 0 { self.send("route_share", ["id": id, "path": path]) } else { self.send("result_share", ["path": path]) }
        }
    }
    #endif
}

/// Share, for a route or the weather route previewed: the engine writes the file (job `share`), then the
/// share sheet opens from this button. `iconOnly` where there is no room for the word.
struct ShareButton: View {
    @ObservedObject var model: IsomarModel
    var iconOnly = false
    let start: () -> Void
    @State private var source = ShareSource()

    var body: some View {
        Button {
            model.job("share") {
                Sharing.shared.source = source
                start()
            }
        } label: {
            if iconOnly {
                if model.busy("share") { ProgressView().controlSize(.small) } else { Image(systemName: "square.and.arrow.up") }
            } else {
                JobLabel(title: "Share", systemImage: "square.and.arrow.up", busy: model.busy("share"))
            }
        }
        .background(ShareAnchor(source: source))
        .modifier(JobBusy(busy: model.busy("share")))
        .help("Send to another device: AirDrop, Messages, Mail…")
        .accessibilityLabel("Share")
    }
}
