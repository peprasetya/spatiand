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
    var app: String
    var title: String
    /// In points, in the global space with its origin at the top left of the main display.
    let frame: CGRect
    /// Set when this is not a window but a whole screen, shown as one; see `MacScreens`.
    var display: CGDirectDisplayID? = nil
    /// macOS asking something -- a permission, a password, whether to open what was downloaded
    /// -- in a panel of a system agent's; see `MacWindows.isPrompt`.
    var prompt = false
    /// macOS's level of it: 0 for ordinary windows, more for a dialog or a tool panel
    /// (`MacWindowRule`).
    var layer = 0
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

    /// The part of a display a window can be used on, in the screen's own (top-left) points: below
    /// the menu bar and clear of the Dock, wherever the Dock is.
    static func usable(_ display: CGDirectDisplayID) -> CGRect {
        let bounds = CGDisplayBounds(display)
        guard let primary = NSScreen.screens.first,
              let screen = NSScreen.screens.first(where: { ($0.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value == display }) else { return bounds }
        let visible = screen.visibleFrame
        let part = CGRect(x: visible.minX, y: primary.frame.height - visible.maxY, width: visible.width, height: visible.height).intersection(bounds)
        return part.isNull || part.width < 200 || part.height < 200 ? bounds : part
    }

    /// **A window used from somewhere else is kept where the Mac's real pointer can use all of
    /// it**: wholly on one screen, below the menu bar and clear of the Dock, and no larger than
    /// that. Its picture and its keys come and go wherever it is, but a click or a scroll is the
    /// real pointer's, which cannot go past a screen's edge and under the Dock presses the Dock.
    /// The owner, 2026-12-08: a window resized in the room reached past the virtual screen with
    /// its text field in the part outside, which "can't be click and not interactive, until i open
    /// the virtual screen move" it; and "should not pass the app bar at the bottom ... and also then
    /// there is maximum resize of the mac app".
    ///
    /// `wanted` is a size asked for (a drag by the window's corner): given as near as fits. The
    /// window is slid as little as will do; one that will not be made small enough keeps its top
    /// left on the screen. `besides` is the glasses' display, which is no place for a window. One
    /// that fills its screen by its own choice (full screen) is left alone. Whether anything was done.
    private static let leftLock = NSLock()
    private static var leftAsItIs: [CGWindowID: CGRect] = [:]

    @discardableResult
    static func keepWithinReach(_ info: MacWindowInfo, wanted: CGSize? = nil, besides glasses: CGDirectDisplayID? = nil) -> Bool {
        guard info.display == nil, let frame = bounds(info.windowID), frame.width > 0, frame.height > 0 else {
            if let wanted { return resize(info, toPoints: wanted) }
            return false
        }
        var count: UInt32 = 0
        var ids = [CGDirectDisplayID](repeating: 0, count: 16)
        guard CGGetActiveDisplayList(16, &ids, &count) == .success else { return false }
        let displays = ids.prefix(Int(count)).filter { $0 != glasses }
        func shown(_ display: CGDirectDisplayID) -> CGFloat {
            let part = CGDisplayBounds(display).intersection(frame)
            return part.isNull ? 0 : part.width * part.height
        }
        // The screen most of it is on; on none, the main one (or what there is besides the glasses).
        guard let display = displays.max(by: { shown($0) < shown($1) }).flatMap({ shown($0) > 0 ? $0 : nil })
                ?? (displays.contains(CGMainDisplayID()) ? CGMainDisplayID() : displays.first) else { return false }
        let room = usable(display)
        func placed(_ size: CGSize) -> CGRect {
            let size = CGSize(width: min(size.width, room.width), height: min(size.height, room.height))
            return CGRect(x: min(max(frame.minX, room.minX), room.maxX - size.width), y: min(max(frame.minY, room.minY), room.maxY - size.height),
                          width: size.width, height: size.height)
        }
        // One that would not be moved or made smaller is not asked again until it is somewhere else.
        leftLock.lock()
        let left = leftAsItIs[info.windowID]
        leftLock.unlock()
        if wanted == nil, left == frame { return false }
        let to = placed(wanted ?? frame.size)
        let moves = abs(to.minX - frame.minX) > 2 || abs(to.minY - frame.minY) > 2
        let sizes = abs(to.width - frame.width) > 2 || abs(to.height - frame.height) > 2
        guard moves || sizes, let window = axWindow(info) else { return false }
        var full: CFTypeRef?
        if AXUIElementCopyAttributeValue(window, "AXFullScreen" as CFString, &full) == .success, (full as? Bool) == true { return false }
        func put(_ point: CGPoint) -> Bool {
            var point = point
            guard let value = AXValueCreate(.cgPoint, &point) else { return false }
            return AXUIElementSetAttributeValue(window, kAXPositionAttribute as CFString, value) == .success
        }
        var done = false
        // Moved before it is made larger, so that there is room for the size where it then is.
        if moves { done = put(to.origin) || done }
        if sizes {
            var size = to.size
            if let value = AXValueCreate(.cgSize, &size) { done = AXUIElementSetAttributeValue(window, kAXSizeAttribute as CFString, value) == .success || done }
            // A window has limits of its own: placed again by the size it took.
            var v: CFTypeRef?
            var took = CGSize.zero
            if AXUIElementCopyAttributeValue(window, kAXSizeAttribute as CFString, &v) == .success, let v, CFGetTypeID(v) == AXValueGetTypeID(),
               AXValueGetValue(v as! AXValue, .cgSize, &took), abs(took.width - to.width) > 2 || abs(took.height - to.height) > 2 {
                let again = placed(took)
                if abs(again.minX - to.minX) > 2 || abs(again.minY - to.minY) > 2 { done = put(again.origin) || done }
            }
        }
        leftLock.lock()
        if leftAsItIs.count > 200 { leftAsItIs.removeAll() }
        leftAsItIs[info.windowID] = bounds(info.windowID)
        leftLock.unlock()
        let asked = wanted.map { " (asked to be \(Int($0.width))x\(Int($0.height)))" } ?? ""
        print("windows: \(info.app) (\(info.windowID)) was \(Int(frame.width))x\(Int(frame.height)) at \(Int(frame.minX)),\(Int(frame.minY))\(asked), past where the pointer can use it on its screen (\(Int(room.width))x\(Int(room.height)) at \(Int(room.minX)),\(Int(room.minY))): now \(Int(to.width))x\(Int(to.height)) at \(Int(to.minX)),\(Int(to.minY))\(done ? "" : " -- refused")")
        return done
    }

    /// The number of the window an accessibility element is.
    static func number(of window: AXUIElement) -> CGWindowID? {
        var id: CGWindowID = 0
        return _AXUIElementGetWindow(window, &id) == .success && id != 0 ? id : nil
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
        let element = AXUIElementCreateApplication(app.processIdentifier)
        AXUIElementSetMessagingTimeout(element, 0.5)
        guard AXUIElementCopyAttributeValue(element, kAXFocusedWindowAttribute as CFString, &value) == .success,
              let window = value, CFGetTypeID(window) == AXUIElementGetTypeID() else { return nil }
        var id: CGWindowID = 0
        return _AXUIElementGetWindow(window as! AXUIElement, &id) == .success && id != 0 ? id : nil
    }

    static func isOrdinary(_ info: MacWindowInfo) -> Bool { ordinary(info) ?? false }

    /// As `isOrdinary`, but nil when it cannot be told yet: a window just opened is on the
    /// screen's list a moment before its application lists it, or names what kind it is. A
    /// sign-in window opened by a page was asked about in that moment, taken for a menu, and
    /// never looked at again -- the login waited in a window nobody could see.
    ///
    /// **A dialog is known by its level** (`MacWindowRule.Place.dialog`), and nothing is asked: a
    /// list or a tooltip is never put there, and one whose program does not answer -- it waits for
    /// that dialog's -- is a dialog all the same. Above the ordinary windows a panel that floats is
    /// a window too, which at their own level it is not (a bubble beside one says it is that).
    static func ordinary(_ info: MacWindowInfo) -> Bool? {
        if info.layer == MacWindowRule.modalPanel { return true }
        guard let window = axWindow(info) else { return nil }
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(window, kAXSubroleAttribute as CFString, &value) == .success, let subrole = value as? String else { return nil }
        if subrole == (kAXUnknownSubrole as String) { return nil }
        if subrole == (kAXStandardWindowSubrole as String) || subrole == (kAXDialogSubrole as String) { return true }
        return info.layer > 0 && [kAXFloatingWindowSubrole, kAXSystemFloatingWindowSubrole, kAXSystemDialogSubrole].contains { $0 as String == subrole }
    }

    // MARK: what is on the screen, whatever it is

    /// A window as the window server lists it.
    struct OnScreen {
        let id: CGWindowID
        let pid: pid_t
        let layer: Int
        let alpha: Double
        let frame: CGRect
    }

    /// Everything on the screen, front to back; without the curtain over this Mac's screens (`Curtain`),
    /// which is nothing of anybody's.
    static func onScreen(withCurtain: Bool = false) -> [OnScreen] {
        let curtain: Set<CGWindowID> = withCurtain ? [] : Curtain.numbers
        return ((CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]]) ?? []).compactMap { w in
            guard let id = w[kCGWindowNumber as String] as? CGWindowID, !curtain.contains(id), let pid = w[kCGWindowOwnerPID as String] as? pid_t,
                  let bounds = w[kCGWindowBounds as String] as? NSDictionary, let frame = CGRect(dictionaryRepresentation: bounds) else { return nil }
            return OnScreen(id: id, pid: pid, layer: w[kCGWindowLayer as String] as? Int ?? 0, alpha: w[kCGWindowAlpha as String] as? Double ?? 1, frame: frame)
        }
    }

    /// The display a rectangle is wholly on.
    static func display(holding frame: CGRect) -> CGDirectDisplayID? {
        var ids = [CGDirectDisplayID](repeating: 0, count: 16)
        var count: UInt32 = 0
        guard CGGetActiveDisplayList(16, &ids, &count) == .success else { return nil }
        return ids.prefix(Int(count)).first { CGDisplayBounds($0).contains(frame) }
    }

    /// Whether a rectangle is a whole display, or more.
    static func coversScreen(_ frame: CGRect) -> Bool {
        var ids = [CGDirectDisplayID](repeating: 0, count: 16)
        var count: UInt32 = 0
        guard CGGetActiveDisplayList(16, &ids, &count) == .success else { return false }
        return ids.prefix(Int(count)).contains { frame.insetBy(dx: -1, dy: -1).contains(CGDisplayBounds($0)) }
    }

    /// Whether a process is part of the system's text input: an input method, wherever macOS looks
    /// for them (the "Input Methods" folders: dictation, the accents of a key held down, the emoji
    /// palette and every language's candidates are in the system's), or the system's own text-input
    /// panels (TextInputUI's cursor accessories, TextInputSwitcher). By where its program is.
    static func isTextInput(_ pid: pid_t) -> Bool {
        var path = [CChar](repeating: 0, count: 4096)
        guard proc_pidpath(pid, &path, UInt32(path.count)) > 0 else { return false }
        let program = String(cString: path)
        return program.contains("/Input Methods/") || (program.hasPrefix("/System/Library/") && program.contains("/TextInput"))
    }

    /// **Which of these windows are children of the window `id`**, or their children: what a capture
    /// of it is of besides itself. The window server knows (AppKit's `addChildWindow`, a sheet, a
    /// popover) and says it in no header (`SLSWindowIteratorGetParentID`, which window managers read
    /// it by). Nil where it does not, and what hangs is then told as before it was asked.
    ///
    /// `apart`: windows whose own children are theirs and not this one's -- a dialog that is a
    /// window of its own, with what it drops.
    static func children(of id: CGWindowID, among all: [OnScreen], apart: Set<CGWindowID> = []) -> Set<CGWindowID>? {
        guard let server = WindowServer.shared else { return nil }
        let parents = server.parents(all.map(\.id))
        return Set(all.map(\.id).filter { child in
            var at = child
            for _ in 0..<8 {
                guard let up = parents[at], up != 0, up != at else { return false }
                if up == id { return true }
                if apart.contains(up) { return false }
                at = up
            }
            return false
        })
    }

    /// The window this one is a child of, if it is one.
    static func parent(of id: CGWindowID) -> CGWindowID? { WindowServer.shared?.parents([id])[id] }

    private final class WindowServer {
        static let shared: WindowServer? = {
            let made = WindowServer()
            if made == nil { print("capture: the window server does not say which windows are a window's children") }
            return made
        }()
        private let connection: Int32
        private let ask: @convention(c) (Int32, CFArray, Int32) -> Unmanaged<CFTypeRef>?
        private let list: @convention(c) (CFTypeRef) -> Unmanaged<CFTypeRef>?
        private let next: @convention(c) (CFTypeRef) -> Bool
        private let number: @convention(c) (CFTypeRef) -> UInt32
        private let parent: @convention(c) (CFTypeRef) -> UInt32

        private init?() {
            func find<T>(_ name: String, _ type: T.Type) -> T? {
                dlsym(UnsafeMutableRawPointer(bitPattern: -2), name).map { unsafeBitCast($0, to: type) }
            }
            guard let main = find("SLSMainConnectionID", (@convention(c) () -> Int32).self),
                  let ask = find("SLSWindowQueryWindows", (@convention(c) (Int32, CFArray, Int32) -> Unmanaged<CFTypeRef>?).self),
                  let list = find("SLSWindowQueryResultCopyWindows", (@convention(c) (CFTypeRef) -> Unmanaged<CFTypeRef>?).self),
                  let next = find("SLSWindowIteratorAdvance", (@convention(c) (CFTypeRef) -> Bool).self),
                  let number = find("SLSWindowIteratorGetWindowID", (@convention(c) (CFTypeRef) -> UInt32).self),
                  let parent = find("SLSWindowIteratorGetParentID", (@convention(c) (CFTypeRef) -> UInt32).self) else { return nil }
            (connection, self.ask, self.list, self.next, self.number, self.parent) = (main(), ask, list, next, number, parent)
        }

        /// The parent of each that has one.
        func parents(_ ids: [CGWindowID]) -> [CGWindowID: CGWindowID] {
            guard !ids.isEmpty, let result = ask(connection, ids.map { NSNumber(value: $0) } as CFArray, Int32(ids.count))?.takeRetainedValue(),
                  let each = list(result)?.takeRetainedValue() else { return [:] }
            var out: [CGWindowID: CGWindowID] = [:]
            while next(each) {
                let up = parent(each)
                if up != 0 { out[number(each)] = up }
            }
            return out
        }
    }

    /// The windows that are windows in the room or in a device's session now, each told by whoever
    /// shows it, and those above the ordinary level that Accessibility said are no windows.
    private static let shownLock = NSLock()
    private static var shownBy: [String: Set<CGWindowID>] = [:]
    private static var noWindows: Set<CGWindowID> = []
    static func setShown(_ ids: Set<CGWindowID>, by who: String) {
        shownLock.lock(); defer { shownLock.unlock() }
        shownBy[who] = ids
    }
    static func isNoWindow(_ info: MacWindowInfo) {
        guard info.layer > 0 else { return }
        shownLock.lock(); defer { shownLock.unlock() }
        if noWindows.count > 500 { noWindows.removeAll() }
        noWindows.insert(info.windowID)
    }
    static var shown: Set<CGWindowID> {
        shownLock.lock(); defer { shownLock.unlock() }
        return shownBy.values.reduce(into: []) { $0.formUnion($1) }
    }

    /// What of `all` hangs by the window `id` of the program `pid`: see `MacWindowRule`.
    static func hung(by id: CGWindowID, of pid: pid_t, among all: [OnScreen]) -> [OnScreen] {
        shownLock.lock()
        let shown = shownBy.values.reduce(into: Set([id])) { $0.formUnion($1) }, told = noWindows
        shownLock.unlock()
        let its = all.filter { $0.pid == pid && shown.contains($0.id) }.map { MacWindowRule.Shown(id: $0.id, frame: $0.frame) }
        var keys: CGWindowID??
        return all.filter { w in
            guard w.layer > 0, !shown.contains(w.id) else { return false }
            let text = w.pid != pid && isTextInput(w.pid)
            guard w.pid == pid || text else { return false }
            switch MacWindowRule.place(.init(layer: w.layer, size: w.frame.size, alpha: w.alpha, textInput: text, coversScreen: coversScreen(w.frame))) {
            case .hung: break
            // One that floats and is no window, against the window: a list some toolkits put there.
            case .window where told.contains(w.id):
                if !text, !(its.first { $0.id == id }?.frame.insetBy(dx: -8, dy: -8).intersects(w.frame) ?? false) { return false }
            default: return false
            }
            guard text else { return MacWindowRule.hangsBy(w.frame, among: its) == id }
            if keys == nil { keys = .some(frontWindow()) }
            return keys! == id
        }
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

    /// **A tab is not a window.** Each tab of a window is a window of its own to the Mac, of which
    /// only the one chosen is on the screen: so a new tab, or another tab chosen, is a window
    /// appearing exactly where one of the same application's has just gone from the screen. That is
    /// the same window, showing something else -- not a second one beside it. For the room
    /// (`RoomWindows`) and for what a device is shown (`MacHost`) alike.
    ///
    /// Whether `found`, which is `at` this place, is that of `was`; `stillThere` is whether `was` is on
    /// the screen yet, asked last.
    static func isTab(_ found: MacWindowInfo, at place: CGRect, of was: MacWindowInfo, stillThere: @autoclosure () -> Bool) -> Bool {
        was.windowID != found.windowID && was.pid == found.pid && was.display == nil
            && MacWindowRule.samePlace(bounds(was.windowID) ?? was.frame, place) && !stillThere()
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
                             frame: CGRect(origin: to, size: info.frame.size), display: info.display, prompt: info.prompt, layer: info.layer)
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
    ///
    /// **The screen saver's level among them** (1000), and nothing above it: macOS 27 puts its
    /// sign-in question there (LocalAuthentication's `coreautha`, seen 2026-12-29), and SecurityAgent
    /// its alerts. What SecurityAgent puts higher (2005) is for a Mac that is locked or signed out.
    static func isPrompt(bundle: String, layer: Int) -> Bool {
        layer > 0 && layer <= MacWindowRule.screenSaver && promptAgents.contains(bundle)
    }

    /// Whether a window is a panel the Mac itself put up for one of Spatiand's own applications:
    /// the Mac's print panel, which SpatiMesh opens for "Print using system dialog" (a printer's
    /// own options -- an accounting code, trays, finishing -- are in that panel and nowhere
    /// else). Such an application's windows are Wayland's and in the room already; this one is
    /// the Mac's, above the ordinary windows where nothing looked for it, so a buddy who asked
    /// to print saw nothing happen. Known by where the program is, inside this application; and
    /// below the level of menus, so that the panel's own pop-up lists are not taken for panels.
    static func isOwnPanel(pid: pid_t, layer: Int) -> Bool {
        guard layer > 0, layer < 20,
              let program = NSRunningApplication(processIdentifier: pid)?.executableURL?.resolvingSymlinksInPath().path else { return false }
        let helpers = Bundle.main.bundleURL.resolvingSymlinksInPath().appendingPathComponent("Contents/Helpers").path
        return program.hasPrefix(helpers + "/")
    }

    /// The windows worth offering: on screen and not Spatiand's own, and windows by
    /// `MacWindowRule`'s word -- ordinary ones, dialogs and tool panels, and macOS's questions,
    /// with the panels macOS puts up for Spatiand's own applications.
    static func list() async -> [MacWindowInfo] { await listed().windows }

    /// A question of macOS's that is on the Mac's screen and that no capture is given: see `listed`.
    struct Unpictured: Equatable {
        var id: CGWindowID
        var bundle: String
        var layer: Int
        var size: CGSize
    }

    /// What the room says of such a question, as a notification is said: whose it is, then what
    /// to do. Its own words are not known -- it is in no picture, and is not read.
    static func words(for unpictured: Unpictured) -> String {
        switch unpictured.bundle {
        case "com.apple.LocalAuthentication.UIAgent", "com.apple.SecurityAgent":
            return "macOS asks for Touch ID or your password\nIt keeps that question out of the room: answer it at the Mac"
        default:
            return "macOS asks something\nIt keeps that question out of the room: answer it at the Mac"
        }
    }

    /// `list`, and with it **macOS's questions that are on the screen and in no capture**.
    ///
    /// The owner, 2026-12-29, of a sign-in that an application asked for while he was in the
    /// glasses: "ask for mac touch id and the window never show in room, so I never know it
    /// needed". The panel was there -- LocalAuthentication's, 260x221 at the screen saver's level,
    /// which `MacWindowRule` takes -- and the room's log had no word of it, nor did the Mac's whole
    /// screen shown in the room have it in its picture: ScreenCaptureKit had not given it. So
    /// CoreGraphics' own list of what is on the screen, which names it, is read beside
    /// ScreenCaptureKit's. A question in the first and not judged from the second is either given
    /// without its program, and is then shown as any question is; or not given at all, and then it
    /// can only be told of in words (`Unpictured`). Which of the two is said in the room's log.
    static func listed() async -> (windows: [MacWindowInfo], unpictured: [Unpictured]) {
        guard let given = await listing() else { return ([], []) }
        return (given.windows, given.unpictured)
    }

    /// The same, nil where macOS gave no list, which is not a list of nothing; and `left`: what the
    /// window server has on the screen and this list was given nothing of -- a window of an
    /// application's among them has not closed because one list came back short.
    ///
    /// `own`: the one window of Spatiand's own that is listed, for a device that uses this Mac.
    static func listing(own: CGWindowID? = nil) async -> (windows: [MacWindowInfo], unpictured: [Unpictured], left: Set<CGWindowID>)? {
        guard let content = try? await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true) else { return nil }
        let mine = ProcessInfo.processInfo.processIdentifier
        // A test that closes and kills what it is shown is shown only its own application.
        let only = ProcessInfo.processInfo.environment["SPATIAND_TEST_ONLY_BUNDLE"]
        let there = onScreen()
        let alpha = Dictionary(there.map { ($0.id, $0.alpha) }, uniquingKeysWith: { first, _ in first })
        var judged: Set<CGWindowID> = []
        var windows: [MacWindowInfo] = content.windows.compactMap { w in
            guard let app = w.owningApplication, app.processID != mine || w.windowID == own, !app.applicationName.isEmpty, w.isOnScreen else { return nil }
            judged.insert(w.windowID)
            if let only, app.bundleIdentifier != only { return nil }
            var info = MacWindowInfo(windowID: w.windowID, pid: app.processID, bundle: app.bundleIdentifier, app: app.applicationName,
                                     title: w.title ?? "", frame: w.frame, layer: w.windowLayer)
            let asker = isPrompt(bundle: app.bundleIdentifier, layer: w.windowLayer)
            let raised = w.windowLayer > 0
            switch MacWindowRule.place(.init(layer: w.windowLayer, size: w.frame.size, alpha: raised ? alpha[w.windowID] ?? 1 : 1, asker: asker,
                                             own: raised && isOwnPanel(pid: app.processID, layer: w.windowLayer),
                                             textInput: raised && isTextInput(app.processID), coversScreen: raised && coversScreen(w.frame))) {
            case .window, .dialog: return info
            case .asks:
                info.prompt = true
                if asker { info.app = "macOS asks" }
                return info
            case .hung, .no: return nil
            }
        }
        var unpictured: [Unpictured] = []
        if only == nil {
            let given = Dictionary(content.windows.map { ($0.windowID, $0) }, uniquingKeysWith: { first, _ in first })
            var bundles: [pid_t: String] = [:]
            // (Only what is above the ordinary windows and no higher than a question is put: the
            // menu bar's extras are among them, a dozen or two, and each program is asked for once.)
            for w in there where w.layer > 0 && w.layer <= MacWindowRule.screenSaver && w.pid != mine && w.alpha >= 0.01 && !judged.contains(w.id) {
                if bundles[w.pid] == nil { bundles[w.pid] = NSRunningApplication(processIdentifier: w.pid)?.bundleIdentifier ?? "" }
                let bundle = bundles[w.pid] ?? ""
                guard isPrompt(bundle: bundle, layer: w.layer),
                      case .asks = MacWindowRule.place(.init(layer: w.layer, size: w.frame.size, alpha: w.alpha, asker: true, own: false,
                                                             textInput: false, coversScreen: coversScreen(w.frame))) else { continue }
                if let window = given[w.id] {
                    var info = MacWindowInfo(windowID: w.id, pid: w.pid, bundle: bundle, app: "macOS asks", title: window.title ?? "", frame: window.frame, layer: w.layer)
                    info.prompt = true
                    windows.append(info)
                } else {
                    unpictured.append(Unpictured(id: w.id, bundle: bundle, layer: w.layer, size: w.frame.size))
                }
            }
        }
        let left = Set(there.map(\.id)).subtracting(content.windows.map(\.windowID))
        return (windows.sorted { ($0.app, $0.title) < ($1.app, $1.title) }, unpictured, left)
    }
}

