//  GlassesScreen.swift — a window on the glasses' display, for the compositor to draw into.
//
//  The room is not drawn here. It is the Deck's compositor (crates/spatiand-mac), which talks to
//  the glasses' sensors itself and switches them to their side-by-side mode itself; what it needs
//  from the app is somewhere to draw, and that is this: a borderless window covering the glasses'
//  display, and the layer in it, handed over with `sp_glasses`. When the display changes width --
//  which it does when the glasses go into their 3D mode -- the window is made again and handed
//  over again, as a new surface is on the Beam Pro.
//
//  What macOS does with this display was found out the hard way in HoloFrame: it is matched by its
//  EDID; a window placed on it before AppKit's screen list has caught up lands on the wrong screen;
//  a window that was on it when it vanished leaves a ghost in the window server until the process
//  ends (one more each time, so each display gets a window of its own); macOS puts it back to its remembered one-eye mode when
//  it feels like it; and nothing is composited over a display that has not been captured.

import AppKit
import AVFoundation
import CSpatiand
import IOKit
import QuartzCore

/// A window AppKit is not allowed to move: it constrains new frames to the screens it knows of,
/// which right after a display appears is a stale list.
final class GlassesWindow: NSWindow {
    override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect { frameRect }
}

/// The layer handed to the compositor, which tells the Metal layer ANGLE puts inside it to show
/// each frame on the display's refresh (see `GlassesScreen.open`): when it is put in, and
/// again if anything turns that off -- not looked at four times a second for the window's life.
final class GlassesLayer: CALayer {
    private var heard: [NSKeyValueObservation] = []
    private let heardLock = NSLock()

    override func addSublayer(_ layer: CALayer) {
        super.addSublayer(layer)
        adopt(layer)
    }

    override func insertSublayer(_ layer: CALayer, at idx: UInt32) {
        super.insertSublayer(layer, at: idx)
        adopt(layer)
    }

    override func insertSublayer(_ layer: CALayer, above sibling: CALayer?) {
        super.insertSublayer(layer, above: sibling)
        adopt(layer)
    }

    override func insertSublayer(_ layer: CALayer, below sibling: CALayer?) {
        super.insertSublayer(layer, below: sibling)
        adopt(layer)
    }

    override var sublayers: [CALayer]? {
        didSet { for layer in sublayers ?? [] { adopt(layer) } }
    }

    /// (On whichever thread ANGLE adds it from: the compositor's.)
    private func adopt(_ layer: CALayer) {
        guard let metal = layer as? CAMetalLayer else { return }
        GlassesLayer.sync(metal)
        // ANGLE sets it from the swap interval the compositor asks for (0: see egl.rs `pace`).
        let watch = metal.observe(\.displaySyncEnabled, options: [.new]) { metal, _ in GlassesLayer.sync(metal) }
        heardLock.lock(); heard.append(watch); heardLock.unlock()
    }

    private static func sync(_ metal: CAMetalLayer) {
        guard !metal.displaySyncEnabled else { return }
        metal.displaySyncEnabled = true
        print("glasses: frames are shown on the display's refresh")
    }
}

final class GlassesScreen {
    private var window: GlassesWindow?
    /// What `DisplayEvents` takes to stop telling `check` (while there is a window) or `wait`
    /// (while there is none yet), and `WindowEvents` to stop telling `wait` of windows (macOS's
    /// question of what to show on the glasses is one).
    private var displaysHeard: Int?
    private var waitHeard: Int?
    private var windowsHeard: Int?
    private var captured: CGDirectDisplayID?
    private var displayID: CGDirectDisplayID = 0
    private var opening = false
    private var lastModeTry = Date.distantPast
    private(set) var hasHadAWindow = false
    private(set) var status = "Waiting for the glasses"
    /// Said, on the main thread, once the display has gone away.
    var onLost: (() -> Void)?
    /// The room's picture is on the glasses (true), or no longer (false): what the pointer and
    /// keys follow (`Room.start`).
    var onShown: ((Bool) -> Void)?
    /// How wide the window on the glasses is, in the display's own pixels.
    private var pixelWidth: CGFloat = 0
    var onChange: (() -> Void)?

    var isShowing: Bool { window != nil }
    /// The glasses' display while the room is on it, and the window the room is in.
    var display: CGDirectDisplayID? { window != nil && displayID != 0 ? displayID : nil }
    var windowNumber: CGWindowID? { window.map { CGWindowID($0.windowNumber) } }

