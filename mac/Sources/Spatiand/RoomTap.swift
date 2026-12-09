//  RoomTap.swift — this Mac's mouse, trackpad and keyboard, taken for the room.
//
//  While the wearer is in the room the Mac's own screen is out of sight, so its pointer and keys
//  are the room's: one event tap takes every mouse, wheel and key event before any application
//  sees it and hands it to the compositor (`sp_pointer`, `sp_key`), which decides what it was
//  for -- a menu, a window's title bar, a host's application, or a window of this Mac's own, in
//  which case it comes back and `RoomWindows` posts it at that window.
//
//  One chord always gets through: Control-Option-G switches between the two worlds, so the mouse
//  can be given back to the Mac's own screen and taken again without reaching for a menu that
//  cannot be seen. Needs the Accessibility permission, which posting to a window needs anyway.

import AppKit
import CSpatiand

/// What marks an event as posted by Spatiand itself: the tap lets these through.
let spatiandEventMark: Int64 = 0x5350_4154

// How an application that is not in front hides the pointer: the window server lets a connection
// that has said so set the cursor from the background. Not in any header; what every tool that
// hides the pointer for a presentation or a game streamed elsewhere does.
@_silgen_name("_CGSDefaultConnection")
private func _CGSDefaultConnection() -> Int32
@_silgen_name("CGSSetConnectionProperty")
private func CGSSetConnectionProperty(_ connection: Int32, _ target: Int32, _ key: CFString, _ value: CFTypeRef) -> Int32

/// A trackpad's fingers at one moment: from the trackpad itself (MultitouchSupport, on the
/// pointer's thread) or, where that is not to be had, from the gestures macOS makes of them.
struct Fingers {
    struct Finger {
        let id: Int
        /// Across and up the pad, from 0 to 1.
        let x: Double, y: Double
        /// Resting on the pad rather than moving on it (macOS's say; the raw frames do not tell).
        let resting: Bool
        let ended: Bool
    }
    var all: [Finger]
    /// The pad's size in points (1/72 inch), as AppKit gives a touch's device size.
    var size: CGSize
    /// When (uptime, s).
    var at: Double
}

final class RoomTap {
    static let shared = RoomTap()
    private var cursorHidden = false
    private var lastToggle = Date.distantPast

    /// The Mac's own pointer, out of sight while the room has the mouse: it still moves under
    /// the hand, over the Mac's screen and onto the glasses' picture, pointing at nothing.
    private func hideCursor(_ hide: Bool) {
        guard hide != cursorHidden else { return }
        cursorHidden = hide
        if hide {
            _ = CGSSetConnectionProperty(_CGSDefaultConnection(), _CGSDefaultConnection(), "SetsCursorInBackground" as CFString, kCFBooleanTrue)
            CGDisplayHideCursor(CGMainDisplayID())
        } else {
            CGDisplayShowCursor(CGMainDisplayID())
        }
    }

    private var tap: CFMachPort?
    private var source: CFRunLoopSource?
    /// The run loop of the thread the tap is heard on. **The tap is heard on a thread of its own**,
    /// at the highest priority, and not on the main thread: the main thread draws, scans windows
    /// and does the room's other work, and every event waited behind that -- a pointer half a
    /// second behind the hand. Everything `handle` touches is safe from there: the room hears of
    /// it through locks and queues, and the glide's timer runs on this thread's loop too.
    private var tapLoop: CFRunLoop?

    private final class LoopBox { var loop: CFRunLoop? }
    private static func startTapThread() -> CFRunLoop {
        let box = LoopBox()
        let ready = DispatchSemaphore(value: 0)
        let thread = Thread {
            box.loop = CFRunLoopGetCurrent()
            // **Real-time**, as the window server's own pointer is: 2 ms of every 8, run within 6
            // of being woken, ahead of everything of ordinary priority however busy the Mac is.
            // A pointer behind the hand is what a busy Mac felt like.
            let realtime = sp_thread_realtime(8_333_333, 2_000_000, 6_000_000)
            print("input: the pointer's thread is \(realtime ? "real-time" : "at the highest ordinary priority (real-time refused)")")
            // Something to wait on, or the loop would return at once.
            var context = CFRunLoopSourceContext()
            if let keep = CFRunLoopSourceCreate(nil, 0, &context) { CFRunLoopAddSource(box.loop, keep, .commonModes) }
            ready.signal()
            CFRunLoopRun()
        }
        thread.name = "spatiand.pointer"
        thread.qualityOfService = .userInteractive
        thread.threadPriority = 1.0
        thread.start()
        ready.wait()
        return box.loop!
    }
    /// Whether the room has the pointer and keys now.
    private(set) var holding = false
    /// The keys the room has been told are down, as it was told them: let go when the keyboard
    /// is given back to the Mac, which hears their releases from then on and the room never.
    /// (Control and Option always, after Control-Option-G: the room's applications had them
    /// held, and the first letters typed on coming back by the menu were shortcuts.)
    private var keysDown = Set<UInt16>()
    private let keysLock = NSLock()

    /// A key to the room, remembered while it is down. A release is told only of a key the room
    /// has down: one let go already (`letGoOfWhatIsUp`), or pressed before the room had the keys,
    /// is not the room's to hear twice or bare.
    private func key(_ code: UInt16, _ down: Bool) {
        let code = KeyMap.place(code)
        keysLock.lock()
        let tell = down || keysDown.contains(code)
        if down { keysDown.insert(code) } else { keysDown.remove(code) }
        keysLock.unlock()
        if tell { sp_key(code, down) }
    }

    /// What the room has down and the keyboard itself has not, let go in the room. A release the
    /// tap never heard -- macOS turns it off for a moment when it is slow, and keeps every key
    /// from it while a password field has secure input -- left that key down in the room for
    /// good: a Control, Option or Shift held on every key of every window, the on-screen
    /// keyboard's and dictation's too (2026-12-05: "the modifier keys is sim press"; macOS's own
    /// state had none down). The keyboard's own state is the hardware's, which no tap stands in
    /// front of. Looked at when the room takes the keys, when the tap is back, and on the room's
    /// own events while a key is down, at most once a second (`lookAtKeysOnEvent`): a stuck key
    /// matters only at the next input, and no input reaches the room without an event here.
    private func letGoOfWhatIsUp(_ why: String) {
        keysLock.lock()
        // `keysDown` has the keys as placed for this keyboard; placing is a swap, so placing
        // again gives the key the hardware has.
        let up = keysDown.filter { !CGEventSource.keyState(.hidSystemState, key: CGKeyCode(KeyMap.place($0))) }
        keysDown.subtract(up)
        for code in up {
            switch KeyMap.place(code) {
            case 0x38, 0x3C: flagsNow.remove(.maskShift)
            case 0x3B, 0x3E: flagsNow.remove(.maskControl)
            case 0x3A, 0x3D: flagsNow.remove(.maskAlternate)
            case 0x37, 0x36: flagsNow.remove(.maskCommand)
            default: break
            }
        }
        keysLock.unlock()
        for code in up { sp_key(code, false) }
        if !up.isEmpty { print("input: \(up.count) key(s) down in the room but not on the keyboard let go (\(why)): \(up.sorted())") }
    }
    /// When the keys were last looked at on an event (uptime, s; the tap's thread only).
    private var keysLookedAt = 0.0
    /// The look at what is down (`letGoOfWhatIsUp`), on an event the tap hears anyway, at most
    /// once a second and only while the room has a key down. It was a timer firing every second
    /// for as long as the room had the keys (the owner, 2026-12-08: checks ride on events, never
    /// a timer of their own). A release missed under secure input is still caught at the next
    /// pointer movement, which the tap hears even then.
    private func lookAtKeysOnEvent() {
        let now = Self.uptime
        guard now - keysLookedAt >= 1 else { return }
        keysLock.lock()
        let any = !keysDown.isEmpty
        keysLock.unlock()
        guard any else { return }
        keysLookedAt = now
        letGoOfWhatIsUp("the keyboard has them up")
    }
    private var buttons: Int32 = 0
    /// The modifier keys that are down, as the last real key event said -- heard whoever has the
    /// keys: heard only while the room had them, a Control-Option-G back to the Mac left Control
    /// and Option in it, and on every key the room typed into a Mac window after (2026-12-05).
    var flags: CGEventFlags {
        keysLock.lock(); defer { keysLock.unlock() }
        return flagsNow
    }
    private var flagsNow: CGEventFlags = []
    /// Said, on the main thread, when the room takes or gives back the pointer.
    var onChange: (() -> Void)?
    /// A key that is being held down and repeating, for a window of this Mac's that has the keys.
    var onRepeat: ((UInt16) -> Void)?
    /// Whether the room's pointer is inside one of this Mac's own windows, whose real window the
    /// Mac's real pointer is then over: scrolling and pinching there are left to macOS, which
    /// delivers them to that window as it would have -- momentum, phases, smart zoom and all.
    var overMacWindow: () -> Bool = { false }

