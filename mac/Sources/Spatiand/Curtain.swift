//  Curtain.swift — this Mac's own screens, black while a device uses it.
//
//  The owner, 2026-12-31: "If the Mac only as a host, if a device connect to the Mac and wake it up, the
//  display should not be wake up. Set the display in sleep." macOS draws no window while the display
//  sleeps (measured that morning: the pictures stop with it), so a sleeping display and a device that sees
//  this Mac's windows cannot be had together. What can be had is what Apple's own remote desktop does: the
//  display is awake, for macOS to draw, and what is seen on it is black.
//
//  * **`CurtainRule`** says when, from what is known and nothing else: `--selftest-local` holds it to its
//    cases. `MacHost` asks it as something changes, and does what it says.
//  * **`Curtain`** is the black: a window over each screen that is this Mac's own, above everything on it,
//    which takes no press (a press goes through, the device's and a hand's) and never the keys. It is in
//    nothing the device gets: a window is captured by itself, a whole screen without this program's
//    windows (`MacCapture.startScreen`), and no list of windows has it (`Curtain.numbers`).
//  * **It gives way to a hand.** While it is up, and only then, a tap hears what is pressed, typed,
//    scrolled and moved here. What this program did not send itself is a hand, whoever else sent it, and
//    the curtain is gone. Where there can be no tap there is no curtain; and a Spatiand that ends, for
//    whatever reason, takes its windows with it. Nobody is to sit before a black Mac they cannot use.

import AppKit
import CoreVideo

enum CurtainRule {
    /// What is known.
    struct Now: Equatable {
        /// A device uses this Mac.
        var attached = false
        /// Its screens are asleep.
        var asleep = false
        /// It is locked: nothing of it is captured, and its lock screen is macOS's to show.
        var locked = false
        /// Somebody has used its own mouse or keys since the screens last slept.
        var hand = false
        /// The owner's setting, and that a hand could be seen at all.
        var wanted = true
    }

    /// What is to be so (`up`, `awake`) and what is to be done once (`wake`, `sleep`).
    struct Step: Equatable {
        /// The curtain is up.
        var up = false
        /// The display is kept from sleeping by itself.
        var awake = false
        /// The display is woken.
        var wake = false
        /// The display is put to sleep, as it was before the curtain.
        var sleep = false
    }

    /// `up`: whether the curtain is up already. It goes up only where the screens sleep: nobody's goes
    /// black in front of them.
    static func next(_ now: Now, up: Bool) -> Step {
        guard now.attached, now.wanted, !now.locked, !now.hand, up || now.asleep else {
            return Step(sleep: up && !now.hand)
        }
        return Step(up: true, awake: true, wake: now.asleep)
    }

    /// What macOS says of a screen, and what is known of it.
    struct Screen: Equatable {
        var id: CGDirectDisplayID = 0
        /// A notebook's or an iMac's own panel.
        var builtIn = false
        /// Glasses: what somebody wears is not covered.
        var glasses = false
        /// Made by Spatiand (`MacScreens`), in this process or another.
        var spatiands = false
        /// It shows another screen's picture: that one is covered or is not, and this one with it.
        var mirrors = false
        /// A monitor that is plugged in: a framebuffer of this Mac's has its maker and its product.
        var plugged = false
    }

    /// **Whether a screen is one of this Mac's own, that somebody could look at.** By what speaks for it
    /// and not by what does not speak against it: its own panel, or a monitor whose EDID one of the Mac's
    /// framebuffers has read. The stand-in macOS has where there is no monitor ("unkn", "virt"), another
    /// program's virtual screen, a screen over the network and one behind a USB adapter have neither, and
    /// are left as they are.
    static func isOwn(_ screen: Screen) -> Bool {
        if screen.glasses || screen.spatiands || screen.mirrors { return false }
        return screen.builtIn || screen.plugged
    }

    /// **Whether an event is a hand's: whatever this program did not send.** What it does for the device
    /// goes to macOS with its mark (`spatiandEventMark`), and macOS writes the process that sent an event
    /// into it: 0 for a mouse or a keyboard. Another program's (Screen Sharing's, a tool's) is taken for a
    /// hand. `still`: a movement by nothing at all, which macOS may say as its screens change and no
    /// mouse does.
    static func isHand(sender: Int64, mark: Int64, me: Int64, still: Bool) -> Bool {
        mark != spatiandEventMark && sender != me && !still
    }
}