    /// The headset's display, by the EDID the device table has for it (Headsets.swift).
    ///
    /// `named`: by the numbers CoreGraphics gives, or as wide as only two eyes are. While Spatiand's
    /// virtual screen is let go of for the glasses (`missing`), macOS may have a stand-in for a Mac with
    /// no screen, "unkn"/"virt" as well and one eye's size, though the glasses are plugged in
    /// (littleotter, 2027-01-01): that one is not theirs, whatever a framebuffer has read.
    static func findDisplay(named: Bool = false) -> CGDirectDisplayID? {
        // For the test of glasses whose display never comes (`wait`): their USB alone.
        if ProcessInfo.processInfo.environment["SPATIAND_TEST_NO_GLASSES_DISPLAY"] != nil { return nil }
        var count: UInt32 = 0
        var ids = [CGDirectDisplayID](repeating: 0, count: 16)
        guard CGGetActiveDisplayList(16, &ids, &count) == .success else { return nil }
        let active = ids.prefix(Int(count))
        let own = active.first { Headsets.isHeadsetDisplay(vendor: CGDisplayVendorNumber($0), product: CGDisplayModelNumber($0)) }
        return own ?? active.first { isGlasses($0) && (!named || (CGDisplayCopyDisplayMode($0)?.pixelWidth ?? 0) >= 3000) }
    }

    /// Whether a display is the glasses': by the numbers CoreGraphics gives, or -- when it has
    /// lost them -- by the framebuffer's own.
    ///
    /// **CoreGraphics can lose the glasses' identity** and name their display "unkn"/"virt"
    /// (0x756e6b6e/0x76697274), one 1920x1080 mode, while the framebuffer under it has read
    /// their EDID right ("Air", 13895/12594). macOS then asks "mirror or extend" on them, and the
    /// room, looking for 0x3647/0x3132, waited for a display that was there and told the buddy
    /// to plug them in again, three times, to no end (littleotter, 2026-11-10, after the glasses
    /// were taken off for a while). Such a display is the glasses' when a framebuffer has
    /// their EDID: the stand-in macOS makes for a Mac with no screen at all exists only when
    /// nothing is plugged in, and another screen keeps its own numbers.
    static func isGlasses(_ id: CGDirectDisplayID) -> Bool {
        if Headsets.isHeadsetDisplay(vendor: CGDisplayVendorNumber(id), product: CGDisplayModelNumber(id)) { return true }
        guard CGDisplayVendorNumber(id) == 0x756e_6b6e, CGDisplayModelNumber(id) == 0x7669_7274,
              CGDisplayIsBuiltin(id) == 0 else { return false }
        return glassesFramebuffer()
    }

    /// Whether a framebuffer has the glasses' EDID.
    private static func glassesFramebuffer() -> Bool {
        guard plugged().contains(where: { Headsets.isHeadsetDisplay(vendor: $0.vendor, product: $0.product) }) else { return false }
        if !lostIdentitySaid {
            lostIdentitySaid = true
            print("glasses: macOS has lost their display's name (it says unkn/virt); known by the framebuffer's EDID")
        }
        return true
    }

    /// The maker and the product of each display that is plugged into this Mac, by the EDID its framebuffers
    /// have read (IOMobileFramebuffer's DisplayAttributes): the numbers CoreGraphics gives of it. A screen
    /// that is made by a program, or comes over the network, has no framebuffer.
    static func plugged() -> [(vendor: UInt32, product: UInt32)] {
        var iterator: io_iterator_t = 0
        guard IOServiceGetMatchingServices(kIOMainPortDefault, IOServiceMatching("IOMobileFramebuffer"), &iterator) == KERN_SUCCESS else { return [] }
        defer { IOObjectRelease(iterator) }
        var out: [(vendor: UInt32, product: UInt32)] = []
        while case let entry = IOIteratorNext(iterator), entry != 0 {
            defer { IOObjectRelease(entry) }
            guard let value = IORegistryEntryCreateCFProperty(entry, "DisplayAttributes" as CFString, kCFAllocatorDefault, 0)?.takeRetainedValue(),
                  let attributes = value as? [String: Any],
                  let product = attributes["ProductAttributes"] as? [String: Any],
                  let vendor = product["LegacyManufacturerID"] as? Int, let model = product["ProductID"] as? Int else { continue }
            out.append((UInt32(truncatingIfNeeded: vendor), UInt32(truncatingIfNeeded: model)))
        }
        return out
    }
    private static var lostIdentitySaid = false

    /// ANGLE's Metal layer, put inside ours when the compositor first draws, shows each frame
    /// the moment it is given one -- across the middle of the last, if that is where the
    /// display has got to. Told to wait for the refresh instead, by the layer it is put in
    /// (`GlassesLayer`), since the compositor's way of asking for that halved the frame rate.

    private func say(_ text: String) {
        status = text
        onChange?()
    }

