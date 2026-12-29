// A made-up Mac program with one window of each kind, for `Spatiand --selftest-list` and
// `--selftest-window-mode` (mac/Sources/Spatiand/MacWindowTests.swift). Built and run by run.sh.
//
//     macwintest <letters> <seconds> [<letters>@<from second>+<for seconds> ...]
//
// The main window is always there; each letter is one more (`window`, below). For a Mac that is in
// use: the program never becomes the active one, its windows let the pointer through, and those at
// the ordinary level say for their first seconds that they are floating system windows, so that a
// room running on this Mac passes them over and none comes out in it.
import AppKit
let began = Date()
final class W: NSPanel {
    var plain = false                 // layer 0: hides from a running room at first
    var kind: NSAccessibility.Subrole?
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
    override func accessibilitySubrole() -> NSAccessibility.Subrole? {
        if plain, Date().timeIntervalSince(began) < 5 { return .systemFloatingWindow }
        return kind ?? super.accessibilitySubrole()
    }
}
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let letters = CommandLine.arguments.dropFirst().first ?? "ABCDEFGHIJKL"
let seconds = CommandLine.arguments.dropFirst(2).first.flatMap(Double.init) ?? 12
let screen = NSScreen.screens[0].visibleFrame
let o = NSPoint(x: screen.minX + 200, y: screen.maxY - 900)
func make(_ r: NSRect, _ level: Int, _ style: NSWindow.StyleMask, _ c: (CGFloat, CGFloat, CGFloat), kind: NSAccessibility.Subrole? = nil) -> W {
    let w = W(contentRect: NSRect(x: o.x + r.minX, y: o.y + r.minY, width: r.width, height: r.height), styleMask: style, backing: .buffered, defer: false)
    w.level = NSWindow.Level(rawValue: level)
    w.colorSpace = .sRGB
    let v = NSView(frame: NSRect(origin: .zero, size: r.size)); v.wantsLayer = true
    v.layer?.backgroundColor = CGColor(srgbRed: c.0, green: c.1, blue: c.2, alpha: 1)
    w.contentView = v
    w.hasShadow = false; w.ignoresMouseEvents = true; w.hidesOnDeactivate = false; w.kind = kind
    w.isReleasedWhenClosed = false; w.title = "made up"
    return w
}
let titled: NSWindow.StyleMask = [.titled, .closable], bare: NSWindow.StyleMask = [.borderless, .nonactivatingPanel]
let main = make(NSRect(x: 0, y: 0, width: 600, height: 400), 0, [.titled, .closable, .resizable, .nonactivatingPanel], (0.5, 0.5, 0.5), kind: .standardWindow)
main.plain = true
main.orderBack(nil); main.orderFrontRegardless()
var kept: [W] = [main]
func show(_ w: W, _ letter: String, child: Bool = false) {
    if child { main.addChildWindow(w, ordered: .above) }
    w.orderFrontRegardless(); kept.append(w)
    print("\(letter) \(w.windowNumber) level \(w.level.rawValue) \(Int(w.frame.width))x\(Int(w.frame.height))")
}
print("main \(main.windowNumber) pid \(getpid())")
func window(_ l: Character) { switch l {
case "A": show(make(NSRect(x: 60, y: 80, width: 360, height: 180), 8, titled, (1, 0, 0), kind: .dialog), "A")          // dialog over
case "B": show(make(NSRect(x: 700, y: 200, width: 360, height: 180), 8, titled, (1, 0.5, 0), kind: .dialog), "B")      // dialog beside
case "C": show(make(NSRect(x: -160, y: 60, width: 180, height: 260), 3, [.titled, .utilityWindow, .nonactivatingPanel], (1, 1, 0)), "C") // tool panel
case "D": show(make(NSRect(x: 300, y: 60, width: 200, height: 160), 101, bare, (0, 1, 0)), "D")                       // list, inside
case "E": show(make(NSRect(x: 480, y: -120, width: 220, height: 200), 101, bare, (0, 1, 1)), "E")                     // list, past the edge
case "F": show(make(NSRect(x: 760, y: -60, width: 200, height: 180), 101, bare, (0, 0, 1)), "F")                      // list, on its own
case "G": show({ let w = make(NSRect(x: 100, y: -140, width: 220, height: 200), 0, bare, (1, 0, 1)); w.plain = true; return w }(), "G", child: true)
case "I": show(make(NSRect(x: 40, y: 200, width: 300, height: 140), 8, titled, (0.5, 0, 1), kind: .dialog), "I", child: true) // a wx modal: level 8 and a child
case "J": show(make(NSRect(x: 420, y: 380, width: 70, height: 18), 200, bare, (0, 0.5, 0)), "J")                      // tooltip
case "K": show(make(NSRect(x: 20, y: 20, width: 1, height: 1), 101, bare, (0, 0, 0)), "K")
case "L": show({ let w = make(NSRect(x: 0, y: -300, width: 300, height: 140), 101, bare, (0, 0, 0)); w.alphaValue = 0; return w }(), "L")
case "M": show(make(NSRect(x: 500, y: 300, width: 220, height: 160), 101, bare, (0, 0.5, 1)), "M", child: true)      // list, a child
case "N": show(make(NSRect(x: -o.x, y: -o.y, width: NSScreen.screens[0].frame.width, height: NSScreen.screens[0].frame.height), 18, bare, (0, 0, 0)), "N") // never drawn opaque: see below
case "H":
    let s = make(NSRect(x: 0, y: 0, width: 300, height: 140), 0, titled, (0.6, 0.3, 0.1)); s.plain = true
    main.beginSheet(s) { _ in }; kept.append(s); print("H \(s.windowNumber) sheet")
default: break }
for w in kept where w.level.rawValue == 18 { w.isOpaque = false; w.backgroundColor = .clear; w.contentView = nil } }
for l in letters { window(l) }
// More of them later, for a while: "B@12+6" is B from the twelfth second, put away (not closed) six seconds after.
for later in CommandLine.arguments.dropFirst(3) {
    let parts = later.split(whereSeparator: { "@+".contains($0) }).map(String.init)
    DispatchQueue.main.asyncAfter(deadline: .now() + Double(parts[1])!) {
        for l in parts[0] {
            window(l)
            let it = kept.last!
            DispatchQueue.main.asyncAfter(deadline: .now() + Double(parts[2])!) { if it.parent != nil { main.removeChildWindow(it) }; it.orderOut(nil) }
        }
    }
}
fflush(stdout)
DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { exit(0) }
app.run()