/// One cover. It is never the window that has the keys, nor the front one.
private final class CurtainWindow: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

/// On the main thread, but for `heard` and what is under `lock`.
final class Curtain {
    static let shared = Curtain()

    private(set) var isUp = false
    /// A hand is at this Mac: what it did ("a press"). Said once each time the curtain is up.
    var onHand: ((String) -> Void)?

    private var covers: [CGDirectDisplayID: CurtainWindow] = [:]
    /// The self-test's: every screen but the glasses, on a Mac that has none of its own.
    private var every = false
    private var screensHeard: NSObjectProtocol?
    private var said = ""

    /// The covers' numbers, for what reads the window server's lists. From any thread.
    static var numbers: Set<CGWindowID> {
        numbersLock.lock(); defer { numbersLock.unlock() }
        return numbersNow
    }
    private static let numbersLock = NSLock()
    private static var numbersNow: Set<CGWindowID> = []

    /// Up, or as it is laid now if it is up. Says whether it is: not where no hand could be seen.
    /// `watching`, `every`: the self-test's, which puts it up for two seconds without the one and may
    /// have it on every screen.
    @discardableResult
    func raise(watching: Bool = true, every: Bool = false) -> Bool {
        if isUp { lay(); return true }
        if watching, !watchHands() { return false }
        isUp = true
        self.every = every
        said = ""
        lock.lock()
        raising += 1
        upNow = true
        handHeard = false
        lock.unlock()
        // (A screen that comes, goes or changes its size while it is up.)
        screensHeard = NotificationCenter.default.addObserver(forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main) { [weak self] _ in
            self?.lay()
        }
        lay()
        return true
    }

    func lower() {
        guard isUp else { return }
        isUp = false
        if let screensHeard { NotificationCenter.default.removeObserver(screensHeard) }
        screensHeard = nil
        for window in covers.values { window.orderOut(nil); window.close() }
        covers = [:]
        noteNumbers()
        lock.lock()
        upNow = false
        lock.unlock()
        unwatchHands()
        print("curtain: gone from this Mac's screens")
    }

    /// A cover over each screen that is to have one, and none anywhere else.
    func lay() {
        guard isUp else { return }
        let all = Self.screens()
        let wanted = all.filter { every ? !$0.glasses : CurtainRule.isOwn($0) }.map(\.id)
        for (id, window) in covers where !wanted.contains(id) {
            window.orderOut(nil)
            window.close()
            covers[id] = nil
        }
        for id in wanted {
            let frame = GlassesScreen.appKitFrame(of: id)
            guard frame.width >= 1, frame.height >= 1 else { continue }
            let window = covers[id] ?? made(frame)
            covers[id] = window
            window.orderFrontRegardless()
            window.setFrame(frame, display: true)
        }
        noteNumbers()
        let now = "\(covers.count) of the \(all.count) screen(s) macOS has here"
        if now != said { said = now; print("curtain: over \(now)") }
    }