/// **Which part of a window's picture is the window.** The capture of a window is of the window
/// and whatever its application hangs beside it together (`MacCapture.frame`), which is how a
/// menu past its edge is seen and pressed at all; shown as one window, the window in the room
/// changed size and place each time something came and went (the owner, 2026-12-15: "it's give
/// a pop-up view on mouse hovering on some topic, and the windows become [weird]"). The capture
/// stays as it is; this says, of each picture, what it is a picture of, and the room keeps the
/// window what it is and shows the rest past its edge (`spatiand_stream::HostMessage::Part`
/// for a session, `sp_window_picture_part` for this Mac's own room: the same numbers).
struct CapturePart: Equatable {
    /// The part of the picture that is picture, in its pixels.
    var source: CGRect
    /// The size that part is shown at, in the window's own pixels: the source's, unless the
    /// capture squeezed what it shows into a picture too small for it (as it does until it has
    /// been made to fit).
    var across: CGSize
    /// The window within `across`.
    var inside: CGRect
    /// Each thing that hangs beside it, within `across`.
    var beside: [CGRect]

    /// The whole picture is the window: all that is known of it.
    static func whole(_ picture: CGSize) -> CapturePart {
        CapturePart(source: CGRect(origin: .zero, size: picture), across: picture, inside: CGRect(origin: .zero, size: picture), beside: [])
    }