    /// Put a window on the glasses' display as soon as there is one. Safe to call again.
    /// `pluggedIn`: the glasses are the room's from now, not only their display gone for a moment: what
    /// is done for glasses without a display (`missing`) may be done anew.
    func start(pluggedIn: Bool = false) {
        guard window == nil, !opening else { return }
        if pluggedIn {
            forgetSteps()
            byHand = !screensAsleep
        } else if taken == .twoEyes || taken == .broughtBack, let shownSince, Date().timeIntervalSince(shownSince) >= Self.stayed {
            // They were on, and stayed: what was done to bring them on is over, and going now is another matter.
            // Kept, the virtual screen was let go of at once, or nothing was done.
            taken = .nothing
            stepAt = nil
            stepAnswered = false
            letGoOf = nil
        }
        shownSince = nil
        opening = true
        wait()
    }

    /// With no glasses: the room in an ordinary window on this Mac, both eyes side by side. For
    /// looking at it without wearing anything, and for the tests.
    func startPreview() {
        guard window == nil else { return }
        let frame = NSRect(x: 80, y: 120, width: 1280, height: 360)
        let w = GlassesWindow(contentRect: frame, styleMask: [.titled, .closable], backing: .buffered, defer: false)
        w.title = "Spatiand (what the glasses would show)"
        w.isReleasedWhenClosed = false
        let layer = GlassesLayer()
        layer.frame = CGRect(origin: .zero, size: frame.size)
        layer.contentsScale = 2
        layer.backgroundColor = NSColor.black.cgColor
        let view = NSView(frame: NSRect(origin: .zero, size: frame.size))
        view.layer = layer
        view.wantsLayer = true
        w.contentView = view
        w.orderFrontRegardless()
        window = w
        sp_glasses(Unmanaged.passUnretained(layer).toOpaque(), Int32(frame.width * 2), Int32(frame.height * 2), 0)
        say("In a window on this Mac")
        if ProcessInfo.processInfo.environment["SPATIAND_LAYER_DEBUG"] != nil {
            DispatchQueue.main.asyncAfter(deadline: .now() + 3) {
                print("layer: \(layer) frame \(layer.frame) sublayers \(layer.sublayers?.count ?? 0)")
                for sub in layer.sublayers ?? [] {
                    let metal = sub as? CAMetalLayer
                    print("  sub: \(type(of: sub)) frame \(sub.frame) hidden \(sub.isHidden) opacity \(sub.opacity) drawable \(String(describing: metal?.drawableSize)) device \(String(describing: metal?.device?.name)) sync \(String(describing: metal?.displaySyncEnabled))")
                }
            }
        }
    }

    /// **The glasses plugged in and their display never there.** Their USB is, so the room is
    /// wanted, but macOS has no display for them: the picture's link is down, as it was after a
    /// night's display sleep on littleotter (2026-11-10), which only unplugging and plugging them in
    /// again cured. The room used to stop waiting after 30 seconds, saying so only in its menu, which
    /// nobody could see: blank glasses, and the virtual screen the Mac's only other. It goes on
    /// waiting now (the display can still come), and says aloud what to do -- the one way to reach
    /// someone looking at blank glasses -- once the Mac's screens have been awake 30 seconds
    /// without it: asleep, no display is there, and that is no fault.
    ///
    /// **But first the glasses are asked to plug themselves in again** (2027-01-01): `missing`.
    private var missingSince: Date?
    private var missingSaid: ReplugRule.Words?
    private var screensAsleep = false
    private let voice = AVSpeechSynthesizer()

    init() {
        screensAsleep = CGDisplayIsAsleep(CGMainDisplayID()) != 0
        let centre = NSWorkspace.shared.notificationCenter
        centre.addObserver(forName: NSWorkspace.screensDidSleepNotification, object: nil, queue: .main) { [weak self] _ in
            self?.screensAsleep = true
            self?.byHand = false
        }
        centre.addObserver(forName: NSWorkspace.screensDidWakeNotification, object: nil, queue: .main) { [weak self] _ in
            guard let self else { return }
            self.screensAsleep = false
            // Counted from the wake: the display is given a moment to come back as it does.
            self.missingSince = nil
            if self.waitHeard != nil { self.wait() }
        }
    }

