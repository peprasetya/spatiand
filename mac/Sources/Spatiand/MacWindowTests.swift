//  MacWindowTests.swift — what the list of this Mac's windows decides, for one program.
//
//  `--selftest-list <bundle id or pid>`: every window that program has on screen -- its number, its
//  level, its size -- and what it is to the room: a window, before which other; what hangs by a
//  window and by which; or nothing, and why. **Never a title, nor a picture**: it is for looking at a
//  program that is somebody's, and it does nothing to it.
//
//  `--selftest-window-mode <bundle id> [--for seconds]`: for a made-up program only (`com.example.`;
//  tools/mac-window-test): the room's own handling of windows (`RoomWindows`) with no room made --
//  what would be brought out is, before what is said, and each is captured as in the room. Whenever
//  that changes, each window on show and what is in its picture, told by the colours the made-up
//  windows have. Nothing is pressed or typed and nothing brought forward.
//
//  Started as `open -n -g --stdout <file> Spatiand.app --args ...`: from a shell of ssh's macOS does
//  not let it see the screen.

import AppKit
import CSpatiand

enum MacWindowTests {
    private static func program(_ named: String) -> pid_t? {
        if let pid = pid_t(named) { return pid }
        return NSRunningApplication.runningApplications(withBundleIdentifier: named).first?.processIdentifier
    }

