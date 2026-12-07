//  MacCapture.swift — this Mac's own windows, brought into the room.
//
//  A host's windows arrive as video. A window of this Mac needs no video at all: ScreenCaptureKit
//  hands over its picture as a GPU surface, which the room draws as it is. So a Mac window in the
//  glasses costs a capture and a texture, with no encode, no decode and no network.
//
//  Needs the Screen Recording permission, which macOS asks for the first time a window is
//  captured. Clicking and typing into one needs Accessibility as well, to post events at it; see
//  `MacInput`.

import AppKit
import ApplicationServices
import CoreMedia
import ScreenCaptureKit

/// The window of an accessibility element, by number: not in any header, and what every tool that
/// maps one kind of window to the other uses.
@_silgen_name("_AXUIElementGetWindow")
private func _AXUIElementGetWindow(_ element: AXUIElement, _ id: UnsafeMutablePointer<CGWindowID>) -> AXError

/// A window of this Mac that could be brought into the room.
struct MacWindowInfo: Equatable {
    let windowID: CGWindowID
    let pid: pid_t
    let bundle: String
    let app: String
    let title: String
    /// In points, in the global space with its origin at the top left of the main display.
    let frame: CGRect
    /// Set when this is not a window but a whole screen, shown as one; see `MacScreens`.
    var display: CGDirectDisplayID? = nil
    /// macOS asking something -- a permission, a password, whether to open what was downloaded
    /// -- in a panel of a system agent's; see `MacWindows.isPrompt`.
    var prompt = false
}

enum MacWindows {
    /// The ids of Mac windows in the room start here, clear of the host's (which are small) and of
    /// Spatiand's own panels (which are at the top).
    static let firstID: UInt16 = 0x8000
    static func isMac(_ id: UInt16) -> Bool { id >= firstID && id < 0xFFF0 }

    /// Whether the permission to capture is in hand, asking for it if it is not.
    static func allowed(ask: Bool) -> Bool {
        if CGPreflightScreenCaptureAccess() { return true }
        if ask { CGRequestScreenCaptureAccess() }
        return false
    }

    /// A window reaching past the screens is slid back onto them. It stays where it was when the
    /// display it was on goes, as the glasses' does when unplugged: its picture and keys still come
    /// and go, and the real pointer, which clicks and scrolls need, cannot reach the part outside.
    /// Whether it moved.
    @discardableResult
    static func bringOntoScreen(_ info: MacWindowInfo, frame: CGRect) -> Bool {
        var count: UInt32 = 0
        var displays = [CGDirectDisplayID](repeating: 0, count: 16)
        guard CGGetActiveDisplayList(16, &displays, &count) == .success, count > 0, frame.width > 0 else { return false }
        let screens = displays.prefix(Int(count)).map { CGDisplayBounds($0) }
        func shown(_ screen: CGRect) -> CGFloat {
            let part = screen.intersection(frame)
            return part.isNull ? 0 : part.width * part.height
        }
        guard screens.map(shown).reduce(0, +) < frame.width * frame.height * 0.99 else { return false }
        let screen = screens.max { shown($0) < shown($1) } ?? CGDisplayBounds(CGMainDisplayID())
        // Slid as little as fits; one taller or wider than the screen keeps its top left there.
        var origin = CGPoint(x: min(max(frame.minX, screen.minX), max(screen.minX, screen.maxX - frame.width)),
                             y: min(max(frame.minY, screen.minY), max(screen.minY, screen.maxY - frame.height)))
        // macOS holds windows below the menu bar, which this does not know the height of.
        guard abs(origin.x - frame.minX) > 2 || abs(origin.y - frame.minY) > 40, let window = axWindow(info) else { return false }
        if abs(origin.y - frame.minY) <= 40 { origin.y = frame.minY }
        guard let value = AXValueCreate(.cgPoint, &origin) else { return false }
        print("host: \(info.app) reached past the screens at \(Int(frame.minX)),\(Int(frame.minY)): brought back")
        return AXUIElementSetAttributeValue(window, kAXPositionAttribute as CFString, value) == .success
    }