    /// The glasses' display is connected but not in use: macOS has made it a mirror of another
    /// screen, as it remembers the pair -- with Spatiand's virtual screen left from before the
    /// glasses were unplugged, they came back as "inactive" beside it and were waited for for
    /// ever (2026-11-23, twice in one evening, until Spatiand was restarted). Told to be a
    /// screen of its own, as `MacScreens.leadIfAlone` tells it once it is found.
    private static func part(say: Bool) {
        var count: UInt32 = 0
        var ids = [CGDirectDisplayID](repeating: 0, count: 16)
        guard CGGetOnlineDisplayList(16, &ids, &count) == .success else { return }
        let online = ids.prefix(Int(count))
        guard let glasses = online.first(where: { isGlasses($0) }) else { return }
        if say {
            let states = online.map { "\($0)\(isGlasses($0) ? " (glasses)" : ""): \(CGDisplayIsActive($0) != 0 ? "active" : "inactive"), mirrors \(CGDisplayMirrorsDisplay($0)), in a mirror set \(CGDisplayIsInMirrorSet($0) != 0)" }
            print("glasses: their display \(glasses) is connected but not in use; displays: \(states.joined(separator: "; ")). Mirrors are told to be screens of their own")
        }
        // Only where there is a mirror to part: arranging the displays for nothing every two
        // seconds would blink the virtual screen.
        let mirrors = online.filter { CGDisplayIsInMirrorSet($0) != 0 || CGDisplayMirrorsDisplay($0) != kCGNullDirectDisplay }
        guard !mirrors.isEmpty else { return }
        var config: CGDisplayConfigRef?
        guard CGBeginDisplayConfiguration(&config) == .success else { return }
        for id in mirrors { CGConfigureDisplayMirrorOfDisplay(config, id, kCGNullDirectDisplay) }
        if CGCompleteDisplayConfiguration(config, .forSession) != .success { CGCancelDisplayConfiguration(config) }
    }
    private var partSaid = false

    /// **Waited for by what the Mac says**, not looked for every half second, then every two: a
    /// display come, gone or changed (`DisplayEvents`), a window come or gone (macOS's question
    /// of what to show on them is one), the screens waking, the glasses open (`glassesHeld`); and
    /// once at a time where a step is due (`ReplugRule`), the last to say so.
    private func wait() {
        guard opening else { stopWaiting(); missingSince = nil; return }
        guard let id = Self.findDisplay(named: taken == .letGo || taken == .again) else {
            if waitHeard == nil {
                waitHeard = DisplayEvents.subscribe { [weak self] _, _ in self?.wait() }
                WindowEvents.shared.start()
                windowsHeard = WindowEvents.shared.onWindows { [weak self] _ in DispatchQueue.main.async { self?.wait() } }
            }
            // Or macOS has the display, and keeps it out of use (`part`). Not more often than
            // every two seconds: parting them is a change of the displays, which is heard here.
            if Date().timeIntervalSince(lastPart) > 2 {
                lastPart = Date()
                Self.part(say: !partSaid)
                partSaid = true
            }
            // macOS may be holding the display back behind its question of what to show on it,
            // put where nobody can see it (DisplayPrompt.swift): answered for the buddy.
            DisplayPrompt.answerForHeadset()
            missing()
            // (Said of a device that has left since, it is true no longer.)
            if missingSaid == nil || (missingSaid == .usedElsewhere && !MacHost.shared.attached) {
                say("Waiting for the glasses' display")
            }
            return
        }
        stopWaiting()
        if let stepAt, !stepAnswered {
            stepAnswered = true
            let wide = CGDisplayCopyDisplayMode(id)?.pixelWidth ?? 0
            let after = String(format: "%.1f", Date().timeIntervalSince(stepAt))
            print("glasses: their display \(id), \(wide) wide, came \(after) s after the last thing done for them (\(taken))")
        }
        // Come by itself as the virtual screen went, they are not asked any more.
        if taken == .letGo { taken = .again }
        came = true
        if missingSaid != nil { print("glasses: their display came on after all") }
        partSaid = false
        missingSince = nil
        missingSaid = nil
        open(on: id)
    }
    private var lastPart = Date.distantPast
    private var missingDue: DispatchWorkItem?

    // MARK: glasses plugged in, and no display

    /// What was done for the glasses since they were plugged in, when the last of it was, and whether
    /// their display has come after it.
    private var taken = ReplugRule.Taken.nothing
    private var stepAt: Date?
    private var stepAnswered = false
    /// Since when they are open (`glassesHeld`), and when macOS's question was last seen up: neither is
    /// time that their display was waited for.
    private var heldSince: Date?
    private var questionAt: Date?
    /// Their display has been there since they were plugged in.
    private var came = false
    /// Somebody plugged them in (or unlocked this Mac) since its screens last slept.
    private var byHand = false
    /// The virtual screen's number before it was let go of.
    private var letGoOf: CGDirectDisplayID?
    /// Since when the room is on them in two eyes, and how long that is until they are said to have stayed on.
    private var shownSince: Date?
    private static let stayed: TimeInterval = 60

