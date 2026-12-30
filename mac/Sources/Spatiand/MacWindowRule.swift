//  MacWindowRule.swift — what one of this Mac's windows is to the room.
//
//  The owner, 2026-12-29: "some windows from the Mac ... that window is not appear in the room ...
//  Bamboo Studio have some windows, child windows, that not appear ... leading me every time I use
//  the Bamboo Studio, I have to open in virtual screen mode". Only the ordinary level's windows were
//  windows to the room, and a program's dialogs are not there.
//
//  **The rule is macOS's own levels**, which say what a window is for, whoever's it is; no program is
//  named in it:
//
//      below 0       the wallpaper, the desktop's things                 nothing
//      0             ordinary windows                                    a window, by its kind
//      1 ... 19      floating and tool panels                            a window, by its kind
//      8 among them  **the modal panel's level: a dialog**               a window, its kind not asked
//      20 ... 100    the Dock, the menu bar, its extras, notifications   nothing
//      101 ... 199   what drops from a window: menus, lists, pop-ups     hangs by a window
//      200 and up    tooltips, what is dragged, the screen saver         nothing (a tooltip that is
//                                                                        its window's child is in
//                                                                        its picture)
//
//  *By its kind* is `MacWindows.ordinary`: Accessibility says whether it is a window or a dialog, or
//  a list under an address bar. *Hangs by a window* is `hung`: it is drawn as part of that window's
//  picture (`MacCapture`), at its own place beside or over it. **Never a window of its own**: the room
//  gives a new window the keys, and a list goes away when its window loses them.
//
//  The system's own text input -- an input method's candidates, the accents of a key held down,
//  dictation's bubble, the emoji palette -- is of no window's program: it hangs by the window that
//  has the keys, whatever level it takes for itself. Its questions ("Do you want to enable
//  Dictation?", a panel of DictationIM's at level 8) are dialogs like any other.
//
//  Nothing here asks the Mac anything: `--selftest-window-rule` runs `cases`.

import CoreGraphics

enum MacWindowRule {
    /// What the window server says of a window, and what is known of whose it is.
    struct Facts {
        var layer: Int
        var size: CGSize
        var alpha = 1.0
        /// A system agent's that asks the person something (`MacWindows.promptAgents`).
        var asker = false
        /// Of one of Spatiand's own applications, inside its bundle.
        var own = false
        /// The system's text input's: an input method, the press-and-hold accents, dictation.
        var textInput = false
        /// As large as a whole display: an overlay, above the ordinary windows.
        var coversScreen = false
    }

    enum Place: Equatable {
        /// A window in its own right if Accessibility says so (`MacWindows.ordinary`).
        case window
        /// A window in its own right by its level alone.
        case dialog
        /// macOS asking something, or a panel the Mac put up for one of Spatiand's applications.
        case asks
        /// Drawn with the window it hangs by.
        case hung
        case no(String)
    }

    /// CoreGraphics' own numbers (`CGWindowLevelForKey`).
    static let modalPanel = 8, dock = 20, popUpMenu = 101, help = 200, screenSaver = 1000

    static func place(_ w: Facts) -> Place {
        let atLeast = { (width: CGFloat, height: CGFloat) in w.size.width >= width && w.size.height >= height }
        // (At the screen saver's level too, where the sign-in question is, but nothing there that is
        // as large as the screen; above it is the lock screen's. See `MacWindows.isPrompt`.)
        if w.asker, w.layer > 0, w.layer <= screenSaver, w.layer < screenSaver || !w.coversScreen, atLeast(60, 40) { return .asks }
        if w.own, w.layer > 0, w.layer < dock, atLeast(160, 100) { return .asks }
        if w.layer < 0 { return .no("behind the windows") }
        if w.layer == 0 { return atLeast(160, 100) ? .window : .no("too small") }
        if w.alpha < 0.01 { return .no("cannot be seen") }
        if w.coversScreen { return .no("an overlay of the whole screen") }
        // (As small as macOS's own questions may be: a bar that says how far something has got.)
        if w.layer == modalPanel { return atLeast(60, 40) ? .dialog : .no("too small") }
        if w.layer < dock {
            if atLeast(160, 100) { return .window }
            return w.textInput && atLeast(16, 10) ? .hung : .no("too small")
        }
        // (The menu bar's extras among them, an input method's own too.)
        if w.layer < (w.textInput ? 27 : popUpMenu) { return .no("the Dock's, the menu bar's or a notification's") }
        if w.layer < help || w.textInput { return atLeast(16, 10) ? .hung : .no("too small") }
        return .no("a tooltip, a drag or a screen saver")
    }