    static func list(_ named: String) async -> Int32 {
        guard let pid = program(named) else { print("list: no such program runs"); return 1 }
        guard MacWindows.allowed(ask: false) else { print("list: Screen Recording is not allowed"); return 1 }
        let listed = await MacWindows.list().filter { $0.pid == pid }
        var kind: [CGWindowID: Bool?] = [:]
        for info in listed {
            kind[info.windowID] = info.prompt ? true : MacWindows.ordinary(info)
            if kind[info.windowID]! != true { MacWindows.isNoWindow(info) }
        }
        let windows = Set(kind.filter { $0.value == true }.keys)
        // As if every window of it were on show.
        MacWindows.setShown(windows, by: "test")
        let all = MacWindows.onScreen()
        let unshared = Set(((CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]]) ?? [])
            .filter { ($0[kCGWindowSharingState as String] as? Int) == 0 }.compactMap { $0[kCGWindowNumber as String] as? CGWindowID })
        var hangs: [CGWindowID: CGWindowID] = [:], children: [CGWindowID: CGWindowID] = [:]
        for w in windows {
            for h in MacWindows.hung(by: w, of: pid, among: all) { hangs[h.id] = w }
            for c in MacWindows.children(of: w, among: all.filter { $0.pid == pid }) ?? [] { children[c] = w }
        }
        for w in all where w.pid == pid || hangs[w.id] != nil {
            let place = MacWindowRule.place(.init(layer: w.layer, size: w.frame.size, alpha: w.alpha, textInput: MacWindows.isTextInput(w.pid), coversScreen: MacWindows.coversScreen(w.frame)))
            var what: String
            if windows.contains(w.id) {
                let its = all.filter { $0.pid == pid && windows.contains($0.id) && $0.id != w.id }.map { MacWindowRule.Shown(id: $0.id, frame: $0.frame) }
                let asks = listed.contains { $0.windowID == w.id && $0.prompt }
                what = asks ? "ASKS, a window at once" : "A WINDOW" + (place == .dialog ? ", a dialog" : "")
                // (What its program lets nobody have a picture of is in the room and blank.)
                if unshared.contains(w.id) { what += " (its program forbids a picture of it)" }
                if w.layer > 0, let before = MacWindowRule.hangsBy(w.frame, among: its) { what += ", before \(before)" }
                if let of = children[w.id] { what += " (the Mac's child of \(of), and left out of its picture)" }
            } else if let by = hangs[w.id] {
                what = "PART of \(by)" + (children[w.id] == by ? " (its child: in its picture by itself)" : "")
            } else if let of = children[w.id] {
                what = "part of \(of), its child"
            } else if case .no(let why) = place {
                what = "not shown: " + why
            } else if place == .hung {
                what = "not shown: none of its program's windows is"
            } else {
                what = "not shown: Accessibility says it is no window"
            }
            print("list: \(w.id) level \(w.layer) \(Int(w.frame.width))x\(Int(w.frame.height)) at \(Int(w.frame.minX)),\(Int(w.frame.minY))\(w.alpha < 1 ? " alpha \(w.alpha)" : ""): \(what)")
        }
        return 0
    }

    /// The made-up windows' colours (tools/mac-window-test/main.swift).
    private static let colours: [(String, (Int, Int, Int))] = [
        ("main", (128, 128, 128)), ("A", (255, 0, 0)), ("B", (255, 128, 0)), ("C", (255, 255, 0)), ("D", (60, 252, 40)), ("E", (0, 255, 255)),
        ("F", (0, 0, 255)), ("G", (255, 0, 255)), ("I", (128, 0, 255)), ("M", (0, 128, 255)),
    ]

    /// Which of them are in a picture, and how much of each, in points.
    private static func held(_ capture: MacCapture) -> String {
        guard let (pixels, _) = capture.current() else { return "no picture yet" }
        CVPixelBufferLockBaseAddress(pixels, .readOnly); defer { CVPixelBufferUnlockBaseAddress(pixels, .readOnly) }
        let (width, height, row) = (CVPixelBufferGetWidth(pixels), CVPixelBufferGetHeight(pixels), CVPixelBufferGetBytesPerRow(pixels))
        let data = CVPixelBufferGetBaseAddress(pixels)!.assumingMemoryBound(to: UInt8.self)
        var found = [Int](repeating: 0, count: colours.count), clear = 0
        for y in stride(from: 0, to: height, by: 2) {
            for x in stride(from: 0, to: width, by: 2) {
                let p = data + y * row + x * 4
                if p[3] < 10 { clear += 1; continue }
                // (The nearest: a display's own colours are not those that were asked for.)
                func far(_ k: (Int, Int, Int)) -> Int { abs(k.0 - Int(p[2])) + abs(k.1 - Int(p[1])) + abs(k.2 - Int(p[0])) }
                if let i = colours.indices.min(by: { far(colours[$0].1) < far(colours[$1].1) }), far(colours[i].1) < 260 { found[i] += 1 }
            }
        }
        let points = 4 / Double(capture.scale * capture.scale)
        func said(_ n: Int) -> Int { Int(Double(n) * points) }
        let part = capture.part.map { p in
            let r = { (r: CGRect) in "\(Int(r.width))x\(Int(r.height)) at \(Int(r.minX)),\(Int(r.minY))" }
            return p.inside.size == p.across ? "" : ", the window \(r(p.inside)), beside \(p.beside.map(r).joined(separator: " and "))"
        } ?? ""
        return "\(width)x\(height)\(part): " + zip(colours, found).filter { said($0.1) > 400 }.map { "\($0.0.0) \(said($0.1))" }.joined(separator: ", ") + (said(clear) > 400 ? ", clear \(said(clear))" : "")
    }

    static func windowMode(_ named: String) async -> Int32 {
        guard named.hasPrefix("com.example."), let pid = program(named) else { print("window mode: only for a made-up program that runs"); return 1 }
        guard MacWindows.allowed(ask: false) else { print("window mode: Screen Recording is not allowed"); return 1 }
        // Nobody else's windows are looked at.
        setenv("SPATIAND_TEST_ONLY_BUNDLE", named, 1)
        let arguments = CommandLine.arguments
        let seconds = arguments.firstIndex(of: "--for").flatMap { arguments.dropFirst($0 + 1).first }.flatMap(Double.init) ?? 8
        let began = Date()
        func say(_ what: String) { print(String(format: "mode: %4.1f s ", Date().timeIntervalSince(began)) + what) }
        let room = RoomWindows.shared
        room.onBroughtOut = { id, before in
            say("\(id) comes out" + (before.map { ", before \($0)" } ?? ""))
            // What a room would say once it is on show.
            room.asked(Int32(SP_WINDOW_SHOWN), id: id, a: 0, b: 0, c: 0)
        }
        room.start()
        try? await Task.sleep(nanoseconds: 1_000_000_000)
        // Its one ordinary window, as if chosen from the room's list; the rest comes by itself.
        guard let main = await MacWindows.list().filter({ $0.pid == pid && $0.layer == 0 }).max(by: { $0.frame.width < $1.frame.width }) else { print("window mode: no window"); return 1 }
        room.bring(main)
        var before = ""
        while Date().timeIntervalSince(began) < seconds {
            try? await Task.sleep(nanoseconds: 300_000_000)
            let now = room.onShowForTests.map { "\n        \($0.id) = window \($0.info.windowID) level \($0.info.layer), picture \(held($0.capture))" }.joined()
            if now != before { before = now; say("on show:" + now) }
        }
        room.clear()
        try? await Task.sleep(nanoseconds: 300_000_000)
        return 0
    }

    /// Run one of these and end the program with what it says.
    static func run(_ body: @escaping () async -> Int32) -> Never {
        let application = NSApplication.shared
        application.setActivationPolicy(.accessory)
        // (The hub that says when windows change, as in the room: `MacCapture` hears through it.)
        WindowEvents.shared.start()
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { Task { let code = await body(); fflush(stdout); exit(code) } }
        application.run()
        exit(0)
    }
}