    private func forgetSteps() {
        taken = .nothing
        stepAt = nil
        stepAnswered = false
        heldSince = nil
        questionAt = nil
        came = false
        letGoOf = nil
        shownSince = nil
    }

    /// The room has the glasses open over their USB (`SP_GLASSES_HELD`): they can be asked something. On
    /// the main thread.
    func glassesHeld() {
        heldSince = Date()
        if waitHeard != nil { wait() }
    }

    /// **The glasses are there and their display is not**: what `ReplugRule` says is done. macOS 27.2.1
    /// keeps glasses plugged in while the virtual screen is there out of use, with no question for
    /// anybody (littleotter, 2027-01-01: plugged in five times, dark each time). Their own change of mode
    /// is a plugging in too, and as two eyes macOS has always brought them on beside the virtual screen,
    /// at every start. Should it not, they are plugged in again with the virtual screen let go of,
    /// as they came on that night with Spatiand stopped; it is made again once they show two eyes
    /// (`open`), or once that has come to nothing as well. Each at most once for a plugging in.
    private func missing() {
        let question = DisplayPrompt.isUp
        if question { questionAt = Date() }
        if screensAsleep { missingSince = nil } else if missingSince == nil { missingSince = Date() }
        missingDue?.cancel()
        missingDue = nil
        while true {
            switch ReplugRule.next(known(question: question)) {
            case .look(let seconds):
                if let seconds { lookAgain(in: seconds) }
                return
            case .twoEyes:
                print("glasses: plugged in, their display kept back by macOS; they are asked to plug themselves in again (two eyes)\(Self.cable())")
                step(.twoEyes)
                sp_glasses_replug(true)
            case .letGo:
                print("glasses: no display \(Int(ReplugRule.comesIn)) s after that; the virtual screen is let go of, and they are asked once more")
                letGoOf = MacScreens.setAside()
                step(.letGo)
            case .again:
                let listed = Self.isListed(letGoOf)
                print("glasses: the virtual screen is \(listed ? "still listed by macOS" : "gone"); they are asked to plug themselves in again (the other mode)")
                step(.again)
                sp_glasses_replug(false)
            case .bringBack:
                print("glasses: no display without the virtual screen either, \(Int(ReplugRule.comesIn)) s after they were asked; it is made again")
                step(.broughtBack)
                MacScreens.takeBack()
            case .say(let words):
                missingSaid = words
                sayMissing(words)
            }
        }
    }

    /// For the log: whether their picture's cable is up at all, by a framebuffer that has read their EDID.
    private static func cable() -> String {
        let read = plugged().contains { Headsets.isHeadsetDisplay(vendor: $0.vendor, product: $0.product) }
        return read ? "; a framebuffer has their EDID" : "; no framebuffer has their EDID"
    }

    private func step(_ now: ReplugRule.Taken) {
        taken = now
        stepAt = Date()
        stepAnswered = false
    }

    private func known(question: Bool) -> ReplugRule.Now {
        let host = MacHost.shared
        var now = ReplugRule.Now()
        now.held = heldSince != nil
        now.question = question
        now.asleep = screensAsleep
        now.left = host.attached && !byHand
        now.came = came
        now.virtual = MacScreens.virtualDisplay != nil && !host.showsVirtualScreen
        now.leaving = Self.isListed(letGoOf)
        now.taken = taken
        now.said = missingSaid
        // Counted from the last of these; for the second step, begun, not from macOS's question.
        let begun = taken == .letGo || taken == .again
        let since: [Date?] = begun ? [missingSince, stepAt] : [missingSince, stepAt, heldSince, questionAt]
        let from = since.compactMap { $0 }.max()
        now.waited = from.map { Date().timeIntervalSince($0) } ?? 0
        now.missing = missingSince.map { Date().timeIntervalSince($0) } ?? 0
        return now
    }

    /// Whether macOS has a display of this number, in use or not.
    private static func isListed(_ id: CGDirectDisplayID?) -> Bool {
        guard let id else { return false }
        var count: UInt32 = 0
        var ids = [CGDirectDisplayID](repeating: 0, count: 16)
        guard CGGetOnlineDisplayList(16, &ids, &count) == .success else { return false }
        return ids.prefix(Int(count)).contains(id)
    }

