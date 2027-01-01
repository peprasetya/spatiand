//  OwnScreen.swift — a window of the room's, shown on a monitor beside the glasses.
//
//  The owner, 2026-12-01: "On device with screen, deck, beam-pro, even if my Mac mini attached to
//  external screen along with the glass (not counting the virtual display), allow a window to
//  display on the physical screen" -- to scan a QR code that is in the glasses with a phone, and
//  to show a window to somebody who is not wearing them. On the Deck it is the Deck's own panel,
//  on the Beam Pro the phone's; on a Mac it is a monitor: a display that is neither the glasses
//  nor the virtual screen Spatiand makes.
//
//  The room's settings offer it while there is such a monitor (`sp_screen_available`). Chosen, the
//  room asks for a window (`SP_SCREEN_SHOW`): one is made over the whole of that monitor, black,
//  and its layer handed over (`sp_screen`) for the room to draw the shown window into, as large
//  as fits -- the same drawing as the Deck's panel and the phone's. Chosen again, or the window
//  closed in the room, it is asked to go (`SP_SCREEN_HIDE`), and the monitor is the Mac's again.

import AppKit
import CSpatiand

final class OwnScreen {
    static let shared = OwnScreen()
    private var window: NSWindow?
    /// The monitor it is on.
    private var shownOn: CGDirectDisplayID = 0
    private var watching = false
    private var said: Bool?

    private static func id(of screen: NSScreen) -> CGDirectDisplayID {
        (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value ?? 0
    }

    /// The monitor a window would be shown on: the first screen that is neither the glasses nor
    /// the virtual one. The Mac's own built-in screen counts, a MacBook's being a screen the
    /// buddy is not looking through.
    static func monitor() -> NSScreen? {
        NSScreen.screens.first { screen in
            let id = Self.id(of: screen)
            return id != 0 && !GlassesScreen.isGlasses(id) && id != MacScreens.virtualDisplay
        }
    }

    /// Tell the room whether there is one, now and whenever the Mac's screens change.
    func watch() {
        tell()
        guard !watching else { return }
        watching = true
        NotificationCenter.default.addObserver(forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main) { [weak self] _ in
            guard let self else { return }
            self.tell()
            // The monitor it was on has gone: so has the window, and the room is told -- also where there is
            // another: what was chosen to be seen on the one is not put on the other unasked.
            if self.window != nil, !NSScreen.screens.contains(where: { Self.id(of: $0) == self.shownOn }) { self.hide() }
        }
    }

    private func tell() {
        let there = Self.monitor() != nil
        if said != there {
            said = there
            print("own screen: \(there ? "a monitor beside the glasses; a window can be shown on it" : "no monitor beside the glasses")")
        }
        sp_screen_available(there)
    }

    /// Make the window over the monitor and hand its layer to the room.
    func show() {
        hide()
        guard let screen = Self.monitor() else { print("own screen: asked to show a window, and there is no monitor"); return }
        let frame = screen.frame
        let w = NSWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
        w.isReleasedWhenClosed = false
        // Over everything on that monitor: it is being shown to somebody, or to a camera.
        w.level = .screenSaver
        w.backgroundColor = .black
        w.isOpaque = true
        w.ignoresMouseEvents = true
        w.collectionBehavior = [.canJoinAllSpaces, .stationary, .fullScreenNone]
        // A layer of the app's own, for the compositor's driver to put its Metal layer in: as
        // the glasses' window has (GlassesScreen).
        let scale = screen.backingScaleFactor
        let layer = CALayer()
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
        shownOn = Self.id(of: screen)
        let pixels = (Int32(frame.width * scale), Int32(frame.height * scale))
        sp_screen(Unmanaged.passUnretained(layer).toOpaque(), pixels.0, pixels.1)
        print("own screen: a window of \(pixels.0)x\(pixels.1) on display \(Self.id(of: screen)) for the room to show a window in")
    }

    /// Take it away. The room stops drawing into the layer before the window goes.
    func hide() {
        guard let w = window else { return }
        window = nil
        sp_screen_gone()
        w.orderOut(nil)
        w.close()
        print("own screen: the monitor is the Mac's again")
    }
}
