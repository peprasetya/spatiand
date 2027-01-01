//  MacInput.swift — clicks, wheel and keys, posted at a Mac window that is in the room.
//
//  The buddy's pointer is virtual, so a click on a Mac window has to be made for it: a mouse event
//  at the right place in the window, posted at the application that owns it. Posting to the
//  application's process, and naming the window the event is for, means it needs neither the
//  window to be in front nor the real pointer to be anywhere near -- which matters, because the
//  real pointer is frozen under Spatiand's own input window.
//
//  Posting events needs the Accessibility permission, which macOS asks for the first time.

import ApplicationServices
import AppKit

enum MacInput {
    /// Whether this app may post events, asking if it may not.
    static func allowed(ask: Bool) -> Bool {
        let options = [kAXTrustedCheckOptionPrompt.takeUnretainedValue(): ask] as CFDictionary
        return AXIsProcessTrustedWithOptions(options)
    }

    private static let source = CGEventSource(stateID: .privateState)
    /// **A hand at this Mac is heard while a device uses it.** For a quarter of a second after an event is
    /// posted, or the pointer put somewhere, macOS may hold back what the Mac's own mouse and keys say
    /// (`RoomTap.hold`); a device's pointer is posted many times a second, and a hand was then not to be
    /// seen at all. For what is posted from here on.
    static func leaveHandsHeard() {
        real.async {
            source?.localEventsSuppressionInterval = 0
            CGEventSource(stateID: .combinedSessionState)?.localEventsSuppressionInterval = 0
        }
    }
    // The fields that say which window a mouse event is for. Not in the public header; the same
    // numbers every tool that clicks in a background window uses.
    private static let windowUnderPointer = CGEventField(rawValue: 91)!
    private static let windowThatCanHandle = CGEventField(rawValue: 92)!

    /// **What is made up here says itself which modifiers are held, and above all that none is.** An event that does not
    /// has those macOS counts as held for its source, and a key posted with Shift can leave that one held there (what the
    /// room's keys met on 2026-12-05: `RoomWindows.keyFlags`). A device's every click here was a Shift-click, a list
    /// selected from one row to the next, and nothing at this Mac ended it, neither its own keyboard nor the program
    /// started again (2027-01-01): a source of one's own hears of neither. `--selftest-local --with-a-capital` says whether macOS does so.
    static func mouseEvent(_ type: CGEventType, button: CGMouseButton, at point: CGPoint, clicks: Int, flags: CGEventFlags) -> CGEvent? {
        guard let event = CGEvent(mouseEventSource: source, mouseType: type, mouseCursorPosition: point, mouseButton: button) else { return nil }
        event.flags = flags
        event.setIntegerValueField(.mouseEventClickState, value: Int64(max(1, clicks)))
        return event
    }

    /// The same of the wheel, in pixels.
    static func wheelEvent(dx: Int32, dy: Int32, at point: CGPoint) -> CGEvent? {
        guard let event = CGEvent(scrollWheelEvent2Source: source, units: .pixel, wheelCount: 2, wheel1: dy, wheel2: dx, wheel3: 0) else { return nil }
        event.flags = []
        event.location = point
        return event
    }

    /// What macOS counts as held for what is made up here: for `--selftest-local --with-a-capital`, which says it.
    static var heldByMacOS: CGEventFlags { CGEvent(source: source)?.flags ?? [] }

    private static func address(_ event: CGEvent, window: CGWindowID, pid: pid_t) {
        event.setIntegerValueField(windowUnderPointer, value: Int64(window))
        event.setIntegerValueField(windowThatCanHandle, value: Int64(window))
        event.postToPid(pid)
    }

    // MARK: the real pointer, for a Mac that is being used from somewhere else

    /// What is done to a window from another device is done in order, off the thread it arrives on:
    /// an application is waited for, briefly, when it is brought forward.
    static let real = DispatchQueue(label: "spatiand.macinput.real", qos: .userInteractive)

    /// The pointer's newest movement, not posted yet. Only the newest matters: held up for any
    /// reason, movements must not queue, with every press and scroll waiting behind them and the
    /// real pointer being replayed long after the thumb has gone.
    private static let moveLock = NSLock()
    private static var move: (() -> Void)?

    static func moved(_ post: @escaping () -> Void) {
        moveLock.lock()
        let queued = move != nil
        move = post
        moveLock.unlock()
        if !queued { real.async { takeMove()?() } }
    }