    private func sayMissing(_ words: ReplugRule.Words) {
        let text: String, short: String
        switch words {
        case .question:
            // Plugging them in again would only bring macOS's question back.
            text = "The Mac is asking what to show on the glasses, on its own screen. Choose an additional display there."
            short = "The Mac is asking what to show on the glasses"
        case .keptBack:
            text = "The Mac is keeping the glasses' display back. Unplug them, quit Spatiand and open it again, and then plug them in."
            short = "The Mac keeps the glasses' display back: unplug them, quit and open Spatiand, then plug them in"
        case .replug:
            text = "The glasses are plugged in, but their screen has not come on. Unplug them, and plug them in again."
            short = "The glasses' display has not come on: unplug them and plug them in again"
        case .usedElsewhere:
            // (Which device is not at hand here: `MacHost` keeps no name of it.)
            text = "This Mac's windows are being used on another device."
            short = "This Mac's windows are being used on another device"
        }
        let done = "done for them: \(taken), open: \(heldSince != nil), a device uses this Mac: \(MacHost.shared.attached)"
        print("glasses: plugged in (USB) for \(Int(ReplugRule.saidIn)) s awake with no display (\(done)\(Self.cable())): \(text)")
        say(short)
        voice.speak(AVSpeechUtterance(string: text))
    }