    /// A window on the screen, for `hangsBy`.
    struct Shown: Equatable {
        var id: CGWindowID
        var frame: CGRect
    }

    /// **The window something hangs by**: of its program's windows in the room, given front to back,
    /// the first it lies over; with none, the nearest. (A list a dialog drops lies over the dialog and
    /// often over the window behind it as well: it is the dialog's.)
    static func hangsBy(_ frame: CGRect, among windows: [Shown]) -> CGWindowID? {
        if let over = windows.first(where: { $0.frame.insetBy(dx: -8, dy: -8).intersects(frame) }) { return over.id }
        func away(_ r: CGRect) -> CGFloat {
            let dx = max(0, r.minX - frame.maxX, frame.minX - r.maxX), dy = max(0, r.minY - frame.maxY, frame.minY - r.maxY)
            return dx * dx + dy * dy
        }
        var best: (CGWindowID, CGFloat)?
        for w in windows where away(w.frame) < best?.1 ?? .infinity { best = (w.id, away(w.frame)) }
        return best?.0
    }

    /// Whether two frames are of tabs of one window: the same left edge and width. Not the
    /// height, nor quite the top -- a window that gains a row of tabs grows by it, up or down,
    /// and the tab left behind keeps the shape it had until it is next chosen.
    static func samePlace(_ a: CGRect, _ b: CGRect) -> Bool {
        abs(a.minX - b.minX) < 3 && abs(a.minY - b.minY) < 60 && abs(a.width - b.width) < 3
    }