    /// What has not been posted, for a press to post first and in its turn.
    static func takeMove() -> (() -> Void)? {
        moveLock.lock()
        defer { moveLock.unlock() }
        let post = move
        move = nil
        return post
    }

    /// The window on top at a point of the Mac's screen, and whose it is: among ordinary windows
    /// and whatever `pid` has up. (The system's own see-through sheets are over everything; and
    /// Spatiand's own windows are passed over, but for its own: its settings, used from a device. The
    /// curtain over this Mac's screens is over those too, and presses go through it.)
    static func top(at p: CGPoint, for pid: pid_t) -> (pid: pid_t, id: CGWindowID)? {
        let mine = ProcessInfo.processInfo.processIdentifier
        let curtain = Curtain.numbers
        for window in (CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]]) ?? [] {
            guard let owner = window[kCGWindowOwnerPID as String] as? pid_t, owner != mine || owner == pid,
                  let number = window[kCGWindowNumber as String] as? CGWindowID, !curtain.contains(number),
                  owner == pid || (window[kCGWindowLayer as String] as? Int ?? 0) == 0,
                  (window[kCGWindowAlpha as String] as? Double ?? 1) > 0.01,
                  let bounds = window[kCGWindowBounds as String] as? NSDictionary, let frame = CGRect(dictionaryRepresentation: bounds),
                  frame.contains(p) else { continue }
            return (owner, number)
        }
        return nil
    }

    /// Have the window be what is under `p` on the Mac's screen, and its application the active
    /// one -- unless what is there already is something the application has put up itself, a
    /// list or a bubble, which bringing the window forward would close. `others` are the
    /// application's windows in their own right.
    static func bringForward(_ info: MacWindowInfo, at p: CGPoint, others: Set<CGWindowID>) {
        let app = NSRunningApplication(processIdentifier: info.pid)
        if let top = top(at: p, for: info.pid), top.pid == info.pid, top.id == info.windowID || !others.contains(top.id) {
            // Nothing to bring.
        } else if let ax = MacWindows.axWindow(info) {
            AXUIElementPerformAction(ax, kAXRaiseAction as CFString)
            AXUIElementSetAttributeValue(ax, kAXMainAttribute as CFString, kCFBooleanTrue)
        }
        if app?.isActive != true {
            app?.activate(options: [])
            let deadline = Date().addingTimeInterval(0.25)
            while app?.isActive != true, Date() < deadline { usleep(5_000) }
        }
    }

    /// **A press as the Mac's own mouse makes it**: the real pointer put there, and the event
    /// given to the system and not to the application. Addressed to an application in the
    /// background, a press is taken by some and ignored by others -- anything drawn by a
    /// browser's engine among them, which is a great many applications.
    /// `flags`: the modifiers held where it was pressed, which only the event can say here.
    static func realMouse(_ type: CGEventType, button: CGMouseButton, at point: CGPoint, clicks: Int, flags: CGEventFlags = []) {
        // A press is where it is said to be, at once. A movement carries the pointer by itself, and
        // the warp waits on the window server: as long as 65 ms, for each of a pad's 72 a second.
        if ![.mouseMoved, .leftMouseDragged, .rightMouseDragged, .otherMouseDragged].contains(type) {
            CGWarpMouseCursorPosition(point)
        }
        guard let event = mouseEvent(type, button: button, at: point, clicks: clicks, flags: flags) else { return }
        event.setIntegerValueField(.eventSourceUserData, value: spatiandEventMark)
        event.post(tap: .cghidEventTap)
    }

    /// The wheel, where the real pointer is put: which is where the system scrolls.
    static func realScroll(dx: Int32, dy: Int32, at point: CGPoint) {
        CGWarpMouseCursorPosition(point)
        guard let event = wheelEvent(dx: dx, dy: dy, at: point) else { return }
        event.setIntegerValueField(.eventSourceUserData, value: spatiandEventMark)
        event.post(tap: .cghidEventTap)
    }

    /// A pad's scroll as a trackpad's, where the real pointer is: continuous, exact to the point,
    /// in phases (began, changed, ended) so an application scrolls it as it scrolls a trackpad
    /// rather than animating a wheel notch for each, and carried on by momentum when the
    /// finger leaves. `dx`/`dy` in points, positive moving the content up and left.
    static let pad = PadScroll()

    /// What rounding to whole points has kept back of a gesture so far, carried into its next event.
    private static var scrollCarry = (x: 0.0, y: 0.0)

    /// The wheel, where the real pointer is put, as one event of a gesture. Put there once, as the
    /// gesture begins: the system's call waits for the window server, as long as 65 ms measured
    /// with windows being captured, and once for each of a pad's 72 events a second it held the
    /// host to 45, the rest queueing up to be scrolled ten seconds after the thumb had gone, the
    /// server too busy for the pictures to come smoothly. A trackpad's pointer does not move
    /// under a gesture either, and an application keeps a gesture to what it began on.
    static func realScroll(dx: Double, dy: Double, at point: CGPoint, phase: Int64, momentum: Int64) {
        if phase == 1 { CGWarpMouseCursorPosition(point) }
        // Whole points, the remainder carried: a slow swipe on a Deck's pad is under half a point
        // an event, and rounded on its own each came to nothing -- the page hardly moved.
        if phase == 1 || momentum == 1 { scrollCarry = (0, 0) }
        let x = dx + scrollCarry.x, y = dy + scrollCarry.y
        let px = x.rounded(), py = y.rounded()
        scrollCarry = (x - px, y - py)
        guard let event = wheelEvent(dx: Int32(px), dy: Int32(py), at: point) else { return }
        event.setIntegerValueField(.scrollWheelEventIsContinuous, value: 1)
        event.setIntegerValueField(.scrollWheelEventPointDeltaAxis1, value: Int64(py))
        event.setIntegerValueField(.scrollWheelEventPointDeltaAxis2, value: Int64(px))
        event.setDoubleValueField(.scrollWheelEventFixedPtDeltaAxis1, value: py)
        event.setDoubleValueField(.scrollWheelEventFixedPtDeltaAxis2, value: px)
        event.setIntegerValueField(.scrollWheelEventScrollPhase, value: phase)
        event.setIntegerValueField(.scrollWheelEventMomentumPhase, value: momentum)
        event.setIntegerValueField(.eventSourceUserData, value: spatiandEventMark)
        event.post(tap: .cghidEventTap)
    }

    /// A mouse event at `point` (the global space, points) for a window.
    static func mouse(_ type: CGEventType, button: CGMouseButton, at point: CGPoint, clicks: Int, window: CGWindowID, pid: pid_t) {
        guard let event = mouseEvent(type, button: button, at: point, clicks: clicks, flags: []) else { return }
        address(event, window: window, pid: pid)
    }

    /// The wheel, in pixels: vertical then horizontal.
    static func scroll(dx: Int32, dy: Int32, at point: CGPoint, window: CGWindowID, pid: pid_t) {
        guard let event = wheelEvent(dx: dx, dy: dy, at: point) else { return }
        address(event, window: window, pid: pid)
    }

    /// A key, as the Mac itself reported it: its code and the modifiers held.
    static func key(_ event: NSEvent, down: Bool, pid: pid_t) {
        key(code: event.keyCode, flags: event.modifierFlags, down: down, pid: pid)
    }

    /// To an application, or with no application named to the system, which gives it to whichever has the keys.
    /// `isRepeat`: a key held down, said again as a keyboard's is.
    static func key(code: UInt16, flags: NSEvent.ModifierFlags, down: Bool, pid: pid_t?, isRepeat: Bool = false) {
        guard let cg = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(code), keyDown: down) else { return }
        cg.flags = CGEventFlags(rawValue: UInt64(flags.rawValue) & 0xFFFF_0000)
        if isRepeat { cg.setIntegerValueField(.keyboardEventAutorepeat, value: 1) }
        if let pid { cg.postToPid(pid) } else {
            cg.setIntegerValueField(.eventSourceUserData, value: spatiandEventMark)
            cg.post(tap: .cghidEventTap)
        }
    }

    /// A modifier key going down or up on its own.
    static func modifier(_ event: NSEvent, pid: pid_t) {
        guard let cg = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(event.keyCode), keyDown: true) else { return }
        cg.type = .flagsChanged
        cg.flags = CGEventFlags(rawValue: UInt64(event.modifierFlags.rawValue) & 0xFFFF_0000)
        cg.postToPid(pid)
    }
}