    // **One finger on the trackpad moves the room's pointer by itself.** What macOS says the
    // cursor moved was spoiled by every put of the cursor -- a click, a window raised, the cursor
    // caught up with the pointer -- and no filter caught all of it: the pointer still jumped. The
    // fingers' own positions are not touched by any put, so they drive the pointer, and the
    // cursor is only ever put where Spatiand wants it.
    /// The finger moving the pointer, and where it was last, in the pad's points.
    private var steering: (id: Int, x: Double, y: Double, at: Double)?
    /// When a finger last moved the pointer (event time, s): the cursor's own movements then are not the room's.
    private var steeredAt: Double = 0
    /// How far macOS moves the cursor for a finger's travel, by the finger's speed: learnt as the
    /// hand moves, so the pointer goes as far as the Mac's tracking speed would have taken it.
    /// Per speed band, from slow (under 20 points a second) up, doubling.
    private var gains: [Double] = Array(repeating: 1.6, count: 8)
    /// What has been measured towards the next lesson: the finger's travel and the cursor's, since `since`.
    private var lesson = (finger: 0.0, cursor: 0.0, since: 0.0, spoiled: false)

    private static func band(_ speed: Double) -> Int { max(0, min(7, Int(log2(max(speed, 1) / 20)) + 1)) }
    private func gain(_ speed: Double) -> Double {
        // Between the bands' middles, not a step at each edge.
        let f = max(0, min(7, log2(max(speed, 1) / 20) + 0.5))
        let lo = Int(f), hi = min(7, lo + 1)
        return gains[lo] + (gains[hi] - gains[lo]) * (f - Double(lo))
    }

    /// A finger's travel since the last, in the pad's points, or nil when no one finger is moving the pointer.
    private func steer(_ frame: Fingers, _ live: [Fingers.Finger]) -> (dx: Double, dy: Double)? {
        // One finger; or, with the button pressed, the finger that is not the one pressing it.
        guard live.count == 1 || (live.count == 2 && buttons != 0) else { steering = nil; return nil }
        let size = frame.size
        let now = frame.at
        var best: (Fingers.Finger, Double, Double)?
        for t in live {
            let x = t.x * Double(size.width), y = (1 - t.y) * Double(size.height)
            if steering?.id == t.id { return moved(t.id, x, y, now) }
            if best == nil { best = (t, x, y) }
        }
        if let (t, x, y) = best { steering = (t.id, x, y, now) }
        return nil
    }

    private func moved(_ id: Int, _ x: Double, _ y: Double, _ now: Double) -> (dx: Double, dy: Double)? {
        guard let was = steering else { return nil }
        steering = (id, x, y, now)
        let dx = x - was.x, dy = y - was.y
        let dt = max(now - was.at, 0.004)
        let speed = hypot(dx, dy) / dt
        let g = gain(speed)
        steeredAt = now
        lesson.finger += hypot(dx, dy)
        if lesson.since == 0 { lesson.since = now }
        return (dx * g, dy * g)
    }

    /// The cursor's movement as macOS made it, while a finger steers: what the lesson compares.
    private func learn(_ dx: Double, _ dy: Double, at now: Double) {
        warpLock.lock()
        let put = lastPut.map { Double($0.at) / 1e9 } ?? 0
        warpLock.unlock()
        // A put in the last moment spoils what the cursor is said to have moved.
        if hypot(dx, dy) > 80 || now - put < 0.3 { lesson.spoiled = true }
        lesson.cursor += hypot(dx, dy)
        guard lesson.since > 0, now - lesson.since >= 0.1 else { return }
        if !lesson.spoiled, lesson.finger > 1, lesson.cursor > 0 {
            let b = Self.band(lesson.finger / (now - lesson.since))
            gains[b] = gains[b] * 0.9 + min(12, max(0.2, lesson.cursor / lesson.finger)) * 0.1
        }
        lesson = (0, 0, 0, false)
    }

    /// When a finger was last on the trackpad (uptime, s). Read from the room's windows' queue too.
    private var touchedAt: Double = 0
    /// **Whether the trackpad is the room's own just now**: a finger on it, or only just lifted.
    /// Everything macOS makes of it then -- the cursor moved, a scroll, a pinch -- is taken and
    /// dropped, and Spatiand does it all from the fingers; the cursor is put where Spatiand wants
    /// it, as a touch screen puts it, and nowhere else. A mouse is not a trackpad and goes on as it was.
    var fingerDriven: Bool {
        warpLock.lock(); defer { warpLock.unlock() }
        return Self.uptime - touchedAt < 0.3
    }
    static var uptime: Double { Double(clock_gettime_nsec_np(CLOCK_UPTIME_RAW)) / 1e9 }

    /// **The Mac's cursor never on the glasses' display.** Over a window or screen of this Mac's
    /// the hand moves the cursor itself, and where the glasses' display is next to the screen
    /// it is on -- the virtual screen on a Mac with no other (MacScreens.leadIfAlone) -- it went
    /// on across, and macOS drew its arrow over the room. Put back on the nearest edge of the
    /// main screen; the room's pointer goes on by the hand's travel, as at any edge (`handle`).
    private func keepOffGlasses(_ location: CGPoint) {
        guard let glasses = Room.shared.screen.display, CGDisplayBounds(glasses).contains(location) else { return }
        var main = CGDisplayBounds(CGMainDisplayID())
        if CGMainDisplayID() == glasses { return }
        main = main.insetBy(dx: 1, dy: 1)
        let to = CGPoint(x: min(max(location.x, main.minX), main.maxX), y: min(max(location.y, main.minY), main.maxY))
        warp(to: to)
    }

    /// Put the cursor back where Spatiand last put it, if macOS has moved it: never on the glasses.
    private func pin(_ location: CGPoint) {
        warpLock.lock()
        var to = lastPut?.to
        warpLock.unlock()
        let glasses = Room.shared.screen.display
        if to == nil || (glasses != nil && CGDisplayBounds(glasses!).contains(to!)) {
            let main = CGDisplayBounds(CGMainDisplayID())
            to = CGPoint(x: main.midX, y: main.midY)
        }
        guard let to, hypot(location.x - to.x, location.y - to.y) > 0.5 else { return }
        CGWarpMouseCursorPosition(to)
    }

    // Two fingers: a scroll, or a pinch, decided as they start moving and kept until they lift.
    private var two: (cx: Double, cy: Double, d: Double, mode: Int, gone: Double, spread: Double, sx: Double, sy: Double, sd: Double)?
    /// The scroll's speed as the fingers left, in points a second: it carries on, slowing.
    private var glide: (vx: Double, vy: Double)?
    private var glideTimer: Timer?
    private var lastScroll: (vx: Double, vy: Double, at: Double) = (0, 0, 0)
    private lazy var natural: Bool = UserDefaults.standard.object(forKey: "com.apple.swipescrolldirection") as? Bool ?? true

    private func scroll(_ dx: Double, _ dy: Double) {
        // As a trackpad's own scroll in points: the content follows the fingers when scrolling is natural.
        let sx = natural ? dx : -dx, sy = natural ? dy : -dy
        sp_pointer(0, 0, buttons, Float(-sx / 15), Float(sy / 15))
    }

