//  MacLinks.swift — Spatiand as what this Mac opens links with.
//
//  Once the owner has chosen it so (the settings window, Computers), macOS hands every link pressed on this
//  Mac to Spatiand, starting it for one if it is not running. Each goes to one of three places (`places`):
//
//    * the device that uses this Mac, where the application that asked is in use there and the link may go
//      (`sp_host_open_link`, which decides);
//    * **this Mac's own browser**, the one it had before Spatiand: for an application in use on the device
//      whose link stays, and for a link the device asks to have opened here -- its window is shown there;
//    * SpatiMesh on this Mac, for every other: in the room, or as a window on the desktop (`Room.openLink`).
//
//  **A link is never handed back to macOS's default**, which is Spatiand: it would come round for ever. The
//  own browser is always named. And **a link is never written whole**: what signs somebody in is in it.
//  `HostLink.forLog` is all that may be printed of one, and of one that has nothing to do with a device
//  nothing is, unless it opened nowhere.
//
//  All of it is on the main thread.

import AppKit
import CSpatiand

final class MacLinks: NSObject {
    static let shared = MacLinks()

    // MARK: where a link goes (`--selftest-local` holds these to their cases)

    enum Place { case device, browser, spatimesh }

    enum Word: Equatable {
        /// An application's, by macOS: whether that is Spatiand itself, its room or a program of its; whether it
        /// is in use on a device that uses this Mac; and whether the link has gone there.
        case pressed(ours: Bool, used: Bool, sent: Bool)
        /// The device had it, and asks for it to be opened on this Mac.
        case asked
        /// It went to a device that has left and never said that it had it.
        case unheard
        /// Spatiand is ending, or is the second of two: SpatiMesh is not to be started any more.
        case ending
    }

    /// Where a link goes, and where next if it is not taken there. Nowhere is macOS's default among them.
    static func places(_ word: Word) -> [Place] {
        switch word {
        case .pressed(ours: true, used: _, sent: _): return [.spatimesh, .browser]
        case .pressed(ours: false, used: _, sent: true): return [.device]
        case .pressed(ours: false, used: true, sent: false): return [.browser, .spatimesh]
        case .pressed(ours: false, used: false, sent: false): return [.spatimesh, .browser]
        case .asked: return [.browser, .spatimesh]
        case .unheard: return [.spatimesh, .browser]
        case .ending: return [.browser]
        }
    }

    /// The address as it is opened, if it is one of the web: its scheme in small letters, which is how SpatiMesh
    /// and a device take it.
    static func web(_ text: String) -> String? {
        for scheme in ["https://", "http://"] where text.lowercased().hasPrefix(scheme) && text.count > scheme.count {
            return scheme + text.dropFirst(scheme.count)
        }
        return nil
    }

    /// Which of the applications a link comes from, the nearest first, a device has in use, by what name it
    /// knows its windows, and how it is in use there (`SP_LINK_*`): it is shown there by itself (`windows`), on a
    /// screen that is shown there (`onScreen`), or was started from there.
    static func inUse(_ bundles: [String], windows: Set<String>, onScreen: Set<String>, launched: Set<String>) -> (app: String, asker: UInt32)? {
        for bundle in bundles {
            let started = launched.contains(bundle) ? UInt32(SP_LINK_LAUNCHED) : 0
            if windows.contains(bundle) { return (bundle, UInt32(SP_LINK_SHOWN) | started) }
            if onScreen.contains(bundle) { return (MacScreens.bundle, UInt32(SP_LINK_SHOWN) | started) }
            if started != 0 { return (bundle, started) }
        }
        return nil
    }

    /// Which browser is this Mac's own: the one it had before Spatiand, else Safari -- never Spatiand, nor one that is gone.
    static func ownBrowser(kept: String?, isOurs: (String) -> Bool, isHere: (String) -> Bool) -> String? {
        [kept ?? "", "com.apple.Safari"].first { !$0.isEmpty && !isOurs($0) && isHere($0) }
    }

    // MARK: taking them

    /// Who asked for a link: the process, and it and its parents up to the application they belong to. Looked at as
    /// the link comes: the `open` of a shell is gone in a moment.
    private struct Asker {
        var ours = false
        var bundles: [String] = []