/// One pad's scroll gesture, replayed as a trackpad's (see `MacInput.pad`). Everything on
/// `MacInput.real`, the queue the host's input is posted on.
final class PadScroll {
    // CGScrollPhase and CGMomentumScrollPhase.
    private static let began: Int64 = 1, changed: Int64 = 2, ended: Int64 = 4
    private static let glideBegin: Int64 = 1, glideOn: Int64 = 2, glideEnd: Int64 = 3

    private var going = false
    /// Where the gesture began, and the window: what it scrolls until it ends.
    private var point = CGPoint.zero
    private var window: CGWindowID = 0
    private var last = Date.distantPast
    /// What the session has said and is not posted yet. Each event posted takes in all that has
    /// arrived, so that a host held up for any reason catches up at once, and a scroll is never
    /// replayed after the thumb has gone.
    private let waitingLock = NSLock()
    private var waiting = (x: 0.0, y: 0.0)
    /// Points a second, smoothed over the last movements: what momentum starts from.
    private var velocity = (x: 0.0, y: 0.0)
    /// How much further a swipe goes the faster it is: a trackpad's events reach an application
    /// with the system's acceleration already in them, and a posted event gets none, while a
    /// Deck's pad is a third as long as a trackpad. As sent, a pad's half-width is 260 points, a
    /// slow tenth of a window; a thumb's ordinary swipe does about 400 points a second, here two
    /// and a half times as far, and its fastest four times.
    private var gain: Double { min(4, 1 + hypot(velocity.x, velocity.y) / 250) }
    private var glide: DispatchSourceTimer?
    /// No word of the finger leaving for this long, and the gesture is over without momentum.
    private var quiet: DispatchWorkItem?