    /// The accessibility element of a window, for closing it and sizing it. Needs Accessibility.
    static func axWindow(_ info: MacWindowInfo) -> AXUIElement? {
        let app = AXUIElementCreateApplication(info.pid)
        // An application that is busy answers when it likes; not waited for at length.
        AXUIElementSetMessagingTimeout(app, 0.5)
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(app, kAXWindowsAttribute as CFString, &value) == .success,
              let windows = value as? [AXUIElement] else { return nil }
        return windows.first { w in
            var id: CGWindowID = 0
            return _AXUIElementGetWindow(w, &id) == .success && id == info.windowID
        }
    }

    /// Whether this is a window in its own right -- a document, a browser window, a dialog --
    /// and not something an application puts up beside one: the list under an address bar, a
    /// tooltip, a menu. Those come and go with every keystroke, and each taken for a window
    /// was a new window in the room that took the keys from the one being typed in.
    /// The window the Mac has in front: the frontmost application's focused window.
    static func frontWindow() -> CGWindowID? {
        guard let app = NSWorkspace.shared.frontmostApplication else { return nil }
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(AXUIElementCreateApplication(app.processIdentifier), kAXFocusedWindowAttribute as CFString, &value) == .success,
              let window = value, CFGetTypeID(window) == AXUIElementGetTypeID() else { return nil }
        var id: CGWindowID = 0
        return _AXUIElementGetWindow(window as! AXUIElement, &id) == .success && id != 0 ? id : nil
    }

    static func isOrdinary(_ info: MacWindowInfo) -> Bool { ordinary(info) ?? false }

    /// As `isOrdinary`, but nil when it cannot be told yet: a window just opened is on the
    /// screen's list a moment before its application lists it, or names what kind it is. A
    /// sign-in window opened by a page was asked about in that moment, taken for a menu, and
    /// never looked at again -- the login waited in a window nobody could see.
    static func ordinary(_ info: MacWindowInfo) -> Bool? {
        guard let window = axWindow(info) else { return nil }
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(window, kAXSubroleAttribute as CFString, &value) == .success, let subrole = value as? String else { return nil }
        if subrole == (kAXUnknownSubrole as String) { return nil }
        return subrole == (kAXStandardWindowSubrole as String) || subrole == (kAXDialogSubrole as String)
    }

    /// Where a window is, on screen or not, in points. (Asked for by its number alone, a
    /// window that is not on screen is not found: a tab that is not the one chosen. So it is
    /// looked for among them all.)
    static func bounds(_ id: CGWindowID) -> CGRect? {
        for window in (CGWindowListCopyWindowInfo([.optionAll], kCGNullWindowID) as? [[String: Any]]) ?? [] where (window[kCGWindowNumber as String] as? CGWindowID) == id {
            guard let bounds = window[kCGWindowBounds as String] as? NSDictionary else { return nil }
            return CGRect(dictionaryRepresentation: bounds)
        }
        return nil
    }

    /// Ask a window to be this size, in points. It may decline: a window has its own limits.
    @discardableResult
    static func resize(_ info: MacWindowInfo, toPoints size: CGSize) -> Bool {
        guard let window = axWindow(info) else { return false }
        var wanted = size
        guard let value = AXValueCreate(.cgSize, &wanted) else { return false }
        return AXUIElementSetAttributeValue(window, kAXSizeAttribute as CFString, value) == .success
    }