    /// What a picture is of. `picture` is its size in pixels and `content` the part of it the
    /// capture drew into; `captured` is how big what it drew is on the screen, in points;
    /// `scale` is how many pixels a point is when nothing is squeezed. `window` is the window on
    /// the screen, and `all`, with `others`, the window and what hangs beside it as found there
    /// (nil with nothing found).
    ///
    /// **Only what agrees is said.** The capture says how big what it drew is and not where;
    /// the screen says where things are. A picture as big as the window is the window; one as
    /// big as the window and what was found beside it is those; any other -- something not
    /// found, a size in between while the capture is being made to fit -- is said to be the
    /// window, whole, which is what every picture was taken for before.
    static func of(picture: CGSize, content: CGRect, captured: CGSize, scale: CGFloat, window: CGRect, all: CGRect?, others: [CGRect]) -> CapturePart {
        let whole = CapturePart.whole(picture)
        guard content.width >= 1, content.height >= 1, captured.width >= 1, captured.height >= 1, window.width >= 1, window.height >= 1,
              content.minX >= 0, content.minY >= 0, content.maxX <= picture.width + 0.5, content.maxY <= picture.height + 0.5 else { return whole }
        let agrees = { (r: CGRect) in abs(r.width - captured.width) <= 2 && abs(r.height - captured.height) <= 2 }
        let source = CGRect(x: content.minX.rounded(), y: content.minY.rounded(), width: content.width.rounded(), height: content.height.rounded())
        let together: CGRect
        let beside: [CGRect]
        if let all, agrees(all), all.contains(window) {
            together = all
            beside = others
        } else if agrees(window) {
            together = window
            beside = []
        } else {
            return whole
        }
        // Shown at the size it is: the picture's own pixels, or -- squeezed -- the pixels it
        // will have once the capture fits it.
        let squeezed = content.width < together.width * scale * 0.98 || content.height < together.height * scale * 0.98
        let across = squeezed ? CGSize(width: floor(together.width * scale), height: floor(together.height * scale)) : source.size
        let (kx, ky) = (across.width / together.width, across.height / together.height)
        let placed = { (r: CGRect) -> CGRect in
            let cut = r.intersection(together)
            guard !cut.isNull, cut.width >= 1, cut.height >= 1 else { return .zero }
            let (left, top) = (((cut.minX - together.minX) * kx).rounded(), ((cut.minY - together.minY) * ky).rounded())
            let (right, bottom) = (min(across.width, ((cut.maxX - together.minX) * kx).rounded()), min(across.height, ((cut.maxY - together.minY) * ky).rounded()))
            return CGRect(x: left, y: top, width: right - left, height: bottom - top)
        }
        let inside = together == window ? CGRect(origin: .zero, size: across) : placed(window)
        guard inside.width >= 1, inside.height >= 1 else { return whole }
        return CapturePart(source: source, across: across, inside: inside, beside: beside.map(placed).filter { $0.width >= 1 && $0.height >= 1 })
    }
}