    private func made(_ frame: NSRect) -> CurtainWindow {
        let window = CurtainWindow(contentRect: frame, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.level = NSWindow.Level(rawValue: Int(CGShieldingWindowLevel()))
        window.backgroundColor = .black
        window.isOpaque = true
        window.hasShadow = false
        window.ignoresMouseEvents = true
        window.hidesOnDeactivate = false
        window.canHide = false
        window.animationBehavior = .none
        window.collectionBehavior = [.canJoinAllSpaces, .stationary, .ignoresCycle, .fullScreenAuxiliary]
        return window
    }

    private func noteNumbers() {
        // (0 or less is a window the window server does not have.)
        let now = Set(covers.values.map(\.windowNumber).filter { $0 > 0 }.map { CGWindowID($0) })
        Self.numbersLock.lock()
        Self.numbersNow = now
        Self.numbersLock.unlock()
    }

    /// Every screen macOS has here, those that sleep among them.
    static func screens() -> [CurtainRule.Screen] {
        var count: UInt32 = 0
        var ids = [CGDirectDisplayID](repeating: 0, count: 16)
        guard CGGetOnlineDisplayList(16, &ids, &count) == .success else { return [] }
        let made = MacScreens.virtualDisplay
        let plugged = GlassesScreen.plugged()
        return ids.prefix(Int(count)).map { id in
            let vendor = CGDisplayVendorNumber(id), product = CGDisplayModelNumber(id)
            var screen = CurtainRule.Screen(id: id)
            screen.builtIn = CGDisplayIsBuiltin(id) != 0
            screen.glasses = GlassesScreen.isGlasses(id)
            // (The numbers Spatiand gives its own: SPVirtualDisplay.m.)
            screen.spatiands = id == made || (vendor == 0xF0F0 && product == 0x0F10)
            screen.mirrors = CGDisplayMirrorsDisplay(id) != kCGNullDirectDisplay
            screen.plugged = vendor != 0 && plugged.contains { $0.vendor == vendor && $0.product == product }
            return screen
        }
    }

    // MARK: a hand at this Mac

    private let lock = NSLock()
    /// Under `lock`: the tap, whether the curtain is up and which time that is, and whether a hand was
    /// heard since it went up.
    private var tap: CFMachPort?
    private var upNow = false
    private var raising = 0
    private var handHeard = false
    private var tapSource: CFRunLoopSource?
    private var tapLoop: CFRunLoop?

    /// The room's own kind of tap (`RoomTap.install`), so by the permission that is in hand and with no
    /// question of macOS's; on a thread of its own, so that no event waits for the main one. It passes
    /// everything on as it came.
    private func watchHands() -> Bool {
        guard MacInput.allowed(ask: false) else { return false }
        var mask: CGEventMask = 0
        let types: [CGEventType] = [.mouseMoved, .leftMouseDown, .leftMouseUp, .leftMouseDragged, .rightMouseDown, .rightMouseUp,
                                    .rightMouseDragged, .otherMouseDown, .otherMouseUp, .otherMouseDragged, .scrollWheel,
                                    .keyDown, .keyUp, .flagsChanged]
        for type in types { mask |= 1 << CGEventMask(type.rawValue) }
        // (`shared` is there for as long as the program is.)
        let me = Unmanaged.passUnretained(self).toOpaque()
        guard let made = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap, options: .defaultTap,
                                           eventsOfInterest: mask, callback: { _, type, event, user in
            if let user { Unmanaged<Curtain>.fromOpaque(user).takeUnretainedValue().heard(type, event) }
            return Unmanaged.passUnretained(event)
        }, userInfo: me) else { return false }
        let source = CFMachPortCreateRunLoopSource(nil, made, 0)
        lock.lock()
        tap = made
        lock.unlock()
        tapSource = source
        let ready = DispatchSemaphore(value: 0)
        let thread = Thread { [self] in
            let loop = CFRunLoopGetCurrent()
            CFRunLoopAddSource(loop, source, .commonModes)
            tapLoop = loop
            ready.signal()
            CFRunLoopRun()
        }
        thread.name = "spatiand.curtain"
        thread.qualityOfService = .userInteractive
        thread.start()
        ready.wait()
        CGEvent.tapEnable(tap: made, enable: true)
        guard CGEvent.tapIsEnabled(tap: made) else {
            unwatchHands()
            return false
        }
        MacInput.leaveHandsHeard()
        return true
    }

    private func unwatchHands() {
        lock.lock()
        let was = tap
        tap = nil
        lock.unlock()
        if let was { CGEvent.tapEnable(tap: was, enable: false) }
        if let tapSource, let tapLoop { CFRunLoopRemoveSource(tapLoop, tapSource, .commonModes) }
        if let tapLoop { CFRunLoopStop(tapLoop) }
        if let was { CFMachPortInvalidate(was) }
        tapSource = nil
        tapLoop = nil
    }