    /// A movement of the pad, on the thread the session is heard on; `moved`, on `MacInput.real`, posts it.
    func heard(dx: Double, dy: Double) {
        waitingLock.lock()
        waiting = (waiting.x + dx, waiting.y + dy)
        waitingLock.unlock()
    }

    func moved(at point: CGPoint, window: CGWindowID) {
        waitingLock.lock()
        let (dx, dy) = waiting
        waiting = (0, 0)
        waitingLock.unlock()
        // Posted already, with an earlier one.
        guard dx != 0 || dy != 0 else { return }
        if going && window != self.window { end(carryOn: false) }
        stopGlide()
        let now = Date()
        let dt = now.timeIntervalSince(last)
        if going && dt > 0 && dt < 0.1 {
            let k = min(1, dt / 0.05)
            velocity = (velocity.x + (dx / dt - velocity.x) * k, velocity.y + (dy / dt - velocity.y) * k)
        } else {
            velocity = (0, 0)
        }
        last = now
        if !going { self.point = point; self.window = window }
        MacInput.realScroll(dx: dx * gain, dy: dy * gain, at: self.point, phase: going ? Self.changed : Self.began, momentum: 0)
        going = true
        quiet?.cancel()
        let end = DispatchWorkItem { [weak self] in self?.end(carryOn: false) }
        quiet = end
        MacInput.real.asyncAfter(deadline: .now() + 0.25, execute: end)
    }

    /// The finger has left the pad.
    func stopped() {
        end(carryOn: true)
    }

    private func end(carryOn: Bool) {
        quiet?.cancel()
        quiet = nil
        guard going else { return }
        going = false
        MacInput.realScroll(dx: 0, dy: 0, at: point, phase: Self.ended, momentum: 0)
        // A finger that had stopped before it left leaves the page where it is.
        let fresh = Date().timeIntervalSince(last) < 0.08
        guard carryOn, fresh, hypot(velocity.x, velocity.y) > 120 else { return }
        var v = (x: velocity.x * gain, y: velocity.y * gain)
        var first = true
        let timer = DispatchSource.makeTimerSource(queue: MacInput.real)
        timer.schedule(deadline: .now(), repeating: .milliseconds(16))
        timer.setEventHandler { [weak self] in
            guard let self else { return }
            // As a trackpad's: a little slower each frame, until it is too slow to see.
            v = (v.x * 0.95, v.y * 0.95)
            if hypot(v.x, v.y) < 20 {
                MacInput.realScroll(dx: 0, dy: 0, at: self.point, phase: 0, momentum: Self.glideEnd)
                self.stopGlide()
                return
            }
            MacInput.realScroll(dx: v.x * 0.016, dy: v.y * 0.016, at: self.point, phase: 0, momentum: first ? Self.glideBegin : Self.glideOn)
            first = false
        }
        glide = timer
        timer.resume()
    }

    private func stopGlide() {
        glide?.cancel()
        glide = nil
    }
}