/// One Mac window being captured: its newest picture, kept for the room to draw.
final class MacCapture: NSObject, SCStreamOutput, SCStreamDelegate {
    let info: MacWindowInfo
    private var stream: SCStream?
    private let samples = DispatchQueue(label: "spatiand.maccapture", qos: .userInteractive)
    /// The look at the window every half second, kept only for an application that does not say
    /// when its windows move (`WindowEvents.hearsFrames`).
    private var watch: DispatchSourceTimer?
    /// What stops hearing of the window's or the screen's changes: run at `invalidate`.
    private var unhear: [() -> Void] = []
    /// **Invalidated, maybe before `start` is done.** Starting awaits ScreenCaptureKit for
    /// hundreds of milliseconds; a window put away or closed meanwhile was invalidated with no
    /// stream or look yet to stop, and the start then made both on an object nobody held: a
    /// capture and a look twice a second for ever, its pictures still sent for a window not on
    /// show. `stream` and `watch` are taken under `life`, and not at all once this is set.
    private var ended = false
    private let life = NSLock()
    private let lock = NSLock()
    private var newest: CVPixelBuffer?
    private var generation = 0
    /// How many pixels a point of the window is: the picture is captured at the display's density.
    private(set) var scale: CGFloat = 2
    /// Said, off the main thread, when the first picture and each change of size arrives.
    var onSize: ((CGSize) -> Void)?
    var onEnded: (() -> Void)?
    /// What macOS said as it ended the capture, where it did: there before `onEnded` is said.
    private(set) var endedWith: Error?
    /// The window is somewhere else, or another size, and has stopped changing; and once when the
    /// capture has begun. From the look this capture takes at its window anyway: nothing more is
    /// asked of the Mac for it. Not for a screen.
    var onSettled: (() -> Void)?
    private var settledAt: CGRect?
    private var settling = false
    /// Every complete picture, off the main thread, with its time in microseconds.
    var onFrame: ((CVPixelBuffer, UInt64) -> Void)?
    private var config: SCStreamConfiguration?
    private var configuredSize = CGSize.zero
    private var lastResize = Date.distantPast
    private var lastSize = CGSize.zero
    private(set) var lastContent = CGRect.zero
    /// Which part of the newest picture is the window (`CapturePart`); nil for a screen, which
    /// has nothing beside it, and before the first picture. Set on `samples` before `onFrame`
    /// is said, which is where it is read.
    private(set) var part: CapturePart?
    /// What the capture said of the newest picture: its size, the part it drew into, and how big
    /// what it drew is on the screen. Kept to say the part again when what hangs beside the
    /// window has changed and no new picture has come (`besideLook`).
    private var lastShot: (picture: CGSize, content: CGRect, captured: CGSize)?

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
        if isEnded { return }
        display = id
        // (The curtain over this Mac's screens among them, while a device uses it: `Curtain`.)
        let mine = all.applications.filter { $0.processID == ProcessInfo.processInfo.processIdentifier }
        if mine.isEmpty, !Curtain.numbers.isEmpty { print("capture: macOS does not list this program; the curtain may be in the screen's picture") }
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
        guard adopt(s) else { try? await s.stopCapture(); return }
        print("capture: the screen \(info.title), display \(id), \(Int(pixels.width))x\(Int(pixels.height))")
        // **A screen given another size** (in macOS's Displays settings, or Spatiand's) is
        // captured at that size, picture coming or not: when CoreGraphics says its mode changed,
        // and again a moment later, past `followResize`'s own pause between two.
        DispatchQueue.main.async { [weak self] in
            let token = DisplayEvents.subscribe { [weak self] changed, _ in
                guard changed == id || changed == 0, let self else { return }
                self.samples.async { self.followResize() }
                self.samples.asyncAfter(deadline: .now() + 0.5) { [weak self] in self?.followResize() }
            }
            guard let self else { DisplayEvents.cancel(token); return }
            self.adopt { DisplayEvents.cancel(token) }
        }
    }

    func start() async throws {
        if let wanted = info.display { return try await startScreen(wanted) }
        let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: false)
        if isEnded { return }
        guard let window = content.windows.first(where: { $0.windowID == info.windowID }) else { throw CaptureError.gone }
        let screenScale = NSScreen.screens.first { $0.frame.intersects(window.frame) }?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2
        scale = screenScale
        let filter = SCContentFilter(desktopIndependentWindow: window)
        let alone = MacWindows.parent(of: info.windowID) != nil
        let config = windowConfig(window.frame.size, family: !alone)
        // By itself from the first picture on, where it is one of several that belong together.
        if alone { samples.sync { gathered = Gathered(ids: [], frames: [], window: window.frame, all: window.frame, hung: false) } }
        self.config = config
        configuredSize = window.frame.size
        let s = SCStream(filter: filter, configuration: config, delegate: self)
        try s.addStreamOutput(self, type: .screen, sampleHandlerQueue: samples)
        try await s.startCapture()
        guard adopt(s) else { try? await s.stopCapture(); return }
        // **Looked at whether or not a picture comes.** The capture is made to fit when the
        // window changes size, or something hangs beside it, or stops hanging -- and that was
        // done only as pictures arrived. A page that is still sends none: so a tooltip that came
        // and went left the capture the size of the window and the tooltip together, for good,
        // with the window squeezed into it and grey round it.
        //
        // **When the Mac says so** (`WindowEvents`): the window moved or changed size; a window
        // or a menu of its application's came or went. Not twice a second for as long as it is
        // shown, as it was, unless its application does not say (then as before, and said once).
        let windowID = info.windowID, pid = info.pid
        let events = WindowEvents.shared
        let frames = events.onFrames { [weak self] ids in
            guard ids.contains(windowID), let self else { return }
            self.samples.async { self.windowChanged() }
        }
        let windows = events.onWindows { [weak self] pids in
            guard pids.contains(pid) || pids.contains(WindowEvents.everyone) || pids.contains(where: MacWindows.isTextInput), let self else { return }
            self.samples.async { self.besideLook() }
        }
        adopt { events.cancel(frames); events.cancel(windows) }
        if events.hearsFrames(of: pid) {
            // Once when the capture has begun: `onSettled`.
            samples.async { [weak self] in self?.windowChanged() }
            return
        }
        Self.lookedAt(info.app)
        let timer = DispatchSource.makeTimerSource(queue: samples)
        timer.schedule(deadline: .now() + 0.5, repeating: 0.5)
        timer.setEventHandler { [weak self] in
            guard let self else { return }
            // Whether what hung beside it still does is seen by looking, not by the time since
            // a picture last said so: a menu left open and still sends no pictures either.
            if !self.lookForHung() { _ = self.besideStill() }
            self.followResize()
            // The same look says when the window has been moved or sized, and has stopped.
            let now = self.windowFrame()
            if now != self.settledAt {
                self.settledAt = now
                self.settling = true
            } else if self.settling {
                self.settling = false
                self.onSettled?()
            }
        }
        timer.resume()
        adopt(timer)
    }

    private static var lookedAtSaid: Set<String> = []
    private static let saidLock = NSLock()
    /// Said once for each application whose windows are looked at, not heard.
    private static func lookedAt(_ app: String) {
        saidLock.lock(); defer { saidLock.unlock() }
        if lookedAtSaid.insert(app).inserted { print("capture: \(app) does not say when its windows move; its window in the room is looked at twice a second while shown") }
    }

    /// The window moved or changed size, or the capture has just begun; on `samples`. Its
    /// picture follows its size, what hangs beside it is looked at, and once nothing more has
    /// been said for half a second it has settled (`onSettled`).
    private var settleCount = 0
    private func windowChanged() {
        cachedFrame = nil
        followResize()
        besideLook()
        settleCount += 1
        let count = settleCount
        samples.asyncAfter(deadline: .now() + 0.5) { [weak self] in
            guard let self, self.settleCount == count, !self.isEnded else { return }
            // (Past `followResize`'s pause between two: the last size of a drag is followed.)
            self.cachedFrame = nil
            self.followResize()
            self.onSettled?()
        }
    }

    /// Whether what hung beside the window still does: a tooltip says nothing when it goes, so
    /// while something hangs beside it this is looked at again every half second -- only then.
    private var besideDue = false
    private func besideLook() {
        if lookForHung() {
            // (A window of its own that is left out says when it goes: it has an event for that.)
            if gathering || gathered?.hung ?? false { lookBesideLater() }
        } else if besideStill() { lookBesideLater() }
    }

    /// A press or a key in the window, or another of its program's windows shown or put away: what
    /// hangs by it is looked at in a moment, once for however many came in it.
    private var lookDue = false
    func lookSoon() {
        samples.async { [weak self] in
            guard let self, !self.lookDue, self.info.display == nil, !self.isEnded else { return }
            self.lookDue = true
            self.samples.asyncAfter(deadline: .now() + 0.25) { [weak self] in
                self?.lookDue = false
                self?.besideLook()
            }
        }
    }

    // MARK: what hangs by the window and is not in a picture of it

    /// **The picture of a window is of the window and its children, and of nothing else** (measured
    /// on macOS 27.2.1, 2026-12-29): a list that is a window of its own at the menus' level -- every
    /// drop-down of a wxWidgets program's, Bambu Studio's -- was in no picture even where it lay
    /// over the window, nor was dictation's bubble or an input method's candidates, which are
    /// another program's. While such a thing hangs by the window (`MacWindows.hung`) the capture is
    /// of the display instead, with these windows alone in it, each where it is, and nothing where
    /// none is: the same picture as of a window with its children, and `extent` says what it is of.
    ///
    /// **And a child that is a window of its own in the room is left out** of its parent's picture,
    /// and its parent of its own: a capture of either is of both, so that a dialog was its
    /// program's whole window again, made small enough to fit the dialog.
    private struct Gathered: Equatable {
        /// The windows besides this one that the picture is of, and where each is. None: it is of
        /// the window alone, without its children or its parent.
        var ids: [CGWindowID]
        var frames: [CGRect]
        var window: CGRect
        /// All of them together.
        var all: CGRect
        /// Whether something hangs, or a child is only left out.
        var hung: Bool
    }
    private var gathered: Gathered?
    /// A capture of the other kind is being started (macOS does not change one into the other: it
    /// answers "invalid parameter"). The one there was goes on until it has, and the new one's
    /// newest picture meanwhile is kept for then.
    private var gathering = false
    private var kept: (of: SCStream, sample: CMSampleBuffer)?

    /// Look for them, on `samples`; whether the capture is, or is being made, of them.
    private func lookForHung() -> Bool {
        guard info.display == nil, !isEnded else { return false }
        if gathering { return true }
        let all = MacWindows.onScreen()
        var wanted: Gathered?
        if let window = all.first(where: { $0.id == info.windowID })?.frame {
            cachedFrame = (window, Date())
            let shown = MacWindows.shown
            let children = MacWindows.children(of: info.windowID, among: all, apart: shown)
            let hung = MacWindows.hung(by: info.windowID, of: info.pid, among: all).filter { !(children?.contains($0.id) ?? false) }
            let mine = all.filter { children?.contains($0.id) ?? false && $0.pid == info.pid && $0.alpha > 0.01 }
            let left = mine.filter { !shown.contains($0.id) }
            if !hung.isEmpty || left.count < mine.count || MacWindows.parent(of: info.windowID) != nil {
                let with = (left + hung).sorted { $0.id < $1.id }
                let union = with.reduce(window) { $0.union($1.frame) }
                // Of one display: a window that is on two is captured as before.
                if with.isEmpty || MacWindows.display(holding: union) != nil {
                    wanted = Gathered(ids: with.map(\.id), frames: with.map(\.frame), window: window, all: union, hung: !hung.isEmpty)
                }
            }
        }
        if wanted != gathered { gather(wanted) }
        return gathering || gathered != nil
    }

    /// (**A change is given to the capture here and now**, on `samples`, and never from a task of its own, as
    /// in `followResize`: of two close together the older could be given last, and the window was kept in a
    /// picture of a size it no longer had.)
    private func gather(_ wanted: Gathered?) {
        life.lock()
        let old = stream
        life.unlock()
        guard let old else { return }
        let size = wanted?.all.size ?? windowFrame().size
        let config = windowConfig(size, family: wanted == nil)
        let id = info.windowID
        // The window alone, moved or of another size: the same capture, made to fit.
        if let wanted, let gathered, wanted.ids.isEmpty, gathered.ids.isEmpty {
            let sized = wanted.all.size != gathered.all.size
            took(wanted, config)
            if sized { old.updateConfiguration(config) { _ in } }
            return
        }
        // Of the same windows, moved: the same capture, of another part of the display.
        if let wanted, let gathered, wanted.ids == gathered.ids, let display = MacWindows.display(holding: wanted.all), CGDisplayBounds(display).contains(gathered.all) {
            let bounds = CGDisplayBounds(display)
            config.sourceRect = wanted.all.offsetBy(dx: -bounds.minX, dy: -bounds.minY)
            config.ignoreShadowsDisplay = true
            took(wanted, config)
            old.updateConfiguration(config) { _ in }
            return
        }
        gathering = true
        Task { [weak self] in
            var made: SCStream?
            var failed: Error?
            do {
                let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: false)
                guard let window = content.windows.first(where: { $0.windowID == id }) else { throw CaptureError.gone }
                let filter: SCContentFilter
                if let wanted, !wanted.ids.isEmpty {
                    guard let display = content.displays.first(where: { $0.frame.contains(wanted.all) }) else { throw CaptureError.gone }
                    filter = SCContentFilter(display: display, including: [window] + content.windows.filter { wanted.ids.contains($0.windowID) })
                    config.sourceRect = wanted.all.offsetBy(dx: -display.frame.minX, dy: -display.frame.minY)
                    config.ignoreShadowsDisplay = true
                } else {
                    filter = SCContentFilter(desktopIndependentWindow: window)
                }
                guard let self else { return }
                let stream = SCStream(filter: filter, configuration: config, delegate: self)
                try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: self.samples)
                try await stream.startCapture()
                made = stream
            } catch { failed = error }
            guard let self else { return }
            self.samples.async { self.took(over: made, from: old, wanted, config, failed) }
        }
    }

    /// The capture that was started takes the place of the one there was; on `samples`.
    private func took(over made: SCStream?, from old: SCStream, _ wanted: Gathered?, _ config: SCStreamConfiguration, _ failed: Error?) {
        gathering = false
        let last = kept
        kept = nil
        guard let made else {
            // The window has gone: a capture of the display would not say so.
            if MacWindows.bounds(info.windowID) == nil { DispatchQueue.main.async { self.onEnded?() }; return }
            if let failed { print("capture: \(info.app): what hangs by its window could not be taken in: \(failed)") }
            return
        }
        guard adopt(made) else { Task { try? await made.stopCapture() }; return }
        Task { try? await old.stopCapture() }
        if (wanted?.ids ?? []) != (gathered?.ids ?? []) || (wanted == nil) != (gathered == nil) {
            print("capture: \(info.app) (\(info.windowID)) is captured \(wanted.map { $0.ids.isEmpty ? "alone, without those that belong to it" : "with \($0.ids.count) window(s) that hang by it, \(Int($0.all.width))x\(Int($0.all.height)) together" } ?? "by itself again")")
        }
        took(wanted, config)
        if config.minimumFrameInterval != CMTime(value: 1, timescale: CMTimeScale(rate)) {
            config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(rate))
            made.updateConfiguration(config) { _ in }
        }
        if let last, last.of === made { stream(made, didOutputSampleBuffer: last.sample, of: .screen) }
        besideLook()
    }

    private func took(_ wanted: Gathered?, _ config: SCStreamConfiguration) {
        gathered = wanted
        self.config = config
        configuredSize = wanted?.all.size ?? CGSize(width: CGFloat(config.width) / scale, height: CGFloat(config.height) / scale)
        extent = wanted.flatMap { $0.ids.isEmpty ? nil : $0.all }
        extentSize = extent?.size ?? .zero
        extentOthers = wanted?.frames ?? []
    }

    /// `family`: of the window and of those that belong to it, whichever they are; without it, of
    /// the windows named and no others. (Before macOS 14.2 that cannot be said of a window's
    /// capture, and they are in the picture as they were.)
    private func windowConfig(_ size: CGSize, family: Bool) -> SCStreamConfiguration {
        let config = SCStreamConfiguration()
        if #available(macOS 14.2, *) { config.includeChildWindows = family }
        config.width = Int(size.width * scale)
        config.height = Int(size.height * scale)
        config.pixelFormat = kCVPixelFormatType_32BGRA
        config.showsCursor = false
        // Where a window has something beside it there are corners that are neither: left clear.
        config.backgroundColor = .clear
        config.queueDepth = 3
        config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(rate))
        return config
    }

    /// The look itself: false with nothing beside the window (any more).
    private func besideStill() -> Bool {
        guard extent != nil else { return false }
        let window = windowFrame()
        guard let (all, others) = beside(window) else {
            print("capture: \(info.app) is by itself again")
            extent = nil
            extentSize = .zero
            extentOthers = []
            return false
        }
        // Something else beside it within the same whole -- a menu's own menu opened where the
        // first already reached -- changes no size, so the capture says nothing new of it; and
        // the picture that shows it may have come before the screen listed it. Said with the
        // newest picture again, or it would be in the picture and not shown past the edge.
        if all == extent, others != extentOthers {
            extentOthers = others
            sayPartAgain(window)
        }
        return true
    }

    /// The newest picture again, with what is beside the window as it is now: on `samples`.
    private func sayPartAgain(_ window: CGRect) {
        guard info.display == nil, let shot = lastShot, !isEnded else { return }
        let now = CapturePart.of(picture: shot.picture, content: shot.content, captured: shot.captured, scale: scale, window: window, all: extent, others: extentOthers)
        guard now != part else { return }
        part = now
        lock.lock()
        let pixels = newest
        lock.unlock()
        guard let pixels else { return }
        // (The time pictures are stamped with: seconds since the Mac started.)
        onFrame?(pixels, UInt64(ProcessInfo.processInfo.systemUptime * 1_000_000))
    }

    private func lookBesideLater() {
        guard !besideDue, !isEnded else { return }
        besideDue = true
        samples.asyncAfter(deadline: .now() + 0.5) { [weak self] in
            self?.besideDue = false
            self?.besideLook()
        }
    }

    enum CaptureError: Error { case gone }

    private var isEnded: Bool {
        life.lock(); defer { life.unlock() }
        return ended
    }

    /// The stream just started, kept unless the capture was invalidated meanwhile (then the
    /// caller stops it). Not an error: whoever invalidated it wanted it gone.
    private func adopt(_ s: SCStream) -> Bool {
        life.lock(); defer { life.unlock() }
        if ended { return false }
        stream = s
        return true
    }

    /// What stops hearing of its changes, kept unless the capture was invalidated meanwhile
    /// (then run at once).
    private func adopt(_ stop: @escaping () -> Void) {
        life.lock()
        let keep = !ended
        if keep { unhear.append(stop) }
        life.unlock()
        if !keep { stop() }
    }

    /// The look at the window, kept unless the capture was invalidated meanwhile.
    private func adopt(_ timer: DispatchSourceTimer) {
        life.lock()
        let keep = !ended
        if keep { watch = timer }
        life.unlock()
        if !keep { timer.cancel() }
    }

    func invalidate() {
        life.lock()
        ended = true
        let w = watch
        watch = nil
        let s = stream
        stream = nil
        let stops = unhear
        unhear = []
        life.unlock()
        w?.cancel()
        for stop in stops { stop() }
        Task { try? await s?.stopCapture() }
        // Nothing more is said for it: a picture already on its way is not sent for a window
        // put away. Cleared on the queues that read them.
        samples.async { [self] in
            onFrame = nil
            onSettled = nil
            onSize = nil
        }
        DispatchQueue.main.async { [self] in onEnded = nil }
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
    /// What hangs beside the window, each where it is on the screen: what `extent` is the
    /// window together with.
    private var extentOthers: [CGRect] = []
    /// Whether the picture is of the window and something beside it, with corners that are neither.
    var hasBeside: Bool { extent != nil }
    private var extentAt = Date.distantPast
    private var extentSize = CGSize.zero
    private var extentLooked = Date.distantPast

    /// The capture says how big the window and what is beside it are together, but not where:
    /// that is found among the application's other windows on screen.
    private func noteExtent(_ size: CGSize) {
        // A screen has nothing beside it.
        guard info.display == nil, gathered == nil else { return }
        let window = windowFrame()
        guard size.width > window.width + 2 || size.height > window.height + 2 else {
            if extent != nil { print("capture: \(info.app) is by itself again") }
            extent = nil
            extentSize = .zero
            extentOthers = []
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
        guard let (all, others) = beside(window) else {
            if extent != nil { print("capture: \(info.app) is by itself again") }
            extent = nil
            extentOthers = []
            return
        }
        if all != extent { print("capture: \(info.app) has something beside it: \(Int(all.width))x\(Int(all.height)) together, the window \(Int(window.width))x\(Int(window.height))") }
        extent = all
        extentOthers = others
        lookBesideLater()
    }

    /// The window and whatever else of its application's is on screen against it, as one
    /// rectangle; nil if there is nothing against it.
    private func together(with window: CGRect) -> CGRect? {
        beside(window)?.0
    }

    /// The same, with each thing found against it, where it is on the screen.
    private func beside(_ window: CGRect) -> (CGRect, [CGRect])? {
        if let gathered { return gathered.ids.isEmpty ? nil : (gathered.all, gathered.frames) }
        // **Its children, where the capture is as big as the window and those**: what else of the
        // program's lies near it -- a dialog that is a window of its own -- is not in the picture.
        let on = MacWindows.onScreen()
        if let children = MacWindows.children(of: info.windowID, among: on) {
            let found = on.filter { children.contains($0.id) && $0.pid == info.pid }.map(\.frame)
            let all = found.reduce(window) { $0.union($1) }
            if !found.isEmpty, abs(all.width - extentSize.width) <= 2, abs(all.height - extentSize.height) <= 2 { return (all, found) }
        }
        let shown = MacWindows.shown
        var all = window
        var found: [CGRect] = []
        let near = window.insetBy(dx: -8, dy: -8)
        for other in (CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]]) ?? [] {
            guard (other[kCGWindowOwnerPID as String] as? pid_t) == info.pid, let number = other[kCGWindowNumber as String] as? CGWindowID, number != info.windowID, !shown.contains(number), !Curtain.numbers.contains(number),
                  let bounds = other[kCGWindowBounds as String] as? NSDictionary, let frame = CGRect(dictionaryRepresentation: bounds),
                  frame.intersects(near), frame.width < window.width * 1.5 else { continue }
            all = all.union(frame)
            found.append(frame)
        }
        return found.isEmpty ? nil : (all, found)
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

    /// Whether a sample carries a new picture.
    private static func complete(_ sample: CMSampleBuffer) -> Bool {
        let list = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[String: Any]]
        return (list?.first?[SCStreamFrameInfo.status.rawValue] as? Int) == SCFrameStatus.complete.rawValue
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen, CMSampleBufferIsValid(sample) else { return }
        // Of a capture that is not this window's yet, or no longer (`gather`).
        life.lock()
        let current = stream === self.stream
        life.unlock()
        if !current {
            if gathering, Self.complete(sample) { kept = (stream, sample) }
            return
        }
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
            let whole = CGSize(width: CVPixelBufferGetWidth(pixels), height: CVPixelBufferGetHeight(pixels))
            // (Of the display's part that was asked for, the picture is that part, all of it.)
            let content = gathered != nil ? CGRect(origin: .zero, size: whole)
                : CGRect(x: rect.minX * factor, y: rect.minY * factor, width: rect.width * factor, height: rect.height * factor)
            if content != lastContent || whole != lastSize {
                lastContent = content
                print("capture: \(info.app) picture \(Int(whole.width))x\(Int(whole.height)), of which the window is \(Int(content.width))x\(Int(content.height)) at \(Int(content.minX)),\(Int(content.minY)); the window is \(Int(frame().width))x\(Int(frame().height)) points")
            }
            // Which part of this picture is the window, and what hangs beside it (`CapturePart`).
            if info.display == nil {
                let shrunk = (list.first?[SCStreamFrameInfo.contentScale.rawValue] as? NSNumber)?.doubleValue ?? 1
                let captured = gathered.map(\.all.size) ?? (shrunk > 0.01 ? CGSize(width: rect.width / shrunk, height: rect.height / shrunk) : rect.size)
                lastShot = (whole, content, captured)
                let now = CapturePart.of(picture: whole, content: content, captured: captured, scale: scale, window: windowFrame(), all: extent, others: extentOthers)
                if now != part, now.inside.size != now.across || part.map({ $0.inside.size != $0.across }) ?? false {
                    print("capture: \(info.app) is \(Int(now.inside.width))x\(Int(now.inside.height)) at \(Int(now.inside.minX)),\(Int(now.inside.minY)) of \(Int(now.across.width))x\(Int(now.across.height)), with \(now.beside.count) beside it")
                }
                part = now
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
            stream.updateConfiguration(config) { _ in }
            return
        }
        // (Gathered, it is made to fit by `gather`.)
        guard gathered == nil, !gathering else { return }
        let now = frame().size
        guard abs(now.width - configuredSize.width) > 1 || abs(now.height - configuredSize.height) > 1, now.width >= 50, now.height >= 50 else { return }
        lastResize = Date()
        configuredSize = now
        config.width = Int(now.width * scale)
        config.height = Int(now.height * scale)
        stream.updateConfiguration(config) { _ in }
    }

    // MARK: SCStreamDelegate

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        life.lock()
        let current = stream === self.stream || self.stream == nil
        life.unlock()
        guard current else { return }
        endedWith = error
        DispatchQueue.main.async { [weak self] in self?.onEnded?() }
    }
}