    /// On the tap's thread.
    private func heard(_ type: CGEventType, _ event: CGEvent) {
        if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
            lock.lock()
            let now = tap
            lock.unlock()
            guard let now else { return }
            CGEvent.tapEnable(tap: now, enable: true)
            // Off for good, a hand would not be seen: as though there were one.
            if !CGEvent.tapIsEnabled(tap: now) { hand("one that macOS lets nobody see any more") }
            return
        }
        let still = type == .mouseMoved && event.getIntegerValueField(.mouseEventDeltaX) == 0 && event.getIntegerValueField(.mouseEventDeltaY) == 0
        guard CurtainRule.isHand(sender: event.getIntegerValueField(.eventSourceUnixProcessID), mark: event.getIntegerValueField(.eventSourceUserData),
                                 me: Int64(ProcessInfo.processInfo.processIdentifier), still: still) else { return }
        let sender = event.getIntegerValueField(.eventSourceUnixProcessID)
        let what: String
        switch type {
        case .keyDown, .keyUp, .flagsChanged: what = "a key"
        case .scrollWheel: what = "a scroll"
        case .mouseMoved: what = "a movement"
        default: what = "a press"
        }
        hand(sender == 0 ? what : what + " sent by process \(sender)")
    }

    /// The first since the curtain went up takes it away. On the tap's thread.
    private func hand(_ what: String) {
        lock.lock()
        let first = upNow && !handHeard
        if first { handHeard = true }
        let time = raising
        lock.unlock()
        guard first else { return }
        DispatchQueue.main.async { [self] in
            guard isUp else { return }
            onHand?(what)
            // (Whatever became of that.)
            lower()
        }
        // **A Spatiand that has stopped answering cannot take its windows away**, and whoever is at this Mac
        // sees black. Ended, it has none. Looked at this once, ten seconds after a hand.
        DispatchQueue.global(qos: .userInteractive).asyncAfter(deadline: .now() + 10) { [self] in
            lock.lock()
            let stuck = upNow && raising == time
            lock.unlock()
            guard stuck else { return }
            fputs("curtain: somebody is at this Mac and Spatiand has not answered for ten seconds; it ends, and the black with it\n", stderr)
            _exit(1)
        }
    }
}

/// `Spatiand --selftest-curtain [--every]`: which screens macOS has here and which of them are this Mac's
/// own; then the curtain, up for two seconds with nothing woken or put to sleep, looked for in the window
/// server's own list, and gone. Meanwhile a covered screen is captured, where macOS lets this program and
/// the screens are awake: nobody can look, and a picture that is not black says it for them. `--every` covers every screen but the glasses, for a Mac with no monitor,
/// on which there is otherwise nothing to see it on.
enum CurtainTest {
    private static var failures = 0
    private static var capture: MacCapture?
    /// Pictures that came of the covered screen, and those with something on them; under `seen`.
    private static let seen = NSLock()
    private static var pictures = 0
    private static var lit = 0

    private static func expect(_ what: String, _ ok: Bool) {
        print((ok ? "ok    " : "FAIL  ") + what)
        if !ok { failures += 1 }
    }