    private func twoFingers(_ live: [Fingers.Finger], size: CGSize, at now: Double) {
        // Double by name: an older Swift (CI's) makes these CGFloat, and the tuples below are Double.
        let (w, h) = (Double(size.width), Double(size.height))
        let pts: [(Double, Double)] = live.map { ($0.x * w, (1 - $0.y) * h) }
        let cx = (pts[0].0 + pts[1].0) / 2, cy = (pts[0].1 + pts[1].1) / 2
        let d = hypot(pts[0].0 - pts[1].0, pts[0].1 - pts[1].1)
        guard var t = two else {
            two = (cx, cy, d, 0, 0, 0, cx, cy, d)
            owed = (0, 0)
            stopGlide()
            return
        }
        var mx = cx - t.cx, my = cy - t.cy
        if t.mode == 0 {
            // Net travel from where the fingers landed, not the path: the little shake of two
            // fingers adds up to a good deal of path and to nothing of travel.
            t.gone = hypot(cx - t.sx, cy - t.sy)
            t.spread = abs(d - t.sd)
            // **A scroll is taken as soon as it is plainly one**: both fingers gone the same way
            // `scrollSure` points (under 1.5 mm) with their spread changed by less than half of
            // that. The owner, 2026-11-30: "scroll work after how far I scroll, but just too far
            // ... and the scroll is jump" -- everything waited for 12 points (about 4 mm), which
            // only telling a pinch from a scroll needs, and the page then leapt that far at once.
            if t.gone >= Self.scrollSure, t.spread <= t.gone * 0.5 {
                t.mode = 1
                gestureLog("two fingers, scroll at once (travel %.1f, spread %.1f)", t.gone, t.spread)
            }
            // Otherwise it is decided as before. A scroll is the likelier: two fingers moving
            // together always spread a little, and a pinch had to beat that to be taken, which
            // made a scroll a pinch (the chat would not scroll, and the window went further).
            // Decided after 12 points, not 5: at under 2 mm the fingers' wobble was all there
            // was, and a scroll came out a pinch that moved the window nearer or further. A
            // pinch has to be twice the travel, and a spread of 9 points.
            else if t.gone + t.spread > 12 { t.mode = t.spread > max(t.gone * 2, 9) ? 2 : 1; gestureLog("two fingers, %@ (travel %.1f, spread %.1f)", t.mode == 2 ? "pinch" : "scroll", t.gone, t.spread) }
            // The way gone while it was being decided is scrolled too (a short swipe lost a good
            // part of itself), but **not in one leap**: it is owed, and paid over the next steps.
            if t.mode == 1 { owed = (cx - t.sx, cy - t.sy); mx = 0; my = 0 }
        } else if t.mode == 2, pinchingApp != true {
            // A pinch of the room's that turns out to be fingers moving together is a scroll after all.
            t.gone = hypot(cx - t.sx, cy - t.sy)
            t.spread = abs(d - t.sd)
            if t.gone > max(t.spread * 2, 20) { t.mode = 1; pinchingApp = nil; gestureLog("two fingers, a scroll after all (travel %.1f, spread %.1f)", t.gone, t.spread) }
        } else if t.mode == 1, scrolled.x + scrolled.y < Self.scrollYoung {
            // And a scroll taken early that turns out, while it has hardly moved anything, to be
            // fingers parting or closing is a pinch after all.
            t.gone = hypot(cx - t.sx, cy - t.sy)
            t.spread = abs(d - t.sd)
            if t.spread > max(t.gone * 2, 12) {
                t.mode = 2; scrollingApp = nil; appScrollBegan = false; owed = (0, 0); lastScroll = (0, 0, 0)
                gestureLog("two fingers, a pinch after all (travel %.1f, spread %.1f)", t.gone, t.spread)
            }
        }
        if t.mode == 1 {
            // **Over what a Mac window shows, the scroll is the application's**: made as the
            // trackpad makes it, in phases, so that a page, a chat or a list moves as it does under
            // the real fingers. (macOS's own scroll is dropped with the rest of what it makes of the
            // trackpad, so nothing else will do it.) Elsewhere in the room it is the room's.
            if scrollingApp == nil {
                scrollingApp = overMacWindow()
                if scrollingApp == true { RoomWindows.shared.readyToScroll() }
            }
            // The same for the room's own windows as for the Mac's: theirs went a third as far.
            let g = Self.appScrollGain
            // The speed the scroll glides on with is the fingers' own, without what is being paid.
            let dt = max(now - lastScroll.at, 0.004)
            lastScroll = (lastScroll.vx * 0.5 + mx * g / dt * 0.5, lastScroll.vy * 0.5 + my * g / dt * 0.5, now)
            // A third of what is owed with each step, and the last of it when little is left.
            if owed.x != 0 || owed.y != 0 {
                let part = hypot(owed.x, owed.y) < 0.75 ? 1.0 : 0.34
                mx += owed.x * part; my += owed.y * part
                owed = part == 1 ? (0, 0) : (owed.x * (1 - part), owed.y * (1 - part))
            }
            if scrollingApp == true { scrollApp(mx * g, my * g, phase: 0); appScrollBegan = true } else { scroll(mx * g, my * g) }
            scrolled.x += abs(mx * g); scrolled.y += abs(my * g); scrolled.n += 1
        } else if t.mode == 2, t.d > 1 {
            // **Over what a Mac window shows, the pinch is the application's**, as macOS's own
            // would be: a page zoomed in Safari, a picture in Preview. On its bar, or anywhere
            // else in the room, it is the room's: the window nearer or further.
            if pinchingApp == nil {
                pinchingApp = overMacWindow()
                if pinchingApp == true {
                    RoomWindows.shared.readyToScroll()
                    magnify(0, phase: 1)
                }
            }
            if pinchingApp == true { magnify(d / t.d - 1, phase: 2) } else { sp_pinch(Float(d / t.d)) }
        }
        two = (cx, cy, d, t.mode, t.gone, t.spread, t.sx, t.sy, t.sd)
    }

    /// Whether the pinch going on is an application's (nil before it is decided).
    private var pinchingApp: Bool?
    /// Likewise the scroll: whether it is an application's, and whether its first movement has been sent.
    private var scrollingApp: Bool?
    private var appScrollBegan = false
    private var appGlide = false
    private var appGlideBegan = false
    private var carry = (x: 0.0, y: 0.0)
    /// How far the scroll going on has moved, and in how many steps: for the gesture log.
    private var scrolled = (x: 0.0, y: 0.0, n: 0)
    private static let appScrollGain = 2.2
    /// How far two fingers go together, in points of the pad, before they are plainly scrolling.
    private static let scrollSure = 4.0
    /// How much a scroll has moved (as scrolled, both ways added) while it may still turn out a pinch.
    private static let scrollYoung = 60.0
    /// The fingers' way before the scroll was decided, not yet scrolled: paid over the next steps.
    private var owed = (x: 0.0, y: 0.0)