    /// **A window the Mac has put where the room's pointer cannot go.** On the glasses' display, or
    /// on no display at all (Chrome opened a window left of the glasses, beyond every screen):
    /// the room aims the real cursor at the window, macOS cannot put it there and puts it on
    /// the glasses' display instead -- the cursor in the glasses, which it must never be -- and
    /// what is clicked is not what is pointed at. Such a window is moved onto the Mac's own
    /// screen before the room takes it.
    static func stranded(_ frame: CGRect, glasses: CGDirectDisplayID?) -> Bool {
        var ids = [CGDirectDisplayID](repeating: 0, count: 16)
        var count: UInt32 = 0
        guard CGGetActiveDisplayList(16, &ids, &count) == .success else { return false }
        if let glasses, CGDisplayBounds(glasses).intersects(frame) { return true }
        var covered = 0.0
        for id in ids.prefix(Int(count)) where id != glasses {
            let part = CGDisplayBounds(id).intersection(frame)
            if !part.isNull { covered += Double(part.width * part.height) }
        }
        return covered < Double(frame.width * frame.height) * 0.3
    }

    /// The window moved onto the main display, if it was stranded; its info with the new frame.
    static func bringOntoMain(_ info: MacWindowInfo, glasses: CGDirectDisplayID?) -> MacWindowInfo {
        guard info.display == nil, stranded(info.frame, glasses: glasses), let window = axWindow(info) else { return info }
        let main = CGDisplayBounds(CGMainDisplayID())
        let x = main.minX + max(40, min(120, (main.width - info.frame.width) / 2))
        let y = main.minY + max(40, min(120, (main.height - info.frame.height) / 2))
        var to = CGPoint(x: x, y: y)
        guard let value = AXValueCreate(.cgPoint, &to),
              AXUIElementSetAttributeValue(window, kAXPositionAttribute as CFString, value) == .success else { return info }
        print("windows: \(info.app) \u{201C}\(info.title)\u{201D} was at \(info.frame.origin), off the Mac's screen; moved to \(to)")
        return MacWindowInfo(windowID: info.windowID, pid: info.pid, bundle: info.bundle, app: info.app, title: info.title,
                             frame: CGRect(origin: to, size: info.frame.size), display: info.display, prompt: info.prompt)
    }

    /// A window's size now, in points, for tests.
    static func currentFrame(_ info: MacWindowInfo) -> CGRect? {
        guard let window = axWindow(info) else { return nil }
        var v: CFTypeRef?
        var size = CGSize.zero
        guard AXUIElementCopyAttributeValue(window, kAXSizeAttribute as CFString, &v) == .success, let v,
              AXValueGetValue(v as! AXValue, .cgSize, &size) else { return nil }
        return CGRect(origin: .zero, size: size)
    }

    /// The text in a window's text area, for tests.
    static func text(_ info: MacWindowInfo) -> String? {
        guard let window = axWindow(info) else { return nil }
        func find(_ e: AXUIElement, _ depth: Int) -> String? {
            var v: CFTypeRef?
            if AXUIElementCopyAttributeValue(e, kAXRoleAttribute as CFString, &v) == .success, (v as? String) == "AXTextArea",
               AXUIElementCopyAttributeValue(e, kAXValueAttribute as CFString, &v) == .success { return v as? String }
            guard depth < 6, AXUIElementCopyAttributeValue(e, kAXChildrenAttribute as CFString, &v) == .success,
                  let kids = v as? [AXUIElement] else { return nil }
            for k in kids { if let t = find(k, depth + 1) { return t } }
            return nil
        }
        return find(window, 0)
    }

    /// The system's agents that ask the person at the Mac something, in a panel above every
    /// window: a permission (UserNotificationCenter, which shows every privacy prompt, and the
    /// accessibility one's own), a password or a fingerprint (SecurityAgent, LocalAuthentication),
    /// whether to open something downloaded (CoreServicesUIAgent).
    static let promptAgents: Set<String> = [
        "com.apple.UserNotificationCenter",
        "com.apple.accessibility.universalAccessAuthWarn",
        "com.apple.SecurityAgent",
        "com.apple.LocalAuthentication.UIAgent",
        "com.apple.CoreServicesUIAgent",
    ]