    /// The cases this is held to: what was on the owner's Mac on 2026-12-29 as a watcher wrote it
    /// down (layer and size), and what the list left out before for a reason.
    static let cases: [(String, Facts, Place)] = {
        func f(_ layer: Int, _ w: CGFloat, _ h: CGFloat, _ change: (inout Facts) -> Void = { _ in }) -> Facts {
            var facts = Facts(layer: layer, size: CGSize(width: w, height: h)); change(&facts); return facts
        }
        let dock = Place.no("the Dock's, the menu bar's or a notification's")
        return [
            ("a document's window", f(0, 1200, 800), .window),
            ("a full-screen window", f(0, 5120, 1440) { $0.coversScreen = true }, .window),
            ("a small thing at the ordinary level", f(0, 140, 60), .no("too small")),
            ("a helper window of one pixel", f(0, 1, 1), .no("too small")),
            ("Bambu Studio's dialogs", f(8, 480, 480), .dialog),
            ("", f(8, 680, 160), .dialog), ("", f(8, 530, 554), .dialog), ("", f(8, 700, 692), .dialog),
            ("a dialog with a bar and a button", f(8, 400, 90), .dialog),
            ("dictation's question (DictationIM)", f(8, 420, 260) { $0.textInput = true }, .dialog),
            ("a helper of a dialog's", f(8, 1, 1), .no("too small")),
            ("a tool panel", f(3, 220, 500), .window),
            ("a badge that floats", f(3, 48, 48), .no("too small")),
            ("Bambu Studio's drop-downs", f(101, 366, 527), .hung),
            ("", f(101, 205, 286), .hung), ("", f(101, 205, 299), .hung), ("", f(101, 157, 221), .hung),
            ("a program's helper at the menus' level", f(101, 1, 1), .no("too small")),
            ("one nobody can see", f(101, 300, 140) { $0.alpha = 0 }, .no("cannot be seen")),
            ("an overlay of everything at the menus' level", f(101, 5120, 1440) { $0.coversScreen = true }, .no("an overlay of the whole screen")),
            ("an input method's candidates", f(3, 120, 40) { $0.textInput = true }, .hung),
            ("", f(1000, 300, 60) { $0.textInput = true }, .hung),
            ("an input method's own menu-bar extra", f(25, 40, 30) { $0.textInput = true }, dock),
            ("WindowManager's", f(18, 5120, 1440) { $0.coversScreen = true }, .no("an overlay of the whole screen")),
            ("", f(-2147483624, 3840, 1080) { $0.coversScreen = true }, .no("behind the windows")),
            ("the Dock", f(20, 5120, 1440) { $0.coversScreen = true }, .no("an overlay of the whole screen")),
            ("the menu bar", f(24, 5120, 30), dock), ("a menu-bar extra", f(25, 38, 30), dock),
            ("Notification Centre's", f(23, 5120, 1440) { $0.coversScreen = true }, .no("an overlay of the whole screen")),
            ("", f(23, 360, 90), dock), ("a widget on the desktop", f(-2147483601, 360, 180), .no("behind the windows")),
            ("the wallpaper", f(-2147483626, 5120, 1440) { $0.coversScreen = true }, .no("behind the windows")),
            ("a tooltip", f(200, 90, 20), .no("a tooltip, a drag or a screen saver")),
            ("the pointer", f(2147483630, 28, 40), .no("a tooltip, a drag or a screen saver")),
            ("the room in the glasses", f(1000, 3840, 1080) { $0.coversScreen = true }, .no("an overlay of the whole screen")),
            ("macOS asking", f(8, 260, 180) { $0.asker = true }, .asks), ("", f(8, 100, 50) { $0.asker = true }, .asks),
            ("macOS asking for a finger or a password (coreautha)", f(1000, 260, 221) { $0.asker = true }, .asks),
            ("the same of a Mac that is locked", f(2005, 260, 221) { $0.asker = true }, .no("a tooltip, a drag or a screen saver")),
            ("what an asker lays over the whole screen at that level", f(1000, 5120, 1440) { $0.asker = true; $0.coversScreen = true }, .no("an overlay of the whole screen")),
            ("another program's at that level", f(1000, 260, 221), .no("a tooltip, a drag or a screen saver")),
            ("the screen saver", f(1000, 5120, 1440) { $0.coversScreen = true }, .no("an overlay of the whole screen")),
            ("the print panel of SpatiMesh's", f(8, 516, 837) { $0.own = true }, .asks),
            ("and a list it drops", f(101, 200, 120) { $0.own = true }, .hung),
        ]
    }()

    /// Says each case that goes otherwise; how many did.
    static func check() -> Int {
        var failures = 0, name = ""
        func expect(_ what: String, _ ok: Bool) { print((ok ? "ok    " : "FAIL  ") + what); if !ok { failures += 1 } }
        for (what, facts, wanted) in cases {
            if !what.isEmpty { name = what }
            let got = place(facts)
            expect("\(name), layer \(facts.layer), \(Int(facts.size.width))x\(Int(facts.size.height)): \(got)", got == wanted)
        }
        let window = Shown(id: 1, frame: CGRect(x: 100, y: 100, width: 1000, height: 700))
        let dialog = Shown(id: 2, frame: CGRect(x: 300, y: 200, width: 480, height: 480))
        let far = Shown(id: 3, frame: CGRect(x: 2000, y: 100, width: 600, height: 500))
        let by = { (x: CGFloat, y: CGFloat, among: [Shown]) in hangsBy(CGRect(x: x, y: y, width: 205, height: 286), among: among) }
        expect("a list a dialog drops is the dialog's, the window behind it too", by(400, 400, [dialog, window, far]) == 2)
        expect("a list over the window alone is the window's", by(850, 300, [dialog, window, far]) == 1)
        expect("one against its edge is the window's", by(1104, 300, [far, window]) == 1)
        expect("one over neither is the nearest's", by(1200, 300, [far, window]) == 1 && by(1700, 300, [window, far]) == 3)
        expect("with no window of its program's in the room, nobody's", by(400, 400, []) == nil)
        return failures
    }
}