        init(_ sender: pid_t) {
            let here = Bundle.main.bundleURL.resolvingSymlinksInPath().path + "/"
            var current = sender
            for _ in 0..<12 {
                guard current > 1 else { return }
                // (By where its program is too: a SpatiMesh that outlived the Spatiand that started it has no parent.)
                var path = [CChar](repeating: 0, count: 4096)
                let known = proc_pidpath(current, &path, UInt32(path.count)) > 0
                if current == ProcessInfo.processInfo.processIdentifier || known && String(cString: path).hasPrefix(here) { ours = true }
                if let bundle = NSRunningApplication(processIdentifier: current)?.bundleIdentifier { bundles.append(bundle) }
                var info = kinfo_proc()
                var size = MemoryLayout<kinfo_proc>.size
                var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, current]
                guard sysctl(&mib, 4, &info, &size, nil, 0) == 0, size > 0 else { return }
                let parent = info.kp_eproc.e_ppid
                if parent == current { return }
                current = parent
            }
        }
    }

    private enum Stage { case starting, open, ending }
    private var stage = Stage.starting
    /// Those that came before the host and the room were up, the one Spatiand was started for among them.
    private var waiting: [(url: String, asker: Asker)] = []

    /// From here on macOS's links are taken. Before the app has finished starting: the link it was started for
    /// is handed over by then. Until the owner makes Spatiand this Mac's browser none comes.
    func listen() {
        NSAppleEventManager.shared().setEventHandler(self, andSelector: #selector(handed(_:reply:)),
                                                     forEventClass: AEEventClass(kInternetEventClass), andEventID: AEEventID(kAEGetURL))
    }

    @objc private func handed(_ event: NSAppleEventDescriptor, reply: NSAppleEventDescriptor) {
        guard let text = event.paramDescriptor(forKeyword: AEKeyword(keyDirectObject))?.stringValue else { return }
        let sender = event.attributeDescriptor(forKeyword: AEKeyword(keySenderPIDAttr))?.int32Value ?? 0
        guard let url = Self.web(text) else {
            print("links: something that is no address of the web was handed over (\(HostLink.forLog(text))); it is opened nowhere")
            return
        }
        let asker = Asker(sender)
        if stage == .starting { waiting.append((url, asker)) } else { go(url, asker) }
    }

    /// The host and the room are up, or as far as they come by themselves: what waited is opened.
    func begin() {
        guard stage == .starting else { return }
        stage = .open
        let these = waiting
        waiting = []
        for link in these { go(link.url, link.asker) }
    }

    /// Spatiand is ending: a link that still comes is the Mac's own browser's.
    func end() { stage = .ending }

    /// This Spatiand is the second of two and stops: a link it was started for is opened first, in the Mac's own
    /// browser, and `then` it goes. False with none, and nothing done.
    func leave(_ then: @escaping () -> Void) -> Bool {
        end()
        let these = waiting
        waiting = []
        guard !these.isEmpty else { return false }
        var left = these.count
        for link in these {
            inBrowser(link.url) { _ in
                left -= 1
                if left == 0 { then() }
            }
        }
        // (Whatever the browser does.)
        DispatchQueue.main.asyncAfter(deadline: .now() + 5, execute: then)
        return true
    }

    /// A link that went to the device is to be opened here after all (`HostLink.onLink`). Also from a host that
    /// has stopped meanwhile.
    func cameBack(_ link: [String: Any]) {
        guard let url = (link["url"] as? String).flatMap(Self.web) else { return }
        let asked = link["why"] as? String == "asked"
        open(url, in: Self.places(stage == .ending ? .ending : asked ? .asked : .unheard), onDevice: asked)
    }

    private func go(_ url: String, _ asker: Asker) {
        guard stage != .ending else { open(url, in: Self.places(.ending), onDevice: false); return }
        // (Spatiand's own is not even asked about: it would come back to this Mac's own room.)
        let answer = asker.ours ? (used: false, sent: false) : MacHost.shared.linkAsked(url, by: asker.bundles)
        if answer.sent {
            // macOS brings forward whom it hands a link: the application in use on the device has the Mac's keys
            // back, or what is typed there next goes nowhere.
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) {
                guard NSApp.isActive else { return }
                let apps = asker.bundles.compactMap { NSRunningApplication.runningApplications(withBundleIdentifier: $0).first }
                apps.first { $0.activationPolicy == .regular }?.activate()
            }
        }
        open(url, in: Self.places(.pressed(ours: asker.ours, used: answer.used, sent: answer.sent)), onDevice: answer.used)
    }

    // MARK: opening them

    /// Opened in the first of these places that takes it. `onDevice`: somebody at a device waits for it, not at this Mac.
    private func open(_ url: String, in places: [Place], onDevice: Bool) {
        guard let place = places.first else {
            print("links: a link to \(HostLink.forLog(url)) opened nowhere")
            let words = "A link was not opened\nNeither SpatiMesh nor another browser of this Mac\u{2019}s took it"
            // To whoever waits for it: at the device, in the glasses, or at the Mac.
            if onDevice, MacHost.shared.attached { MacHost.shared.tell(words) }
            else if Room.shared.inGlasses { Notices.shared.tell(words) }
            else if stage == .open { PairingUI.alert("A link was not opened", "Neither SpatiMesh nor another browser of this Mac\u{2019}s took it.") }
            return
        }
        let rest = Array(places.dropFirst())
        switch place {
        case .device:
            return
        case .spatimesh:
            if !Room.shared.openLink(url) { open(url, in: rest, onDevice: onDevice) }
        case .browser:
            inBrowser(url) { [weak self] browser in
                guard let browser else { self?.open(url, in: rest, onDevice: onDevice); return }
                if onDevice { MacHost.shared.showWindows(of: browser) }
            }
        }
    }

    /// Opened with the Mac's own browser, by name. `done`: which one, or nil where it was not opened.
    private func inBrowser(_ link: String, _ done: @escaping (String?) -> Void) {
        guard let url = URL(string: link), let id = Self.ownBrowser(), let browser = NSWorkspace.shared.urlForApplication(withBundleIdentifier: id) else {
            print("links: this Mac has no browser of its own to open a link with")
            done(nil)
            return
        }
        NSWorkspace.shared.open([url], withApplicationAt: browser, configuration: NSWorkspace.OpenConfiguration()) { _, error in
            // (Not in macOS's own words, which may have the link in them.)
            let code = error.map { ($0 as NSError).code }
            DispatchQueue.main.async {
                if let code { print("links: \(id) did not open a link (\(code))") }
                done(code == nil ? id : nil)
            }
        }
    }

    // MARK: this Mac's browser

    private static func ownBrowser() -> String? {
        ownBrowser(kept: Settings.browserBefore, isOurs: isOurs, isHere: { NSWorkspace.shared.urlForApplication(withBundleIdentifier: $0) != nil })
    }

    /// Whether a bundle is Spatiand, or one it carries (SpatiMesh).
    private static func isOurs(_ id: String) -> Bool {
        if id.lowercased() == (Bundle.main.bundleIdentifier ?? "").lowercased() { return true }
        let here = Bundle.main.bundleURL.resolvingSymlinksInPath().path + "/"
        return NSWorkspace.shared.urlForApplication(withBundleIdentifier: id)?.resolvingSymlinksInPath().path.hasPrefix(here) ?? false
    }

    /// What macOS opens links of this scheme with now, by its bundle's identifier. Only looked up: no question is put.
    private static func browserNow(_ scheme: String) -> String? {
        guard let url = URL(string: scheme + "://example.com"), let app = NSWorkspace.shared.urlForApplication(toOpen: url) else { return nil }
        return Bundle(url: app)?.bundleIdentifier
    }

    private static func name(_ id: String?) -> String {
        guard let id, let app = NSWorkspace.shared.urlForApplication(withBundleIdentifier: id) else { return "none" }
        return FileManager.default.displayName(atPath: app.path).replacingOccurrences(of: ".app", with: "")
    }

    /// For the settings: whether Spatiand is this Mac's browser, what is, and what would be instead of it.
    static func standing() -> (ours: Bool, now: String, own: String) {
        let now = browserNow("https")
        let ours = now.map(isOurs) ?? false
        return (ours, ours ? "Spatiand" : name(now), name(ownBrowser()))
    }

    /// **Make Spatiand this Mac's browser, or give links back to the one before it.** Only from the settings' two
    /// buttons, pressed: macOS asks the owner to confirm it, and nothing else in Spatiand may put that question up.
    /// `done` on the main thread: what went wrong, or nil.
    static func change(toSpatiand: Bool, _ done: @escaping (String?) -> Void) {
        let app: URL
        if toSpatiand {
            guard let id = Bundle.main.bundleIdentifier, Bundle.main.bundleURL.pathExtension == "app" else {
                done("This Spatiand is not run from its application.")
                return
            }
            // The one there is, kept first: it is where links go that are not for SpatiMesh.
            if let now = browserNow("https"), !isOurs(now) { Settings.browserBefore = now }
            app = Bundle.main.bundleURL
            print("links: asked in the settings to be this Mac\u{2019}s browser (\(id)); before it: \(Settings.browserBefore ?? "none known")")
        } else {
            guard let id = ownBrowser(), let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: id) else {
                done("No other browser was found on this Mac.")
                return
            }
            app = url
            print("links: asked in the settings to give links back to \(id)")
        }
        let wanted = Bundle(url: app)?.bundleIdentifier?.lowercased()
        let unchanged = "macOS left it as it was."
        NSWorkspace.shared.setDefaultApplication(at: app, toOpenURLsWithScheme: "http") { error in
            let problem = error?.localizedDescription
            DispatchQueue.main.async {
                // (Refused by the owner, it is as it was: not asked again for the other scheme.)
                guard problem == nil, browserNow("http")?.lowercased() == wanted else { done(problem ?? unchanged); return }
                // macOS's one question is about both schemes; where only the one has changed, the other is asked for too.
                guard browserNow("https")?.lowercased() != wanted else { done(nil); return }
                NSWorkspace.shared.setDefaultApplication(at: app, toOpenURLsWithScheme: "https") { error in
                    let problem = error?.localizedDescription
                    DispatchQueue.main.async { done(problem ?? (browserNow("https")?.lowercased() == wanted ? nil : unchanged)) }
                }
            }
        }
    }
}