    /// Whether a window is one of those questions: in the glasses nothing on the Mac's own
    /// screen is seen, and a question no one sees is one no one answers.
    static func isPrompt(bundle: String, layer: Int) -> Bool {
        layer > 0 && layer < 1000 && promptAgents.contains(bundle)
    }

    /// Whether a window is a panel the Mac itself put up for one of Spatiand's own applications:
    /// the Mac's print panel, which SpatiMesh opens for "Print using system dialog" (a printer's
    /// own options -- an accounting code, trays, finishing -- are in that panel and nowhere
    /// else). Such an application's windows are Wayland's and in the room already; this one is
    /// the Mac's, above the ordinary windows where nothing looked for it, so a wearer who asked
    /// to print saw nothing happen. Known by where the program is, inside this application; and
    /// below the level of menus, so that the panel's own pop-up lists are not taken for panels.
    static func isOwnPanel(pid: pid_t, layer: Int) -> Bool {
        guard layer > 0, layer < 20,
              let program = NSRunningApplication(processIdentifier: pid)?.executableURL?.resolvingSymlinksInPath().path else { return false }
        let helpers = Bundle.main.bundleURL.resolvingSymlinksInPath().appendingPathComponent("Contents/Helpers").path
        return program.hasPrefix(helpers + "/")
    }

    /// The windows worth offering: ordinary, on screen, big enough to be a window and not one of
    /// Spatiand's own; and macOS's questions, which sit above the ordinary windows, with the
    /// panels macOS puts up for Spatiand's own applications.
    static func list() async -> [MacWindowInfo] {
        guard let content = try? await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true) else { return [] }
        let mine = ProcessInfo.processInfo.processIdentifier
        // A test that closes and kills what it is shown is shown only its own application.
        let only = ProcessInfo.processInfo.environment["SPATIAND_TEST_ONLY_BUNDLE"]
        return content.windows.compactMap { w in
            guard let app = w.owningApplication, app.processID != mine, !app.applicationName.isEmpty, w.isOnScreen else { return nil }
            if let only, app.bundleIdentifier != only { return nil }
            if isPrompt(bundle: app.bundleIdentifier, layer: w.windowLayer), w.frame.width >= 60, w.frame.height >= 40 {
                var info = MacWindowInfo(windowID: w.windowID, pid: app.processID, bundle: app.bundleIdentifier, app: "macOS asks",
                                         title: w.title ?? "", frame: w.frame)
                info.prompt = true
                return info
            }
            if w.windowLayer != 0, w.frame.width >= 160, w.frame.height >= 100, isOwnPanel(pid: app.processID, layer: w.windowLayer) {
                var info = MacWindowInfo(windowID: w.windowID, pid: app.processID, bundle: app.bundleIdentifier, app: app.applicationName,
                                         title: w.title ?? "", frame: w.frame)
                info.prompt = true
                return info
            }
            guard w.windowLayer == 0, w.frame.width >= 160, w.frame.height >= 100 else { return nil }
            return MacWindowInfo(windowID: w.windowID, pid: app.processID, bundle: app.bundleIdentifier, app: app.applicationName,
                                 title: w.title ?? "", frame: w.frame)
        }
        .sorted { ($0.app, $0.title) < ($1.app, $1.title) }
    }
}

/// One Mac window being captured: its newest picture, kept for the room to draw.
final class MacCapture: NSObject, SCStreamOutput, SCStreamDelegate {
    let info: MacWindowInfo
    private var stream: SCStream?
    private let samples = DispatchQueue(label: "spatiand.maccapture", qos: .userInteractive)
    private var watch: DispatchSourceTimer?
    private let lock = NSLock()
    private var newest: CVPixelBuffer?
    private var generation = 0
    /// How many pixels a point of the window is: the picture is captured at the display's density.
    private(set) var scale: CGFloat = 2
    /// Said, off the main thread, when the first picture and each change of size arrives.
    var onSize: ((CGSize) -> Void)?
    var onEnded: (() -> Void)?
    /// Every complete picture, off the main thread, with its time in microseconds.
    var onFrame: ((CVPixelBuffer, UInt64) -> Void)?
    private var config: SCStreamConfiguration?
    private var configuredSize = CGSize.zero
    private var lastResize = Date.distantPast
    private var lastSize = CGSize.zero
    private(set) var lastContent = CGRect.zero