    /// A scroll as the trackpad's own reaches an application, in points: `phase` 1 began, 4 changed,
    /// 8 ended; `momentum` 1 began, 2 carries on, 3 ended (the glide after the fingers lift).
    private func scrollApp(_ dx: Double, _ dy: Double, phase: Int64, momentum: Int64 = 0) {
        let sx = (natural ? dx : -dx) + carry.x, sy = (natural ? dy : -dy) + carry.y
        let px = sx.rounded(), py = sy.rounded()
        carry = (sx - px, sy - py)
        guard let event = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 2, wheel1: Int32(py), wheel2: Int32(px), wheel3: 0) else { return }
        event.setIntegerValueField(.scrollWheelEventIsContinuous, value: 1)
        event.setIntegerValueField(.scrollWheelEventScrollPhase, value: phase)
        event.setIntegerValueField(.scrollWheelEventMomentumPhase, value: momentum)
        event.location = CGEvent(source: nil)?.location ?? .zero
        event.setIntegerValueField(.eventSourceUserData, value: spatiandEventMark)
        event.post(tap: .cghidEventTap)
    }

    /// A pinch as the trackpad's own reaches an application: a gesture event of the zoom kind,
    /// by how much, and in which phase (1 began, 2 changed, 4 ended). The fields are the window
    /// server's own, not in the public list.
    private func magnify(_ by: Double, phase: Int64) {
        guard let event = CGEvent(source: nil) else { return }
        event.setIntegerValueField(CGEventField(rawValue: 55)!, value: 29)   // a gesture
        event.setIntegerValueField(CGEventField(rawValue: 110)!, value: 8)   // of the zoom kind
        event.setDoubleValueField(CGEventField(rawValue: 113)!, value: by)   // by this much
        event.setIntegerValueField(CGEventField(rawValue: 132)!, value: phase)
        event.location = CGEvent(source: nil)?.location ?? .zero
        event.setIntegerValueField(.eventSourceUserData, value: spatiandEventMark)
        event.post(tap: .cghidEventTap)
    }

    private func twoLifted(at now: Double) {
        if pinchingApp == true { magnify(0, phase: 4) }
        pinchingApp = nil
        let toApp = scrollingApp == true
        
        scrollingApp = nil
        appScrollBegan = false
        carry = (0, 0)
        gestureLog("two fingers lifted, mode %ld app %d speed %.0f last %.3f s ago, scrolled %.0f across %.0f up in %ld steps", two?.mode ?? -1, toApp ? 1 : 0, hypot(lastScroll.vx, lastScroll.vy), now - lastScroll.at, scrolled.x, scrolled.y, scrolled.n)
        let sideways = abs(scrolled.0) > abs(scrolled.1)
        scrolled = (0, 0, 0)
        // **Over a window of a client's (Spatiand's own applications, SpatiMesh) the scroll is
        // ended as the Deck's pad ends it**, with the fingers' lifting said (`axis_stop`), and
        // the application carries the page on by itself -- not by more scrolling made here,
        // which to the application was fingers that never lifted. A browser goes back or forward
        // on a sideways swipe only when the swipe has ended (the owner, 2026-11-12: two fingers
        // left and right did nothing in SpatiMesh). The room's own lists still glide from here.
        // **Only a sideways swipe**: Spatiand's own applications do not carry a page on at
        // `axis_stop` (their SDK has no fling), so an up-and-down scroll still glides from here
        // in every window, as it did.
        if two?.mode == 1, !toApp, sideways, sp_scroll_over_client() {
            sp_scroll_end()
        } else if two?.mode == 1, now - lastScroll.at < 0.12, hypot(lastScroll.vx, lastScroll.vy) > 100 {
            appGlide = toApp
            appGlideBegan = false
            glide = (lastScroll.vx, lastScroll.vy)
            glideTimer?.invalidate()
            let t = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] _ in self?.glideOn() }
            RunLoop.current.add(t, forMode: .common)
            glideTimer = t
        }
        two = nil
        lastScroll = (0, 0, 0)
    }

    private func glideOn() {
        guard var g = glide, holding else { stopGlide(); return }
        if appGlide {
            scrollApp(g.vx / 60, g.vy / 60, phase: 0, momentum: appGlideBegan ? 2 : 1)
            appGlideBegan = true
        } else {
            scroll(g.vx / 60, g.vy / 60)
        }
        let decay = 0.965
        g.vx *= decay; g.vy *= decay
        if hypot(g.vx, g.vy) < 30 { stopGlide() } else { glide = g }
    }

    private func stopGlide() {
        if glide != nil, appGlide, appGlideBegan { scrollApp(0, 0, phase: 0, momentum: 3) }
        appGlide = false
        glideTimer?.invalidate()
        glideTimer = nil
        glide = nil
    }

    // Three fingers and more.
    private var recognizer = GestureRecognizer()
    private var threeDown: (since: Double, x: Double, y: Double)?
    /// When three fingers were last on the trackpad (uptime, s).
    private var threeSeenAt: Double = 0
    /// macOS's three-finger drag has pressed the button, and its release is to be dropped too.
    private var systemPressed = false
    private var dragging = false
    /// How far the fingers have carried this drag (points), and which lift of them is waited on.
    private var dragCarried = 0.0
    private var dragLift = 0
    /// **A drag is held a moment after its three fingers lift**, as macOS's own is: fingers that
    /// have come to the trackpad's edge are lifted, put down again and go on with what they
    /// carry. The owner, 2026-11-26: "on the 3 finger release, the drag is released too.. Apple
    /// implementation give time... so if my fingers already at the edge, apple implementation
    /// give me time to continue the drag". Only one that has carried something: three fingers
    /// touched and lifted are let go at once, as before.
    private static let dragGrace = 0.75
    /// Whether macOS is doing three-finger drag itself (Accessibility's setting): then it sends
    /// a held button and nothing needs doing here.
    private lazy var systemDrags = SystemGestures.enabled().contains("three-finger drag")

    // **Putting the Mac's real cursor somewhere, and the mouse's travel afterwards.** A movement
    // heard after the cursor has been put carries the distance it was put, as though the hand
    // had made it. Which movement is not certain: with the Mac busy, several puts were on their
    // way at once, and one event's time said it came before the put whose distance it carried
    // -- a thousand points taken for the hand's, the room's pointer sent across the screen, the
    // cursor put there, and back (pointer.log, 2026-10-20). So every put of the last second is
    // kept with the distance it moved the cursor, and an event whose travel is that distance
    // plus a hand's worth has it taken off, and that put forgotten.
    private let warpLock = NSLock()
    private var warps: [(by: CGVector, at: UInt64)] = []
    /// The last put, until a movement is heard from where it put the cursor.
    private var putUnseen: (to: CGPoint, at: UInt64)?
    /// The last put, wherever it was to.
    private var lastPut: (to: CGPoint, at: UInt64)?

    /// Whether a movement says where the cursor was before the last put: one already on its way
    /// when the cursor was put, which still has it where it was. Sent to that place, the pointer
    /// went back for a moment and forward again (pointer.log, 2026-10-20, after the cursor was
    /// made the pointer's place).
    func fromBeforePut(_ event: CGEvent, dx: Double, dy: Double) -> Bool {
        warpLock.lock(); defer { warpLock.unlock() }
        guard let put = lastPut, clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - put.at < 150_000_000 else { return false }
        let off = hypot(event.location.x - put.to.x, event.location.y - put.to.y)
        if off <= hypot(dx, dy) * 1.5 + 6 {
            lastPut = nil // the cursor is seen where it was put: later ones are after it
            return false
        }
        return true
    }

    /// Put the real cursor at `point`. From any thread.
    func warp(to point: CGPoint) {
        warpLock.lock()
        let from = CGEvent(source: nil)?.location ?? point
        CGWarpMouseCursorPosition(point)
        let now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        lastPut = (point, now)
        warps.removeAll { now - $0.at > 1_000_000_000 }
        let by = CGVector(dx: point.x - from.x, dy: point.y - from.y)
        putUnseen = (point, now)
        PointerLog.shared.note(String(format: "warp %.1f %.1f from %.1f %.1f", point.x, point.y, from.x, from.y))
        // Small ones are not kept: a hand's movement is easily taken for one of them.
        if hypot(by.dx, by.dy) >= 8 { warps.append((by, now)) }
        warpLock.unlock()
    }

    private func travel(of event: CGEvent) -> (Double, Double) {
        let dx = event.getDoubleValueField(.mouseEventDeltaX), dy = event.getDoubleValueField(.mouseEventDeltaY)
        warpLock.lock()
        defer { warpLock.unlock() }
        // **The first movement heard from where the cursor was put** carries the put, however
        // far: a click in a window of this Mac's puts the cursor there, and its 1193 points
        // came back as the hand's and sent the room's pointer to the corner of the view
        // (pointer.log, 2026-10-22) -- what the put was said to be from had not matched. The
        // cursor is exactly where it was put, so the hand's own part is too small to matter:
        // that one movement counts for nothing.
        // Nor is it only the far ones, or only soon after: 15 and 26 points came back the same
        // way, and 306 a second and a half after the put, 208 after four (pointer.log,
        // 2026-10-22) -- none of them the distance put, so nothing to take off; and after a
        // minute untouched, still 18. What the cursor has done since the put is all the hand
        // can have done: the cursor follows the hand everywhere in the log, never held. Near
        // the put, then, and not only exactly at it (the hand had moved 3.6 points, and 458
        // came with it); one made before the put is still where the cursor was, far off.
        if let put = putUnseen, hypot(event.location.x - put.to.x, event.location.y - put.to.y) < 40 {
            putUnseen = nil
            warps.removeAll()
            return (event.location.x - put.to.x, event.location.y - put.to.y)
        }
        // The put whose distance best accounts for this travel, if taking it off leaves less.
        var best: (index: Int, left: Double)?
        for (i, w) in warps.enumerated() {
            let left = hypot(dx - w.by.dx, dy - w.by.dy)
            if left < hypot(dx, dy), left < 60, left < (best?.left ?? .infinity) { best = (i, left) }
        }
        guard let best else { return (dx, dy) }
        let w = warps.remove(at: best.index)
        return (dx - w.by.dx, dy - w.by.dy)
    }

    private var lastFollow = Date.distantPast
    static func displayBounds(at point: CGPoint) -> CGRect? {
        var display: CGDirectDisplayID = 0
        var count: UInt32 = 0
        guard CGGetDisplaysWithPoint(point, 1, &display, &count) == .success, count > 0 else { return nil }
        return CGDisplayBounds(display)
    }
    /// When the hand last moved during a drag in a window of this Mac's (uptime, ns).
    private var handDragged: UInt64 = 0
    /// When the hand last moved at all (uptime, ns).
    private var handMoved: UInt64 = 0
    /// Whether the hand has moved just now: a pointer moving otherwise moved with the head.
    var handIsMoving: Bool {
        warpLock.lock(); defer { warpLock.unlock() }
        return clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - handMoved < 80_000_000
    }
    /// Whether the hand has moved in the drag just now: a pointer moving otherwise moved with the head.
    var handIsDragging: Bool {
        warpLock.lock(); defer { warpLock.unlock() }
        return clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - handDragged < 80_000_000
    }

    /// While set, told of every movement of the mouse the room takes: for tracing.
    var trace: ((String) -> Void)?

    var isInstalled: Bool { tap != nil }

    /// Whether events may be tapped and posted, asking if they may not.
    static func allowed(ask: Bool) -> Bool {
        let options = [kAXTrustedCheckOptionPrompt.takeUnretainedValue(): ask] as CFDictionary
        return AXIsProcessTrustedWithOptions(options)
    }

    /// The system's own events (NX_SYSDEFINED), which the keyboard's media keys arrive as.
    static let systemDefined: UInt32 = 14

    /// A media key from one of the system's events: the kernel's number for it
    /// (KEY_PLAYPAUSE, KEY_NEXTSONG, KEY_PREVIOUSSONG, KEY_FASTFORWARD, KEY_REWIND), whether it
    /// went down, and whether it is the Mac repeating a key held (the room is told a key once).
    static func mediaKey(_ event: NSEvent) -> (code: UInt32, down: Bool, again: Bool)? {
        // Subtype 8 is the keyboard's special keys; the key is the high half of `data1`, and
        // the low half says down (0x0A) or up (0x0B) and whether it is a repeat.
        guard event.type == .systemDefined, event.subtype.rawValue == 8 else { return nil }
        let data = event.data1
        let state = (data & 0xFF00) >> 8
        guard state == 0x0A || state == 0x0B else { return nil }
        let code: UInt32
        switch (data & 0xFFFF_0000) >> 16 {
        case 16: code = 164 // NX_KEYTYPE_PLAY
        case 17: code = 163 // NX_KEYTYPE_NEXT
        case 18: code = 165 // NX_KEYTYPE_PREVIOUS
        case 19: code = 208 // NX_KEYTYPE_FAST
        case 20: code = 168 // NX_KEYTYPE_REWIND
        default: return nil
        }
        return (code, state == 0x0A, data & 1 != 0)
    }

    static func mediaKey(_ event: CGEvent) -> (code: UInt32, down: Bool, again: Bool)? {
        NSEvent(cgEvent: event).flatMap { mediaKey($0) }
    }

    /// Install the tap. It passes everything through until `hold(true)`.
    @discardableResult
    func install() -> Bool {
        if tap != nil { return true }
        var mask: CGEventMask = 0
        let types: [CGEventType] = [.mouseMoved, .leftMouseDown, .leftMouseUp, .leftMouseDragged, .rightMouseDown, .rightMouseUp,
                                    .rightMouseDragged, .otherMouseDown, .otherMouseUp, .otherMouseDragged, .scrollWheel,
                                    .keyDown, .keyUp, .flagsChanged]
        for type in types { mask |= 1 << CGEventMask(type.rawValue) }
        // Trackpad gestures: not in the public list, and what a pinch arrives as. And the rest
        // of their family -- rotate, begin and end, magnify, swipe, smart zoom, Look Up, a firm
        // press -- which went past to the application under the cursor: a three-finger tap in the
        // room opened Dictionary.
        for raw in [18, 19, 20, 29, 30, 31, 32, 33, 34] as [UInt64] { mask |= 1 << raw }
        // The keyboard's media keys (F7 to F9): the system's own events, not keys.
        mask |= 1 << CGEventMask(Self.systemDefined)
        let me = Unmanaged.passUnretained(self).toOpaque()
        guard let made = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap, options: .defaultTap,
                                           eventsOfInterest: mask, callback: { _, type, event, user in
            guard let user else { return Unmanaged.passUnretained(event) }
            return Unmanaged<RoomTap>.fromOpaque(user).takeUnretainedValue().handle(type, event)
        }, userInfo: me) else {
            print("input: no event tap (Accessibility has not been allowed)")
            return false
        }
        tap = made
        source = CFMachPortCreateRunLoopSource(nil, made, 0)
        let loop = Self.startTapThread()
        tapLoop = loop
        CFRunLoopAddSource(loop, source, .commonModes)
        CGEvent.tapEnable(tap: made, enable: true)
        return true
    }

    func remove() {
        hold(false)
        if let tap { CGEvent.tapEnable(tap: tap, enable: false) }
        if let source, let tapLoop { CFRunLoopRemoveSource(tapLoop, source, .commonModes) }
        if let tapLoop { CFRunLoopStop(tapLoop) }
        tapLoop = nil
        // Invalidated, not only dropped: each glasses replug left a dead tap behind.
        if let tap { CFMachPortInvalidate(tap) }
        tap = nil
        source = nil
    }

    /// Take the Mac's pointer and keys for the room, or give them back.
    func hold(_ on: Bool) {
        guard on != holding else { return }
        if on, tap == nil, !install() { return }
        holding = on
        buttons = 0
        // A press going on ends with the room's hold of the pad.
        clickDown = 0
        pressureStage = 0
        pressureNow = 0
        reportPress()
        SystemGestures.swipesOff(on)
        // The Mac's own pointer stays where it is while the room has the mouse: what moves is the
        // room's. Its travel still arrives in every event.
        CGAssociateMouseAndMouseCursorPosition(on ? 0 : 1)
        if on {
            // And is not hidden by the system for being still, nor frozen for a quarter second
            // after being put somewhere, which is what posting at a window does.
            CGEventSource(stateID: .combinedSessionState)?.localEventsSuppressionInterval = 0
        }
        hideCursor(on)
        if on { lastRawAt = Self.uptime; rawLookedAt = lastRawAt; startRawFingers() } else { sp_multitouch_stop(); rawFingers = false }
        if on { letGoOfWhatIsUp("the keyboard has them up") }
        // **What the fingers and macOS's own drag were doing is ended with the hold**, either
        // way: a three-finger drag going on as the mouse was given back left `systemPressed` set,
        // so the next real click's release was dropped and every movement after was a drag; and
        // `dragging` outlived the `buttons = 0` above, so the next drag moved with no button.
        // Done on the pointer's thread, which owns this state.
        let endGestures = { [self] in
            systemPressed = false
            dragging = false
            threeDown = nil
            dragLift += 1
            two = nil
            steering = nil
            stopGlide()
        }
        if let tapLoop {
            CFRunLoopPerformBlock(tapLoop, CFRunLoopMode.commonModes.rawValue, endGestures)
            CFRunLoopWakeUp(tapLoop)
        } else {
            endGestures()
        }
        if !on {
            keysLock.lock()
            let held = keysDown
            keysDown.removeAll()
            keysLock.unlock()
            for code in held { sp_key(code, false) }
            if !held.isEmpty { print("input: \(held.count) key(s) the room had down are let go with the keyboard") }
        }
        sp_pointer_held(on)
        sp_pointer(0, 0, 0, 0, 0)
        print("input: the mouse and keyboard are \(on ? "the room's" : "this Mac's")")
        DispatchQueue.main.async { [weak self] in self?.onChange?() }
    }

    /// Heard twice for one press where both the tap and the system's hot key hear it: once is meant.
    func toggle() {
        guard Date().timeIntervalSince(lastToggle) > 0.3 else { return }
        lastToggle = Date()
        hold(!holding)
    }

    private func chord(_ event: CGEvent) -> Bool {
        let code = event.getIntegerValueField(.keyboardEventKeycode)
        let f = event.flags
        let control = f.contains(.maskControl), option = f.contains(.maskAlternate)
        let plain = !f.contains(.maskCommand) && !f.contains(.maskShift)
        // Control-Option-G: between the room and the Mac's own screen, either way.
        if control, option, plain, code == 0x05 { toggle(); return true }
        guard holding else { return false }
        // Control-Option-R: where the wearer is looking becomes the middle.
        if control, option, plain, code == 0x0F { sp_recentre(); return true }
        // Control-Option-W: close the window that has the keyboard, as the cross on its bar does.
        if control, option, plain, code == 0x0D { sp_close_window(); return true }
        if control, !option, plain {
            // Control-Space: the launcher. Control-Tab: the settings.
            if code == 0x31 { press(1); return true }
            if code == 0x30 { press(0); return true }
        }
        return false
    }

    private func press(_ control: Int32) {
        sp_control(control, true)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { sp_control(control, false) }
    }

    private func handle(_ type: CGEventType, _ event: CGEvent) -> Unmanaged<CGEvent>? {
        let pass = Unmanaged.passUnretained(event)
        // macOS turns a tap off when it thinks it slow, or the user is typing a password.
        if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
            if let tap { CGEvent.tapEnable(tap: tap, enable: true) }
            // What was let go while it was off was never heard.
            letGoOfWhatIsUp(type == .tapDisabledByTimeout ? "the tap was off, too slow for macOS" : "the tap was off for secure input")
            // And a button let go while it was off was never heard either: the room kept it down
            // and every movement after was a drag. The buttons the hardware has up are let go
            // (the left one not while three fingers drag, which is the room's own press).
            let left = CGEventSource.buttonState(.hidSystemState, button: .left)
            if !left { systemPressed = false }
            var kept = buttons
            if !left, !dragging { kept &= ~1 }
            if !CGEventSource.buttonState(.hidSystemState, button: .right) { kept &= ~2 }
            if !CGEventSource.buttonState(.hidSystemState, button: .center) { kept &= ~4 }
            if kept != buttons {
                buttons = kept
                if holding { sp_pointer(0, 0, buttons, 0, 0) }
                print("input: a button let go while the tap was off is let go in the room")
            }
            return pass
        }
        // What Spatiand posted itself is on its way to a window: not the room's.
        if event.getIntegerValueField(.eventSourceUserData) == spatiandEventMark { return pass }
        if type == .keyDown || type == .keyUp || type == .flagsChanged {
            keysLock.lock(); flagsNow = event.flags; keysLock.unlock()
        }
        if type == .keyDown, event.getIntegerValueField(.keyboardEventAutorepeat) == 0, chord(event) { return nil }
        guard holding else { return pass }
        lookAtKeysOnEvent()
        // **A media key is the room's**: whatever is playing there has it, and with nothing
        // playing Play starts SpatiReel (`crate::media_keys`). Not passed on: the Mac would
        // start Music at every press. The volume and brightness keys, which come the same
        // way, are the Mac's still.
        if type.rawValue == Self.systemDefined {
            guard let media = Self.mediaKey(event) else { return pass }
            if !media.again { sp_media_key(media.code, media.down) }
            return nil
        }

        // **A drag in a window of this Mac's is not taken.** The application gets the hand's own
        // events -- the only ones that turn a 3D object, select text or pull a slider as it
        // expects -- and the room's pointer is steered after the real cursor instead: a little
        // of the way each time, by how far apart they are in the window.
        // (Only with the button really down: the room hears of its coming up a frame late.)
        if buttons & 1 != 0, type == .mouseMoved || type == .leftMouseDragged, !fingerDriven, let lag = RoomWindows.shared.dragLag(cursor: event.location) {
            warpLock.lock(); handDragged = clock_gettime_nsec_np(CLOCK_UPTIME_RAW); warpLock.unlock()
            let now = Date()
            if now.timeIntervalSince(lastFollow) > 0.03 {
                lastFollow = now
                func step(_ px: CGFloat) -> Float { Float(max(-30, min(30, px * 0.25))) }
                if abs(lag.x) > 1.5 || abs(lag.y) > 1.5 { sp_pointer(step(lag.x), step(lag.y), buttons, 0, 0) }
            }
            return pass
        }

        switch type {
        case .mouseMoved, .leftMouseDragged, .rightMouseDragged, .otherMouseDragged:
            let dx = event.getDoubleValueField(.mouseEventDeltaX), dy = event.getDoubleValueField(.mouseEventDeltaY)
            keepOffGlasses(event.location)
            warpLock.lock(); handMoved = clock_gettime_nsec_np(CLOCK_UPTIME_RAW); warpLock.unlock()
            trace?("\(type.rawValue),\(dx),\(dy),\(event.location.x),\(event.location.y)")
            // A finger on the trackpad has moved the pointer already: this is only macOS's
            // cursor following it, and what it says it moved is what the finger is learnt by.
            let now = Self.uptime
            if fingerDriven {
                if now - steeredAt < 0.15 { learn(dx, dy, at: now) }
                PointerLog.shared.note(String(format: "cursor %ld %.1f %.1f at %.1f %.1f (the finger has it)", Int(type.rawValue), dx, dy, event.location.x, event.location.y))
                pin(event.location)
                return nil
            }
            var (tx, ty) = travel(of: event)
            // **In a screen of this Mac's the cursor is where the pointer is**, and the hand
            // moves it there itself: so the room's pointer is sent to where the cursor now is,
            // exactly, and not by a travel that the cursor being put by the head's movements
            // keeps spoiling. (Keeping the hand from the cursor does not last there: macOS
            // gives it back whenever another application is in front, which in a screen is
            // always.) At an edge of the display the cursor stops, and the hand's own travel
            // beyond it is added, so the pointer can still leave the screen.
            if let at = RoomWindows.shared.screenPointer(), fromBeforePut(event, dx: dx, dy: dy) {
                // Its own travel, then: it was made before the put, so the put is not in it.
                (tx, ty) = (dx, dy)
                RoomWindows.shared.noteScreenPointer(CGPoint(x: at.x + tx, y: at.y + ty))
            } else if let at = RoomWindows.shared.screenPointer() {
                let here = event.location
                tx = here.x - at.x
                ty = here.y - at.y
                if let bounds = Self.displayBounds(at: here) {
                    if (here.x <= bounds.minX + 0.5 && dx < 0) || (here.x >= bounds.maxX - 1.5 && dx > 0) { tx += dx }
                    if (here.y <= bounds.minY + 0.5 && dy < 0) || (here.y >= bounds.maxY - 1.5 && dy > 0) { ty += dy }
                }
                RoomWindows.shared.noteScreenPointer(CGPoint(x: at.x + tx, y: at.y + ty))
            }
            PointerLog.shared.note({
                // Where the room's pointer was at the last frame, across and up from -1 to 1 of the view.
                var vx: Float = 0, vy: Float = 0
                sp_pointer_where(&vx, &vy)
                return String(format: "hand %ld %.1f %.1f at %.1f %.1f -> %.1f %.1f%@ | room view %.3f %.3f", Int(type.rawValue), dx, dy, event.location.x, event.location.y, tx, ty, (tx != dx || ty != dy) ? " (to the cursor)" : " (its own)", vx, vy)
            }())
            sp_pointer(Float(tx), Float(ty), buttons, 0, 0)
        // macOS's own three-finger drag presses the button for it: here the fingers do that.
        // (Its release only with its press: a release dropped alone left the button held down,
        // and every movement after was a drag.)
        case .leftMouseDown where systemDrags && Self.uptime - threeSeenAt < 0.8:
            systemPressed = true
            return nil
        case .leftMouseUp where systemPressed:
            systemPressed = false
            return nil
        // The press is told before its button, so the room knows which press made the click in
        // the frame that hears of the click (a layout may have that press instead of the click).
        case .leftMouseDown: clickDown |= 1; reportPress(); buttons |= 1; sp_pointer(0, 0, buttons, 0, 0)
        case .leftMouseUp: clickDown &= ~1; reportPress(); buttons &= ~1; sp_pointer(0, 0, buttons, 0, 0)
        case .rightMouseDown: clickDown |= 2; reportPress(); buttons |= 2; sp_pointer(0, 0, buttons, 0, 0)
        case .rightMouseUp: clickDown &= ~2; reportPress(); buttons &= ~2; sp_pointer(0, 0, buttons, 0, 0)
        case .otherMouseDown: buttons |= 4; sp_pointer(0, 0, buttons, 0, 0)
        case .otherMouseUp: buttons &= ~4; sp_pointer(0, 0, buttons, 0, 0)
        case .scrollWheel:
            // The trackpad's, and the glide macOS adds after it: the fingers have scrolled already.
            if fingerDriven || event.getIntegerValueField(.scrollWheelEventMomentumPhase) != 0 { return nil }
            // Over a window of this Mac's own, macOS scrolls it: the real pointer is over it.
            if overMacWindow() { RoomWindows.shared.readyToScroll(); return pass }
            // In pixels where the device says them (a trackpad, a Magic Mouse), else in lines. A
            // notch of a wheel is fifteen of the compositor's units, and so about fifteen pixels.
            let continuous = event.getIntegerValueField(.scrollWheelEventIsContinuous) != 0
            let dy = continuous ? event.getDoubleValueField(.scrollWheelEventPointDeltaAxis1) / 15 : event.getDoubleValueField(.scrollWheelEventFixedPtDeltaAxis1)
            let dx = continuous ? event.getDoubleValueField(.scrollWheelEventPointDeltaAxis2) / 15 : event.getDoubleValueField(.scrollWheelEventFixedPtDeltaAxis2)
            sp_pointer(0, 0, buttons, Float(-dx), Float(dy))
        case .keyDown:
            let code = UInt16(event.getIntegerValueField(.keyboardEventKeycode))
            lastKeyAt = Self.uptime
            if event.getIntegerValueField(.keyboardEventAutorepeat) != 0 { onRepeat?(code) } else { key(code, true) }
        case .keyUp:
            key(UInt16(event.getIntegerValueField(.keyboardEventKeycode)), false)
        case .flagsChanged:
            let code = UInt16(event.getIntegerValueField(.keyboardEventKeycode))
            if code == 0x39 {
                // Caps Lock says only that it is now on or off, and the room's keyboard turns
                // its lock at a press: a press either way (as DeskWindows does), or the room
                // locked at the first and was the opposite of the Mac from the third on.
                sp_key(code, true)
                sp_key(code, false)
            } else if let bit = Self.modifierBit(code) { key(code, event.flags.rawValue & bit != 0) }
        default:
            guard (18...34).contains(type.rawValue), let gesture = NSEvent(cgEvent: event) else { break }
            // **The Touch Bar's touches come the same way as the trackpad's**, and are not the
            // room's: taken with the rest, the bar went dead for as long as the room had the
            // mouse. A finger on a screen is a direct touch; one on a trackpad is not.
            if gesture.type == .directTouch { return pass }
            if gesture.type == .gesture || gesture.type == .beginGesture || gesture.type == .endGesture {
                let touches = gesture.allTouches()
                if !touches.isEmpty, touches.allSatisfy({ $0.type == .direct }) { return pass }
            }
            // **How hard the pad is pressed**: a Magic Trackpad clicks, and pressed on, clicks
            // deeper (stage 2; never with two fingers, whose pressure alone says it). The press,
            // by its fingers and depth, is the room's to give to a layout (`reportPress`).
            if gesture.type == .pressure {
                let stage = gesture.stage
                pressureMost = max(pressureMost, gesture.pressure)
                if stage != pressureStage {
                    gestureLog("pressure: stage %ld to %ld, pressure %.2f (most in the stage left: %.2f), %ld fingers on the pad", pressureStage, stage, gesture.pressure, pressureMost, lastCount)
                    pressureMost = 0
                }
                pressureStage = stage
                pressureNow = gesture.pressure
                reportPress()
            }
            if gesture.type == .gesture {
                warpLock.lock(); touchedAt = Self.uptime; warpLock.unlock()
                // The fingers come from the trackpad itself, on this thread (`rawFrame`): macOS's
                // gestures are only dropped.
                if rawFingers {
                    // **Fingers on a pad whose frames have stopped**: whatever stopped them (the
                    // trackpad reconnected, the Mac slept), the trackpads are looked for anew, and
                    // no oftener than every two seconds. Without this the pointer stood still
                    // for as long as the room had the mouse.
                    let now = Self.uptime
                    if now - lastRawAt > 0.5, now - rawLookedAt > 2 {
                        rawLookedAt = now
                        let found = sp_multitouch_again()
                        print("input: fingers on a trackpad that sends no frames; the trackpads were looked for anew (\(found ? "found" : "none"))")
                    }
                    return nil
                }
                // **Else the touches are read on the main thread**: off it, a trackpad's touches
                // did not come (no scroll, pinch or gesture of the room's was ever made, and
                // macOS's own scroll went through). Only the deciding is here, where it must be at once.
                if gestureSeen < 12 { gestureSeen += 1; gestureLog("tap thread: gesture event, %ld touches visible", gesture.allTouches().count) }
                if let copy = event.copy() { DispatchQueue.main.async { [self] in touched(copy) } }
            }
        }
        return nil
    }

    private var gestureSeen = 0
    private var pressureStage = 0
    private var pressureMost: Float = 0
    private var pressureNow: Float = 0
    /// The buttons macOS has pressed for a click of its own (1 primary, 2 secondary): not the
    /// three-finger drag's, which `buttons` has too, and is no click.
    private var clickDown: Int32 = 0
    /// The fingers of the press going on, counted as it began (0: none), and the pressure at
    /// which two fingers make a deep click for it (0: never), read from the settings then.
    private var pressFingers = 0
    private var pressTwoDeep: Float = 0

    /// **The trackpad's press, by its fingers and how deep, told to the room** (`sp_pad_press`),
    /// which gives it to the application's layout where that binds it and to the pointer
    /// otherwise, as ever. A press begins at whichever comes first of macOS's click and its
    /// pressure's first stage, and ends when both are over; its fingers are those on the pad as
    /// it began, a finger landing or lifting meanwhile notwithstanding. A mouse's click, with no
    /// finger on a pad, is no press. A two-finger deep click is read from the pressure, only with
    /// its setting on, and confirmed with a tap of the pad since macOS gives it none.
    private func reportPress() {
        let down = clickDown != 0 || pressureStage > 0
        if !down {
            if pressFingers != 0 {
                pressFingers = 0
                _ = sp_pad_press(0, 0, 0, 0)
            }
            return
        }
        if pressFingers == 0 {
            guard lastCount > 0 else { return }
            pressFingers = min(lastCount, 5)
            pressTwoDeep = Settings.deepClickTwoFingers ? Float(Settings.deepClickTwoFingersPressure) : 0
        }
        if sp_pad_press(Int32(pressFingers), Int32(max(pressureStage, 1)), pressureNow, pressTwoDeep) {
            DispatchQueue.main.async {
                NSHapticFeedbackManager.defaultPerformer.perform(.levelChange, performanceTime: .now)
            }
        }
    }

    // **Palm rejection.** A touch is not a finger when it lands on the pad's edge (the sides, and
    // the far edge by the keyboard, where a palm or a thumb rests), or just after a key was
    // pressed (the hands are typing, and a palm touches down), or when macOS itself calls it
    // resting. It stays a palm until it ends, unless it is drawn well in from where it began.
    private var palms = Set<Int>()
    private var firstAt: [Int: (x: Double, y: Double)] = [:]
    private var lastKeyAt = 0.0

    /// The fingers of a frame that are fingers: not ended, not a palm.
    private func hands(_ frame: Fingers) -> [Fingers.Finger] {
        var present = Set<Int>()
        var out: [Fingers.Finger] = []
        for t in frame.all {
            let id = t.id
            present.insert(id)
            let x = t.x, y = t.y
            if let first = firstAt[id] {
                if palms.contains(id), hypot(x - first.x, y - first.y) > 0.2 { palms.remove(id) }
            } else {
                firstAt[id] = (x, y)
                // The edges only for a touch that lands alone or with one other: a hand of five
                // lands its thumb and little finger on them.
                let alone = frame.all.filter { !$0.ended }.count < 3
                if (alone && (x < 0.04 || x > 0.96 || y > 0.93)) || Self.uptime - lastKeyAt < 0.35 || t.resting {
                    palms.insert(id)
                    gestureLog("palm rejected at %.2f %.2f", x, y)
                }
            }
            if t.ended || t.resting || palms.contains(id) { continue }
            out.append(t)
        }
        for id in Array(firstAt.keys) where !present.contains(id) { firstAt[id] = nil; palms.remove(id) }
        return out
    }
    private var lateWorst = 0.0, lateSum = 0.0, lateCount = 0
    private var lastTwoStamp = 0.0
    private var lastTwoUptime = 0.0
    private var seenOnMain = 0

    /// A trackpad event with the fingers' positions, on the main thread: where the trackpad's own
    /// frames are not to be had.
    private func touched(_ cg: CGEvent) {
        guard holding, let gesture = NSEvent(cgEvent: cg) else { return }
        // How late the main thread is with the fingers, in ms: the worst and the mean of each 200.
        let late = (Self.uptime - gesture.timestamp) * 1000
        lateWorst = max(lateWorst, late); lateSum += late; lateCount += 1
        if lateCount >= 200 { gestureLog("touch events handled %.1f ms late on average, %.1f at worst (of 200)", lateSum / 200, lateWorst); lateWorst = 0; lateSum = 0; lateCount = 0 }
        if seenOnMain < 12 { seenOnMain += 1; gestureLog("main thread: %ld touches visible", gesture.allTouches().count) }
        let touches = gesture.allTouches()
        let size = touches.first?.deviceSize ?? NSSize(width: 440, height: 300)
        let frame = Fingers(all: touches.map {
            Fingers.Finger(id: $0.identity.hash, x: Double($0.normalizedPosition.x), y: Double($0.normalizedPosition.y),
                           resting: $0.isResting, ended: $0.phase == .ended || $0.phase == .cancelled)
        }, size: CGSize(width: size.width, height: size.height), at: gesture.timestamp)
        // **What is made of the fingers is made on the pointer's thread, whichever way they
        // come.** Read here, on the main thread, they were also made into gestures here -- while
        // the trackpad's own frames, which begin a moment after the room takes the mouse, were
        // being made into gestures there: two threads in the same tables of fingers, and the
        // app fell over as the room came up (littleotter, 2026-11-11 22:02, in `hands`).
        guard let loop = tapLoop else { heard(frame); return }
        CFRunLoopPerformBlock(loop, CFRunLoopMode.commonModes.rawValue) { [self] in
            guard holding, !rawFingers else { return }
            heard(frame)
        }
        CFRunLoopWakeUp(loop)
    }

    // MARK: the trackpad's own frames

    /// Whether the fingers come from the trackpad itself now (MultitouchSupport), not from macOS's gestures.
    private var rawFingers = false
    private var rawFramesSeen = 0
    /// When the trackpad's own frames last came, and when the trackpads were last looked for anew (uptime, s).
    private var lastRawAt = 0.0
    private var rawLookedAt = 0.0

    /// Hear every trackpad's fingers from the trackpad itself, on the pointer's thread.
    private func startRawFingers() {
        let me = Unmanaged.passUnretained(self).toOpaque()
        rawFingers = sp_multitouch_start({ fingers, count, width, height, context in
            guard let context, let fingers else { return }
            // Points, as AppKit measures a pad: so a finger goes as far as it did before.
            let size = CGSize(width: Double(width) / 25.4 * 72, height: Double(height) / 25.4 * 72)
            var all: [Fingers.Finger] = []
            for i in 0..<Int(count) {
                let f = fingers[i]
                // Only what is on the pad: landing, on it, or lifting (the last of it).
                guard (3...5).contains(f.state) else { continue }
                all.append(Fingers.Finger(id: Int(f.id), x: Double(f.x), y: Double(f.y), resting: false, ended: f.state == 5))
            }
            let frame = Fingers(all: all, size: size, at: RoomTap.uptime)
            Unmanaged<RoomTap>.fromOpaque(context).takeUnretainedValue().rawFrame(frame)
        }, me)
        print("input: a trackpad's fingers come \(rawFingers ? "from the trackpad itself, on the pointer's thread" : "from macOS's gestures, on the main thread")")
    }

    /// A frame from the framework's thread, handed to the pointer's.
    private func rawFrame(_ frame: Fingers) {
        guard let loop = tapLoop else { return }
        CFRunLoopPerformBlock(loop, CFRunLoopMode.commonModes.rawValue) { [self] in
            guard holding else { return }
            // **A trackpad that connected after the room took the mouse** sends its frames too
            // (the framework's watch starts it): from its first frame the fingers come from here,
            // not from macOS's gestures on the main thread.
            if !rawFingers {
                rawFingers = true
                print("input: a trackpad's fingers now come from the trackpad itself, on the pointer's thread")
            }
            lastRawAt = Self.uptime
            if !frame.all.isEmpty { warpLock.lock(); touchedAt = Self.uptime; warpLock.unlock() }
            if rawFramesSeen < 12 { rawFramesSeen += 1; gestureLog("pointer thread: raw frame, %ld fingers", frame.all.count) }
            heard(frame)
        }
        CFRunLoopWakeUp(loop)
    }

    /// Run `body` after `seconds` on the thread the fingers are being heard on.
    private func later(_ seconds: Double, _ body: @escaping () -> Void) {
        let t = Timer(timeInterval: seconds, repeats: false) { _ in body() }
        RunLoop.current.add(t, forMode: .common)
    }

    /// The fingers at one moment, from either: what the room makes of them.
    private func heard(_ frame: Fingers) {
        let live = hands(frame)
        if live.count == 2, buttons == 0 {
            twoFingers(live, size: frame.size, at: frame.at)
            lastTwoStamp = frame.at
            lastTwoUptime = Self.uptime
        } else if two != nil {
            // **Every frame of the trackpad comes as more than one event**, and one of them does
            // not have both fingers: taken for the fingers lifting, it ended the scroll after one
            // step. They have lifted when no event has had both for a moment.
            later(0.07) { [self] in
                if two != nil, Self.uptime - lastTwoUptime >= 0.065 { twoLifted(at: lastTwoStamp) }
            }
        }
        fingers(frame, live)
        // Not while two fingers scroll: the event that has only one of them would steer the pointer away from the window.
        if !dragging, two == nil, Self.uptime - lastTwoUptime > 0.2, let (tx, ty) = steer(frame, live) {
            warpLock.lock(); handMoved = clock_gettime_nsec_np(CLOCK_UPTIME_RAW); warpLock.unlock()
            if let at = RoomWindows.shared.screenPointer() { RoomWindows.shared.noteScreenPointer(CGPoint(x: at.x + tx, y: at.y + ty)) }
            PointerLog.shared.note(String(format: "finger -> %.1f %.1f (gains %@)", tx, ty, gains.map { String(format: "%.2f", $0) }.joined(separator: " ")))
            sp_pointer(Float(tx), Float(ty), buttons, 0, 0)
        }
    }

    // MARK: three, four and five fingers

    /// Where the fingers are now.
    ///
    /// **Three fingers drag**, as macOS's own three-finger drag does: they are the button held
    /// down, and moving them moves the pointer -- so a window is carried by its title bar, an
    /// edge is pulled, text is selected, with nothing pressed. **Four fingers** are the room's:
    /// up for the launcher, down to back out, a tap to recentre. Five are not used yet.
    private var lastCount = 0
    private func fingers(_ frame: Fingers, _ all: [Fingers.Finger]) {
        if all.count != lastCount { lastCount = all.count; if all.count >= 3 { gestureLog("%ld fingers down", all.count) } }
        let touches = all.map { GestureRecognizer.Touch(id: $0.id, x: $0.x, y: $0.y) }
        let now = frame.at
        if touches.count == 3 { threeSeenAt = Self.uptime }
        // Done here even where macOS does three-finger drag itself: what it would do is dropped
        // with the rest of what it makes of the trackpad (its press, see `handle`).
        if touches.count == 3 {
            let x = touches.reduce(0) { $0 + $1.x } / 3, y = touches.reduce(0) { $0 + $1.y } / 3
            let size = frame.size
            if let held = threeDown {
                if !dragging, now - held.since >= 0.06 {
                    dragging = true
                    dragCarried = 0
                    buttons |= 1
                    sp_pointer(0, 0, buttons, 0, 0)
                } else if dragging {
                    // The pad's own size in points, so three fingers carry as far as one does.
                    let dx = (x - held.x) * size.width * 1.6, dy = -(y - held.y) * size.height * 1.6
                    dragCarried += abs(dx) + abs(dy)
                    sp_pointer(Float(dx), Float(dy), buttons, 0, 0)
                }
                threeDown = (held.since, x, y)
            } else {
                // Back within the moment a drag is held for: it goes on from where they are now.
                if dragging { dragLift += 1 }
                threeDown = (now, x, y)
            }
        } else if threeDown != nil {
            threeDown = nil
            if dragging {
                if dragCarried > 4 {
                    dragLift += 1
                    let lift = dragLift
                    later(Self.dragGrace) { [self] in
                        guard dragging, dragLift == lift, threeDown == nil else { return }
                        dragging = false
                        buttons &= ~1
                        sp_pointer(0, 0, buttons, 0, 0)
                        gestureLog("drag let go, %.2f s after its fingers", Self.dragGrace)
                    }
                } else {
                    dragging = false
                    buttons &= ~1
                    sp_pointer(0, 0, buttons, 0, 0)
                }
            }
        }
        // The same split frames end a gesture early here: a frame with fewer than three fingers is
        // only believed when no frame with three has come for a moment.
        if touches.count < 3, recognizer.active {
            later(0.07) { [self] in
                guard recognizer.active, Self.uptime - lastBigUptime >= 0.065 else { return }
                if let done = recognizer.update([], at: lastBigStamp) { act(done) }
            }
            return
        }
        if touches.count >= 3 { lastBigUptime = Self.uptime; lastBigStamp = now }
        guard let done = recognizer.update(touches, at: now) else { return }
        act(done)
    }
    private var lastBigUptime = 0.0
    private var lastBigStamp = 0.0

    private func act(_ done: GestureRecognizer.Event) {
        switch done {
        case .swipe(.up, fingers: 4): press(1)
        case .swipe(.down, fingers: 4): press(3)
        case .tap(fingers: 4): sp_recentre()
        // Five fingers, as Launchpad and Show Desktop are on a Mac: squeezed, the launcher; spread, the settings.
        case .pinch(fingers: 5, spreading: false): press(1)
        case .pinch(fingers: 5, spreading: true): press(0)
        default: break
        }
        gestureLog("%@", "\(done)")
    }

    /// The device-dependent bit of the flags that says one particular modifier key is down.
    private static func modifierBit(_ code: UInt16) -> UInt64? {
        switch code {
        case 0x38: return 0x02       // left shift
        case 0x3C: return 0x04       // right shift
        case 0x3B: return 0x01       // left control
        case 0x3E: return 0x2000     // right control
        case 0x3A: return 0x20       // left option
        case 0x3D: return 0x40       // right option
        case 0x37: return 0x08       // left command
        case 0x36: return 0x10       // right command
        case 0x39: return 0x10000    // caps lock
        default: return nil
        }
    }
}

/// What the trackpad's gestures were taken for, in ~/Library/Logs/Spatiand-gestures.log, with
/// SPATIAND_GESTURE_LOG=1 (the system log does not keep an application's own lines): to see why
/// a gesture did nothing, and how late the main thread is with the fingers.
private let gestureLogLock = NSLock()
private let gestureLogOn = ProcessInfo.processInfo.environment["SPATIAND_GESTURE_LOG"] == "1"
func gestureLog(_ format: String, _ args: CVarArg...) {
    guard gestureLogOn else { return }
    gestureNote(String(format: format, arguments: args))
}
/// A line in that log whether or not it is asked for: the few that are being found out.
func gestureNote(_ line: String) {
    gestureLogLock.lock(); defer { gestureLogLock.unlock() }
    let path = NSHomeDirectory() + "/Library/Logs/Spatiand-gestures.log"
    let text = String(format: "%.3f ", Double(clock_gettime_nsec_np(CLOCK_UPTIME_RAW)) / 1e9) + line + "\n"
    if let handle = FileHandle(forWritingAtPath: path) {
        handle.seekToEndOfFile(); handle.write(Data(text.utf8)); try? handle.close()
    } else {
        FileManager.default.createFile(atPath: path, contents: Data(text.utf8))
    }
}