    static func run(every: Bool) {
        let asleep = CGDisplayIsAsleep(CGMainDisplayID()) != 0
        let screens = Curtain.screens()
        let covered = screens.filter { every ? !$0.glasses : CurtainRule.isOwn($0) }
        print("curtain: \(screens.count) screen(s), the main one \(asleep ? "asleep" : "awake")")
        for screen in screens { describe(screen, covered: covered.contains(screen)) }
        print("  a hand could \(MacInput.allowed(ask: false) ? "" : "NOT ")be seen (Accessibility); the setting is \(Settings.darkScreens ? "on" : "off")")
        if covered.isEmpty { print("  nothing here is to be covered; --every puts a cover on each screen but the glasses") }

        Curtain.shared.raise(watching: false, every: every)
        if let screen = covered.first, !asleep, MacWindows.allowed(ask: false) { look(at: screen.id) }
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) {
            let there = found()
            for screen in covered {
                let its = there.filter { same($0.frame, CGDisplayBounds(screen.id)) }
                expect("screen \(screen.id) has one cover, all over it, at the shield's level (found \(its.count))", its.count == 1)
            }
            expect("as many covers as screens to cover: \(there.count) of \(covered.count)", there.count == covered.count)
            expect("each known by its number", Set(there.map(\.id)) == Curtain.numbers)
            let numbers = Curtain.numbers
            expect("and none in what the host reads of the screen", !MacWindows.onScreen().contains { numbers.contains($0.id) })
            sayPictures()
            capture?.invalidate()
            Curtain.shared.lower()
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                expect("taken down, none is left", found().isEmpty && Curtain.numbers.isEmpty)
                print(failures == 0 ? "curtain: ok" : "curtain: \(failures) FAILED")
                exit(failures == 0 ? 0 : 1)
            }
        }
    }

    private static func describe(_ screen: CurtainRule.Screen, covered: Bool) {
        let bounds = CGDisplayBounds(screen.id)
        let maker = String(CGDisplayVendorNumber(screen.id), radix: 16), product = String(CGDisplayModelNumber(screen.id), radix: 16)
        var what: [String] = []
        if screen.builtIn { what.append("built in") }
        if screen.plugged { what.append("a monitor plugged in") }
        if screen.glasses { what.append("glasses") }
        if screen.spatiands { what.append("made by Spatiand") }
        if screen.mirrors { what.append("a mirror of another") }
        if what.isEmpty { what.append("nothing says that it is a monitor") }
        print("  screen \(screen.id): \(Int(bounds.width))x\(Int(bounds.height)) at \(Int(bounds.minX)),\(Int(bounds.minY)), maker \(maker), product \(product)")
        print("    " + what.joined(separator: ", ") + (CurtainRule.isOwn(screen) ? ": this Mac's own" : ": not this Mac's own") + (covered ? ", to be covered" : ", left as it is"))
    }

    /// This program's windows at the shield's level, as the window server has them.
    private static func found() -> [MacWindows.OnScreen] {
        let me = ProcessInfo.processInfo.processIdentifier, level = Int(CGShieldingWindowLevel())
        return MacWindows.onScreen(withCurtain: true).filter { $0.pid == me && $0.layer == level }
    }

    /// The same place and size, to a point.
    private static func same(_ a: CGRect, _ b: CGRect) -> Bool {
        a.insetBy(dx: -1, dy: -1).contains(b) && b.insetBy(dx: -1, dy: -1).contains(a)
    }

    /// Pictures of a covered screen, as a device is sent them (`MacCapture`).
    private static func look(at display: CGDirectDisplayID) {
        let info = MacWindowInfo(windowID: MacScreens.windowID(for: display), pid: 0, bundle: MacScreens.bundle, app: "Screen",
                                 title: "under the curtain", frame: CGDisplayBounds(display), display: display)
        let made = MacCapture(info)
        made.onFrame = { pixels, _ in
            let some = CurtainTest.isLit(pixels)
            seen.lock()
            pictures += 1
            if some { lit += 1 }
            seen.unlock()
        }
        capture = made
        Task {
            do { try await made.start() } catch { print("  the screen could not be captured: \(error)") }
        }
    }

    private static func sayPictures() {
        seen.lock()
        let all = pictures, some = lit
        seen.unlock()
        if capture == nil {
            print("  not tried: the capture of a whole screen (none is covered, or the screens sleep, or Screen Recording is not allowed here)")
        } else if all == 0 {
            print("  not tried: the capture of a whole screen gave no picture in two seconds")
        } else {
            expect("a whole screen's picture is without the curtain: \(some) of \(all) not black (a desktop that is all black would fail this too)", some > 0)
        }
    }

    /// Whether a picture has more on it than black and the pointer, which shows on the curtain too.
    /// (Four bytes a pixel, blue first.)
    private static func isLit(_ pixels: CVPixelBuffer) -> Bool {
        CVPixelBufferLockBaseAddress(pixels, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(pixels, .readOnly) }
        guard let base = CVPixelBufferGetBaseAddress(pixels) else { return false }
        let bytes = base.assumingMemoryBound(to: UInt8.self)
        let width = CVPixelBufferGetWidth(pixels), height = CVPixelBufferGetHeight(pixels), row = CVPixelBufferGetBytesPerRow(pixels)
        var some = 0
        for y in stride(from: 4, to: height, by: 16) {
            for x in stride(from: 4, to: width, by: 16) {
                let at = y * row + x * 4
                if bytes[at] > 24 || bytes[at + 1] > 24 || bytes[at + 2] > 24 { some += 1 }
            }
        }
        return some > 40
    }
}