    init(_ info: MacWindowInfo) { self.info = info }

    /// The display this is a picture of, when it is a screen's and not a window's.
    private var display: CGDirectDisplayID?
    var isScreen: Bool { info.display != nil }
    /// A screen's picture at the size it looks rather than in every pixel it is drawn with.
    var pointsOnly = false

    /// The most pictures a second this is captured at. Sixty for the room, which draws what it
    /// is given; this Mac as a host sets what the device's display and the owner's setting come
    /// to (`MacHost.rate`), before the capture starts or while it runs.
    private(set) var rate = 60
    func setRate(_ fps: Int) {
        let fps = min(max(fps, 1), 120)
        guard fps != rate else { return }
        rate = fps
        guard let config, let stream else { return }
        config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(fps))
        stream.updateConfiguration(config) { _ in }
    }

    /// Whether a screen's picture has the Mac's pointer in it. Taken out while the Mac's
    /// pointer trails the room's -- the hand moving, the head having moved the room's on --
    /// and put back once it is under it again: two pointers, one following the other, were
    /// seen catching up.
    func showCursor(_ on: Bool) {
        guard isScreen, let config, let stream, config.showsCursor != on else { return }
        config.showsCursor = on
        stream.updateConfiguration(config) { _ in }
    }

    /// A whole screen: everything on it but Spatiand's own windows, with the Mac's pointer in
    /// the picture, since in a screen that is the pointer.
    private func startScreen(_ wanted: CGDirectDisplayID) async throws {
        guard let id = MacScreens.resolve(wanted) else { throw CaptureError.gone }
        // One just made takes a moment to be something that can be captured.
        var found: SCDisplay?
        var all: SCShareableContent?
        for _ in 0..<20 {
            all = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
            found = all?.displays.first { $0.displayID == id }
            if found != nil { break }
            try await Task.sleep(nanoseconds: 200_000_000)
        }
        guard let found, let all else { throw CaptureError.gone }
        display = id
        let mine = all.applications.filter { $0.processID == ProcessInfo.processInfo.processIdentifier }
        let filter = SCContentFilter(display: found, excludingApplications: mine, exceptingWindows: [])
        let config = SCStreamConfiguration()
        let mode = CGDisplayCopyDisplayMode(id)
        let pixels = pointsOnly ? CGSize(width: found.width, height: found.height) : CGSize(width: mode?.pixelWidth ?? found.width, height: mode?.pixelHeight ?? found.height)
        scale = pixels.width / CGFloat(max(1, found.width))
        config.width = Int(pixels.width)
        config.height = Int(pixels.height)
        config.pixelFormat = kCVPixelFormatType_32BGRA
        config.showsCursor = true
        config.queueDepth = 3
        config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(rate))
        self.config = config
        configuredSize = CGDisplayBounds(id).size
        let s = SCStream(filter: filter, configuration: config, delegate: self)
        try s.addStreamOutput(self, type: .screen, sampleHandlerQueue: samples)
        try await s.startCapture()
        stream = s
        print("capture: the screen \(info.title), display \(id), \(Int(pixels.width))x\(Int(pixels.height))")
        // Looked at twice a second, as a window is: a screen given another size (in macOS's
        // Displays settings, or Spatiand's) is captured at that size, picture coming or not.
        let timer = DispatchSource.makeTimerSource(queue: samples)
        timer.schedule(deadline: .now() + 0.5, repeating: 0.5)
        timer.setEventHandler { [weak self] in self?.followResize() }
        timer.resume()
        watch = timer
    }

    func start() async throws {
        if let wanted = info.display { return try await startScreen(wanted) }
        let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: false)
        guard let window = content.windows.first(where: { $0.windowID == info.windowID }) else { throw CaptureError.gone }
        let screenScale = NSScreen.screens.first { $0.frame.intersects(window.frame) }?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2
        scale = screenScale
        let filter = SCContentFilter(desktopIndependentWindow: window)
        let config = SCStreamConfiguration()
        config.width = Int(window.frame.width * scale)
        config.height = Int(window.frame.height * scale)
        config.pixelFormat = kCVPixelFormatType_32BGRA
        config.showsCursor = false
        // Where a window has something beside it there are corners that are neither: left clear.
        config.backgroundColor = .clear
        config.queueDepth = 3
        config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(rate))
        self.config = config
        configuredSize = window.frame.size
        let s = SCStream(filter: filter, configuration: config, delegate: self)
        try s.addStreamOutput(self, type: .screen, sampleHandlerQueue: samples)
        try await s.startCapture()
        stream = s
        // **Looked at twice a second whether or not a picture comes.** The capture is made to
        // fit when the window changes size, or something hangs beside it, or stops hanging --
        // and that was done only as pictures arrived. A page that is still sends none: so a
        // tooltip that came and went left the capture the size of the window and the tooltip
        // together, for good, with the window squeezed into it and grey round it.
        let timer = DispatchSource.makeTimerSource(queue: samples)
        timer.schedule(deadline: .now() + 0.5, repeating: 0.5)
        timer.setEventHandler { [weak self] in
            guard let self else { return }
            // Whether what hung beside it still does is seen by looking, not by the time since
            // a picture last said so: a menu left open and still sends no pictures either.
            if self.extent != nil, self.together(with: self.windowFrame()) == nil {
                print("capture: \(self.info.app) is by itself again")
                self.extent = nil
                self.extentSize = .zero
            }
            self.followResize()
        }
        timer.resume()
        watch = timer
    }

    enum CaptureError: Error { case gone }

    func invalidate() {
        watch?.cancel()
        watch = nil
        let s = stream
        stream = nil
        Task { try? await s?.stopCapture() }
    }

    func current() -> (CVPixelBuffer, Int)? {
        lock.lock()
        defer { lock.unlock() }
        return newest.map { ($0, generation) }
    }

    // MARK: where it is now

    private var cachedFrame: (CGRect, Date)?

    /// The window's frame at this moment, in points: it can be moved while it is in the room.
    /// What the picture is of: the window, or -- while it has something beside it that is part
    /// of it, a menu dropped from a toolbar, a list hung under a field -- the window and that
    /// together. The capture is of both, so both are what the room shows and points into.
    func frame() -> CGRect {
        let window = windowFrame()
        guard let extent, extent.width >= window.width - 1, extent.height >= window.height - 1,
              extent.width > window.width + 1 || extent.height > window.height + 1 else { return window }
        return extent
    }
    private var extent: CGRect?
    /// Whether the picture is of the window and something beside it, with corners that are neither.
    var hasBeside: Bool { extent != nil }
    private var extentAt = Date.distantPast
    private var extentSize = CGSize.zero
    private var extentLooked = Date.distantPast

    /// The capture says how big the window and what is beside it are together, but not where:
    /// that is found among the application's other windows on screen.
    private func noteExtent(_ size: CGSize) {
        // A screen has nothing beside it.
        guard info.display == nil else { return }
        let window = windowFrame()
        guard size.width > window.width + 2 || size.height > window.height + 2 else {
            if extent != nil { print("capture: \(info.app) is by itself again") }
            extent = nil
            extentSize = .zero
            return
        }
        extentAt = Date()
        // Looked for again when the size changes, and now and then while it lasts.
        guard abs(size.width - extentSize.width) > 1 || abs(size.height - extentSize.height) > 1 || Date().timeIntervalSince(extentLooked) > 0.4 else { return }
        extentSize = size
        extentLooked = Date()
        // Only what is really there on the screen is believed. What the capture says of its
        // size is not, by itself: while it is being made to fit, that is a size in between,
        // and taken at its word it once made a window shorter than it was.
        guard let all = together(with: window) else {
            if extent != nil { print("capture: \(info.app) is by itself again") }
            extent = nil
            return
        }
        if all != extent { print("capture: \(info.app) has something beside it: \(Int(all.width))x\(Int(all.height)) together, the window \(Int(window.width))x\(Int(window.height))") }
        extent = all
    }

    /// The window and whatever else of its application's is on screen against it, as one
    /// rectangle; nil if there is nothing against it.
    private func together(with window: CGRect) -> CGRect? {
        var all = window
        var found = false
        let near = window.insetBy(dx: -8, dy: -8)
        for other in (CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]]) ?? [] {
            guard (other[kCGWindowOwnerPID as String] as? pid_t) == info.pid, (other[kCGWindowNumber as String] as? CGWindowID) != info.windowID,
                  let bounds = other[kCGWindowBounds as String] as? NSDictionary, let frame = CGRect(dictionaryRepresentation: bounds),
                  frame.intersects(near), frame.width < window.width * 1.5 else { continue }
            all = all.union(frame)
            found = true
        }
        return found ? all : nil
    }

    /// The window's own frame at this moment, in points.
    private func windowFrame() -> CGRect {
        if info.display != nil { return display.map { CGDisplayBounds($0) } ?? info.frame }
        if let (rect, at) = cachedFrame, Date().timeIntervalSince(at) < 0.1 { return rect }
        var rect = cachedFrame?.0 ?? info.frame
        // Asked for by its number through the list. (The call that takes an array of window
        // numbers wants them raw, not boxed, and handed boxed ones found nothing: the frame
        // stayed what it was when the window was first seen, so a window moved or resized was
        // clicked where it used to be and never captured at its new size.)
        if let list = CGWindowListCopyWindowInfo([.optionIncludingWindow], info.windowID) as? [[String: Any]],
           let bounds = list.first?[kCGWindowBounds as String] as? NSDictionary,
           let found = CGRect(dictionaryRepresentation: bounds) {
            rect = found
        }
        cachedFrame = (rect, Date())
        return rect
    }

    /// Where a point of the captured picture, in pixels from its top left, is on the Mac's screen.
    func screenPoint(x: Double, y: Double) -> CGPoint {
        let f = frame()
        // The window's part of the picture, which is what the room shows and counts pixels in.
        let part = lastContent.width > 0 ? lastContent.size : lastSize
        let (w, h) = part.width > 0 ? (part.width, part.height) : (f.width * scale, f.height * scale)
        return CGPoint(x: f.minX + CGFloat(x) / w * f.width, y: f.minY + CGFloat(y) / h * f.height)
    }

    /// How many of the Mac's points one of the picture's pixels is: a distance in the room's
    /// units, made the Mac's.
    func pointsPerPixel() -> Double {
        let f = frame()
        let part = lastContent.width > 0 ? lastContent.size : lastSize
        let h = part.height > 0 ? part.height : f.height * scale
        return h > 0 ? Double(f.height / h) : 1
    }

    /// The other way: where a point of the Mac's screen is in the picture, in its pixels.
    func pixel(at point: CGPoint) -> CGPoint {
        let f = frame()
        let part = lastContent.width > 0 ? lastContent.size : lastSize
        let (w, h) = part.width > 0 ? (part.width, part.height) : (f.width * scale, f.height * scale)
        return CGPoint(x: (point.x - f.minX) / max(1, f.width) * w, y: (point.y - f.minY) / max(1, f.height) * h)
    }

    // MARK: SCStreamOutput

    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen, CMSampleBufferIsValid(sample) else { return }
        // On every sample, the idle ones too: a window that is resized and then still sends no
        // new picture, and was left at its old size with a black band where it had shrunk.
        followResize()
        guard let pixels = CMSampleBufferGetImageBuffer(sample) else { return }
        // A frame the capture marks as complete carries a new picture; the others (idle, blank) do not.
        if let list = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[String: Any]],
           let raw = list.first?[SCStreamFrameInfo.status.rawValue] as? Int, let status = SCFrameStatus(rawValue: raw), status != .complete {
            return
        }
        // How big what is captured really is, in points: the picture's part that is content,
        // undone by how much the capture shrank it to fit. Bigger than the window means the
        // window has something beside it.
        if let list = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[String: Any]],
           let dict = list.first?[SCStreamFrameInfo.contentRect.rawValue], let rect = CGRect(dictionaryRepresentation: dict as! CFDictionary),
           let shrunk = (list.first?[SCStreamFrameInfo.contentScale.rawValue] as? NSNumber)?.doubleValue, shrunk > 0.01 {
            noteExtent(CGSize(width: rect.width / shrunk, height: rect.height / shrunk))
        }
        if let list = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[String: Any]],
           let dict = list.first?[SCStreamFrameInfo.contentRect.rawValue], let rect = CGRect(dictionaryRepresentation: dict as! CFDictionary) {
            let factor = (list.first?[SCStreamFrameInfo.scaleFactor.rawValue] as? NSNumber)?.doubleValue ?? 1
            let content = CGRect(x: rect.minX * factor, y: rect.minY * factor, width: rect.width * factor, height: rect.height * factor)
            let whole = CGSize(width: CVPixelBufferGetWidth(pixels), height: CVPixelBufferGetHeight(pixels))
            if content != lastContent || whole != lastSize {
                lastContent = content
                print("capture: \(info.app) picture \(Int(whole.width))x\(Int(whole.height)), of which the window is \(Int(content.width))x\(Int(content.height)) at \(Int(content.minX)),\(Int(content.minY)); the window is \(Int(frame().width))x\(Int(frame().height)) points")
            }
        }
        lock.lock()
        newest = pixels
        generation += 1
        lock.unlock()
        let seconds = CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(sample))
        onFrame?(pixels, UInt64(max(0, seconds) * 1_000_000))
        let size = CGSize(width: CVPixelBufferGetWidth(pixels), height: CVPixelBufferGetHeight(pixels))
        if size != lastSize {
            lastSize = size
            onSize?(size)
        }
    }

    /// A window that has been resized is captured at its new size, or it would be scaled to the old.
    private func followResize() {
        guard let stream, let config, Date().timeIntervalSince(lastResize) > 0.4 else { return }
        if let display {
            // A screen: as many pixels as its mode has now, which is not always its points.
            guard CGDisplayIsActive(display) != 0, let mode = CGDisplayCopyDisplayMode(display) else { return }
            let points = CGDisplayBounds(display).size
            let pixels = pointsOnly ? points : CGSize(width: mode.pixelWidth, height: mode.pixelHeight)
            guard Int(pixels.width) != config.width || Int(pixels.height) != config.height, pixels.width >= 320, pixels.height >= 200, points.width > 0 else { return }
            lastResize = Date()
            print("capture: the screen \(info.title) is now \(Int(pixels.width))x\(Int(pixels.height)) (it was \(config.width)x\(config.height)); its picture follows")
            configuredSize = points
            scale = pixels.width / points.width
            config.width = Int(pixels.width)
            config.height = Int(pixels.height)
            Task { try? await stream.updateConfiguration(config) }
            return
        }
        let now = frame().size
        guard abs(now.width - configuredSize.width) > 1 || abs(now.height - configuredSize.height) > 1, now.width >= 50, now.height >= 50 else { return }
        lastResize = Date()
        configuredSize = now
        config.width = Int(now.width * scale)
        config.height = Int(now.height * scale)
        Task { try? await stream.updateConfiguration(config) }
    }

    // MARK: SCStreamDelegate

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        DispatchQueue.main.async { [weak self] in self?.onEnded?() }
    }
}