    /// Looked at again once the next step is due, should nothing be heard before.
    private func lookAgain(in seconds: TimeInterval) {
        let due = DispatchWorkItem { [weak self] in self?.wait() }
        missingDue = due
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds + 0.1, execute: due)
    }

    private func stopWaiting() {
        if let waitHeard { DisplayEvents.cancel(waitHeard) }
        if let windowsHeard { WindowEvents.shared.cancel(windowsHeard) }
        waitHeard = nil
        windowsHeard = nil
        missingDue?.cancel()
        missingDue = nil
    }

    static func appKitFrame(of id: CGDirectDisplayID) -> NSRect {
        let bounds = CGDisplayBounds(id)
        let primary = CGDisplayBounds(CGMainDisplayID()).height
        return NSRect(x: bounds.origin.x, y: primary - bounds.maxY, width: bounds.width, height: bounds.height)
    }

    private static func screenID(_ screen: NSScreen) -> CGDirectDisplayID {
        (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value ?? 0
    }

    private static func modes(of id: CGDirectDisplayID) -> [CGDisplayMode] {
        let options = [kCGDisplayShowDuplicateLowResolutionModes: true] as CFDictionary
        return (CGDisplayCopyAllDisplayModes(id, options) as? [CGDisplayMode]) ?? []
    }

    /// The display's double-width mode, when it offers one: 72 Hz as the Deck runs it, else any.
    /// Only one drawn at its own size: glasses in one eye also get a 3840 by 1080 from macOS, as
    /// a picture at twice the size shrunk onto their 1920 by 1080, which they show squeezed and
    /// the same to both eyes. Once chosen macOS keeps it for them until the Mac logs out, so
    /// every plug-in came up in it and the room, seeing a wide window, never asked for 3D.
    private static func wideMode(of id: CGDirectDisplayID) -> CGDisplayMode? {
        let wide = modes(of: id).filter { $0.pixelWidth == 3840 && $0.pixelHeight == 1080 && $0.width == 3840 }
        return wide.first { abs($0.refreshRate - 72) < 1 } ?? wide.max { $0.refreshRate < $1.refreshRate }
    }

    /// One eye at its own size, for glasses left in that shrunk double width.
    private static func oneEyeMode(of id: CGDirectDisplayID) -> CGDisplayMode? {
        let one = modes(of: id).filter { $0.pixelWidth == 1920 && $0.pixelHeight == 1080 && $0.width == 1920 }
        return one.max { $0.refreshRate < $1.refreshRate }
    }

    /// Wide in pixels, but not on the cable: the shrunk mode `wideMode` refuses.
    private static func isShrunkWide(_ id: CGDirectDisplayID) -> Bool {
        guard let mode = CGDisplayCopyDisplayMode(id), mode.pixelWidth >= 3000 else { return false }
        return mode.width != mode.pixelWidth && wideMode(of: id) == nil
    }

    private static func use(_ mode: CGDisplayMode, on id: CGDirectDisplayID) {
        var config: CGDisplayConfigRef?
        CGBeginDisplayConfiguration(&config)
        CGConfigureDisplayWithDisplayMode(config, id, mode, nil)
        CGCompleteDisplayConfiguration(config, .forSession)
    }

    /// `open` is under way: it turns the run loop while AppKit catches up with the display, and
    /// what that delivers (`DisplayEvents` to `wait`, a retry due) called it again inside itself.
    /// The inner one made the window and the outer, finding `opening` over, said it had been
    /// "told to stop while their display was waited for" at every start.
    private var inOpen = false

    private func open(on id: CGDirectDisplayID) {
        guard opening, !inOpen else { return }
        inOpen = true
        defer { inOpen = false }
        if Self.isShrunkWide(id), let one = Self.oneEyeMode(of: id) {
            print("glasses: macOS has them in a shrunk double width; back to one eye first")
            Self.use(one, on: id)
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) { [weak self] in
                guard let self, self.opening else { return }
                self.open(on: Self.findDisplay() ?? id)
            }
            return
        }
        // With nothing else to show the Mac's desktop on, a virtual screen takes it (MacScreens):
        // **once the glasses show two eyes**, not before. Rearranged while they were changing to
        // it, the glasses' display never came back (an M6 Mac mini, 2026-11-09), until Spatiand quit.
        if (CGDisplayCopyDisplayMode(id)?.pixelWidth ?? 0) >= 3000 {
            if MacScreens.leadIfAlone(besides: id) { RunLoop.current.run(until: Date().addingTimeInterval(0.3)) }
            // And one that was let go of for the glasses to come on is there again, main screen or not.
            MacScreens.takeBack()
            if taken == .again { taken = .broughtBack }
        }
        // AppKit's screen list lags a display that has just changed; wait until it agrees.
        let expected = Self.appKitFrame(of: id)
        let deadline = Date().addingTimeInterval(6)
        var screen: NSScreen?
        repeat {
            screen = NSScreen.screens.first { Self.screenID($0) == id }
            if let screen, screen.frame == expected { break }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        } while Date() < deadline
        let frame = screen?.frame ?? expected
        // **Told to stop meanwhile** (the Mac locked, or 2D mode chosen, in the seconds this
        // waited with the run loop turning): no window then. It was made all the same, and the
        // room took the mouse and keyboard with nothing of the room to be seen.
        guard opening else { print("glasses: told to stop while their display was waited for; no window is made"); return }
        // **Their display went meanwhile**: left in two eyes by a Spatiand that ended badly, they are
        // put back to one eye as the room starts and come back as another display, whose coming was
        // not heard in here. Waited for again, as at the start -- it was "not usable" and waited for
        // no more, the glasses black until they were unplugged.
        guard CGDisplayIsActive(id) != 0 else {
            print("glasses: their display \(id) went while it was waited for; waited for again")
            DispatchQueue.main.async { [weak self] in self?.wait() }
            return
        }
        guard frame.width > 1, frame.height > 1 else { opening = false; say("The glasses' display is not usable"); return }
        displayID = id

        // Take the display from the desktop: nothing else may appear on it, and nothing is
        // composited over a display that has not been captured.
        // Only once it is showing two eyes: a captured display is not looked at again by macOS
        // when the glasses change what they offer, and the wide picture is never found.
        let wide = (CGDisplayCopyDisplayMode(id)?.pixelWidth ?? 0) >= 3000
        // And only when asked: while any display is captured macOS keeps this application in
        // front, and with the mouse given back to the Mac no other application could be chosen.
        // A window above everything covers the display as well.
        // **Not taken over, unless asked (SPATIAND_CAPTURE=1).** While an application has any
        // display captured, macOS treats the whole Mac as its: the menu bar goes from every
        // screen, the Touch Bar's controls stop answering, and no other application can be
        // brought forward. A window above everything covers the glasses as well. (It was put
        // back once for the frame rate, which turned out to be the swap interval's doing.)
        if wide, ProcessInfo.processInfo.environment["SPATIAND_CAPTURE"] == "1" {
            if CGDisplayCapture(id) == .success { captured = id } else { print("glasses: could not take the display over") }
        }

        let w = GlassesWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
        w.isReleasedWhenClosed = false
        w.level = captured != nil ? NSWindow.Level(rawValue: Int(CGShieldingWindowLevel())) : .screenSaver
        w.backgroundColor = .black
        w.isOpaque = true
        w.ignoresMouseEvents = true
        w.collectionBehavior = [.canJoinAllSpaces, .stationary, .fullScreenNone]

        // A layer of the app's own, for the compositor's driver to put its Metal layer in.
        let scale = screen?.backingScaleFactor ?? 1
        let layer = GlassesLayer()
        layer.frame = CGRect(origin: .zero, size: frame.size)
        layer.contentsScale = scale
        layer.backgroundColor = NSColor.black.cgColor
        layer.isOpaque = true
        let view = NSView(frame: NSRect(origin: .zero, size: frame.size))
        view.layer = layer
        view.wantsLayer = true
        w.contentView = view
        w.orderFrontRegardless()
        w.setFrame(frame, display: true)
        window = w
        hasHadAWindow = true
        opening = false
        onShown?(true)

        let pixels = (Int32(frame.width * scale), Int32(frame.height * scale))
        pixelWidth = CGFloat(pixels.0)
        sp_glasses(Unmanaged.passUnretained(layer).toOpaque(), pixels.0, pixels.1, id)
        let twoEyes = pixels.0 >= pixels.1 * 3
        say(twoEyes ? "In the glasses, in 3D" : "In the glasses, one eye")
        print("glasses: a window of \(pixels.0)x\(pixels.1) on display \(id), \(twoEyes ? "two eyes" : "one eye")")

        // **Looked at when the displays change** (`DisplayEvents`), not five times a second: the
        // display gone, its mode, where it is.
        displaysHeard = DisplayEvents.subscribe { [weak self] _, _ in self?.check() }
        // **And once now, where the glasses offer two eyes and macOS shows one**: as they came on, it was heard
        // while this waited for AppKit, by nobody; nothing changes after it, and one eye it stayed.
        if !twoEyes, Self.wideMode(of: id) != nil {
            DispatchQueue.main.async { [weak self] in self?.check() }
        }
        if twoEyes { shownSince = Date() }
        // **On without the virtual screen, and two eyes never come** (the glasses refused them, or macOS does):
        // it is made again all the same, once a change of mode would be long over. It stayed let go of until
        // the glasses were unplugged, and the Mac's desktop on them.
        if !twoEyes, taken == .again {
            let step = stepAt
            DispatchQueue.main.asyncAfter(deadline: .now() + ReplugRule.comesIn) { [weak self] in
                guard let self, self.window != nil, self.taken == .again, self.stepAt == step else { return }
                print("glasses: still one eye, \(Int(ReplugRule.comesIn)) s after they came on; the virtual screen is made again")
                self.taken = .broughtBack
                MacScreens.takeBack()
            }
        }
    }

    private func check() {
        guard let window else { return }
        let here = Self.findDisplay() != nil && CGDisplayIsActive(displayID) != 0
        if !here {
            hide()
            onLost?()
            return
        }
        // The compositor has asked the glasses for two eyes; macOS may still be showing the
        // display in its remembered one-eye mode, and keeps it there until asked.
        // In pixels: macOS may show the two-eye mode as a doubled 1920 by 540, whose size in
        // points is as wide as one eye's was.
        let width = CGFloat(CGDisplayCopyDisplayMode(displayID)?.pixelWidth ?? Int(CGDisplayBounds(displayID).width))
        if width < 3000, Date().timeIntervalSince(lastModeTry) > 1.0, let wide = Self.wideMode(of: displayID) {
            lastModeTry = Date()
            Self.use(wide, on: displayID)
            // Taken, it is a change of the displays, heard here; not taken, asked again in a
            // second -- for as long as it is not, and no longer.
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.1) { [weak self] in self?.check() }
        }
        // And where the display is: one that has moved leaves the window where it was, which
        // may be the Mac's own screen.
        let place = Self.appKitFrame(of: displayID)
        if abs(pixelWidth - width) <= 1, abs(window.frame.width - place.width) <= 1, window.frame.origin != place.origin {
            window.setFrame(place, display: true)
        }
        if abs(pixelWidth - width) > 1 || abs(window.frame.width - CGDisplayBounds(displayID).width) > 1 {
            print("glasses: the display is now \(Int(width)) wide; a new window")
            let id = displayID
            hide()
            if let captured { CGDisplayRelease(captured) }
            captured = nil
            opening = true
            // Let it hold still before building on it.
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) { [weak self] in
                guard let self, self.opening else { return }
                self.open(on: Self.findDisplay() ?? id)
            }
        }
    }

    /// Off the glasses this instant: before AppKit moves a window whose display has gone to the
    /// Mac's own screen. The compositor is told first, and has stopped drawing when this returns.
    private func hide() {
        if let displaysHeard { DisplayEvents.cancel(displaysHeard) }
        displaysHeard = nil
        guard window != nil else { return }
        defer { onShown?(false) }
        sp_glasses_gone()
        // Made nothing before it is put away: the window server has been seen to keep a window
        // whose display changed under it, on the Mac's own screen, black and above everything.
        window?.alphaValue = 0
        window?.setFrame(NSRect(x: -30000, y: -30000, width: 1, height: 1), display: false)
        window?.contentView = nil
        window?.orderOut(nil)
        window?.close()
        window = nil
        for case let w as GlassesWindow in NSApp.windows { w.orderOut(nil) }
    }

    /// `ending`: Spatiand is, and makes no screen any more.
    func stop(ending: Bool = false) {
        opening = false
        stopWaiting()
        // (Unplugged, or locked, with the virtual screen let go of for them.)
        if !ending { MacScreens.takeBack() }
        forgetSteps()
        missingSince = nil
        missingSaid = nil
        partSaid = false
        hide()
        if let captured { CGDisplayRelease(captured) }
        captured = nil
        say("Waiting for the glasses")
    }
}
