//  LocalTests.swift — `Spatiand --selftest-local`: the parts that need no host.
//
//  Folding surround to stereo, and the clipboard's two directions. The clipboard test has a
//  pasteboard of its own: the install script runs this at every install, and what the owner has
//  copied -- text, a picture, files -- is neither read nor written.

import AppKit

enum LocalTests {
    static func run() -> Int32 {
        var failures = 0
        func check(_ name: String, _ ok: Bool) {
            print((ok ? "ok    " : "FAIL  ") + name)
            if !ok { failures += 1 }
        }

        // --- folding to stereo
        func pcm(_ values: [Int16]) -> Data { values.withUnsafeBytes { Data($0) } }
        let stereo = Downmix.stereo(pcm([16384, -16384, 8192, 0]), channels: 2)
        check("stereo passes through untouched", stereo == [0.5, -0.5, 0.25, 0])
        // 7.1.4, one frame, a signal only in the front-right channel: it stays on the right.
        var frame = [Int16](repeating: 0, count: 12); frame[1] = 20000
        let fr = Downmix.stereo(pcm(frame), channels: 12)
        check("front right stays right", fr[0] == 0 && fr[1] > 0.1)
        // Only the rear-left (index 4 in wire order): left.
        frame = [Int16](repeating: 0, count: 12); frame[4] = 20000
        let rl = Downmix.stereo(pcm(frame), channels: 12)
        check("rear left lands left", rl[0] > 0.05 && rl[1] == 0)
        // The LFE is dropped, as a stereo fold always has.
        frame = [Int16](repeating: 0, count: 6); frame[3] = 30000
        let lfe = Downmix.stereo(pcm(frame), channels: 6)
        check("the LFE is not folded in", lfe[0] == 0 && lfe[1] == 0)
        // Full-scale on every channel cannot clip once folded.
        frame = [Int16](repeating: 32767, count: 12)
        let loud = Downmix.stereo(pcm(frame), channels: 12)
        check("everything at full scale stays under clipping", loud.allSatisfy { abs($0) <= 1.0 })

        // --- trackpad gestures
        func fingers(_ n: Int, centre: (Double, Double), spread: Double) -> [GestureRecognizer.Touch] {
            (0..<n).map { i in
                let a = Double(i) / Double(n) * 2 * .pi
                return .init(id: i, x: centre.0 + cos(a) * spread, y: centre.1 + sin(a) * spread)
            }
        }
        func run(_ frames: [[GestureRecognizer.Touch]]) -> GestureRecognizer.Event? {
            var g = GestureRecognizer()
            var t = 0.0
            var result: GestureRecognizer.Event?
            for frame in frames {
                if let e = g.update(frame, at: t) { result = e }
                t += 0.03
            }
            return result
        }
        let lift: [GestureRecognizer.Touch] = []
        let swipeRight3 = (0...12).map { fingers(3, centre: (0.3 + Double($0) * 0.03, 0.5), spread: 0.08) } + [lift]
        check("three fingers swiped right is a swipe right", run(swipeRight3) == .swipe(.right, fingers: 3))
        let swipeUp4 = (0...12).map { fingers(4, centre: (0.5, 0.3 + Double($0) * 0.03), spread: 0.08) } + [lift]
        check("four fingers swiped up is a swipe up", run(swipeUp4) == .swipe(.up, fingers: 4))
        let swipeLeft5 = (0...12).map { fingers(5, centre: (0.7 - Double($0) * 0.03, 0.5), spread: 0.1) } + [lift]
        check("five fingers swiped left is a swipe left", run(swipeLeft5) == .swipe(.left, fingers: 5))
        let pinch4 = (0...10).map { fingers(4, centre: (0.5, 0.5), spread: 0.16 - Double($0) * 0.01) } + [lift]
        check("four fingers drawn together is a pinch", run(pinch4) == .pinch(fingers: 4, spreading: false))
        let spread5 = (0...10).map { fingers(5, centre: (0.5, 0.5), spread: 0.08 + Double($0) * 0.01) } + [lift]
        check("five fingers spread is a spread", run(spread5) == .pinch(fingers: 5, spreading: true))
        let tap3 = (0...4).map { _ in fingers(3, centre: (0.5, 0.5), spread: 0.08) } + [lift]
        check("three fingers touched and lifted is a tap", run(tap3) == .tap(fingers: 3))
        let resting3 = (0...20).map { _ in fingers(3, centre: (0.5, 0.5), spread: 0.08) } + [lift]
        check("three fingers resting a while is nothing", run(resting3) == nil)
        let two = (0...12).map { fingers(2, centre: (0.3 + Double($0) * 0.03, 0.5), spread: 0.08) } + [lift]
        check("two fingers are not for this", run(two) == nil)
        let pinch3 = (0...10).map { fingers(3, centre: (0.5, 0.5), spread: 0.16 - Double($0) * 0.01) } + [lift]
        check("three fingers pinching is not a gesture", run(pinch3) == nil)
        // Fingers landing one after another, the fifth last, are judged as five.
        let staggered = (0...3).map { _ in fingers(3, centre: (0.5, 0.5), spread: 0.1) }
            + (0...3).map { _ in fingers(4, centre: (0.5, 0.5), spread: 0.1) }
            + (0...10).map { fingers(5, centre: (0.5, 0.5), spread: 0.1 + Double($0) * 0.01) } + [lift]
        check("fingers landing one by one are judged as the most that were down", run(staggered) == .pinch(fingers: 5, spreading: true))

        // --- what a device using this Mac has down (`SessionHands`)
        // Control-W in window 1 closes it: both are let go of as it goes, once, and what the device
        // says of them after that finds nothing down.
        var hands = SessionHands()
        let w = SessionHands.Posted(mac: 13, pid: 501)
        hands.pressed(key: 29, in: 1)
        hands.pressed(key: 17, in: 1)
        hands.posted(key: 17, as: w)
        hands.pressed(key: 30, in: 2)
        var up = hands.letGo(of: 1)
        check("a window that goes takes the keys down in it", up.keys == [w] && up.buttons.isEmpty && !hands.has(29) && !hands.has(17) && hands.has(30))
        check("and each is let go of once", hands.released(key: 17) == nil && hands.letGo(of: 1).keys.isEmpty)
        // The release said first, of a window that has closed: the key's own, and Control's is only noted.
        hands.pressed(key: 29, in: 3)
        hands.pressed(key: 17, in: 3)
        hands.posted(key: 17, as: w)
        check("a key let go of is let go of whatever its window", hands.released(key: 17) == w && hands.released(key: 29) == nil && !hands.has(29))
        hands.pressed(button: 0x110, in: 4)
        hands.pressed(button: 0x111, in: 5)
        up = hands.letGo(of: 4)
        check("a button down in a window that goes is let go of", up.buttons == [0x110] && !hands.released(button: 0x110) && hands.buttons.count == 1)
        up = hands.letGo(of: nil)
        check("a session that leaves lets go of all of it", up.buttons == [0x111] && up.keys.isEmpty && hands.keys.isEmpty && hands.buttons.isEmpty)
        // A Shift whose letting go never came, and a key beside it: neither is down once the keyboard has gone elsewhere.
        hands.pressed(key: 42, in: 6)
        hands.pressed(key: 17, in: 6)
        hands.posted(key: 17, as: w)
        hands.pressed(button: 0x110, in: 6)
        check("a keyboard that goes elsewhere lets go of its keys alone", hands.letGoOfKeys() == [w] && hands.keys.isEmpty && hands.letGoOfKeys().isEmpty && hands.buttons.count == 1)

        // --- what is made up for a device says itself what is held (`MacInput.mouseEvent`): the events are made, and none posted.
        // **Only with `--with-a-capital` beside it, by hand**, a capital is typed first, to this program and no other, by which
        // macOS may count Shift as held from then on: whether it does is said. (An install runs these tests, and types nothing.)
        if CommandLine.arguments.contains("--with-a-capital") {
            for down in [true, false] { MacInput.key(code: 0, flags: .shift, down: down, pid: getpid()) }
            usleep(100_000)
            print("note  after a capital macOS counts Shift as \(MacInput.heldByMacOS.contains(.maskShift) ? "held" : "up") for what is made up")
        }
        let bare: [CGEvent?] = [MacInput.mouseEvent(.leftMouseDown, button: .left, at: .zero, clicks: 1, flags: []), MacInput.wheelEvent(dx: 0, dy: 1, at: .zero)]
        let any: CGEventFlags = [.maskShift, .maskControl, .maskAlternate, .maskCommand]
        check("a click with nothing held is no Shift-click, whatever was typed before", bare.allSatisfy { $0.map { $0.flags.isDisjoint(with: any) } ?? false })
        check("and one with Shift held is", MacInput.mouseEvent(.leftMouseDown, button: .left, at: .zero, clicks: 1, flags: .maskShift)?.flags.intersection(any) == .maskShift)

        // --- another tab of a window, to the room and to a device alike (`MacWindows.isTab`); windows
        // that are not there, so that their places are the ones given
        func window(_ id: CGWindowID, _ pid: pid_t, _ x: CGFloat, _ y: CGFloat, _ width: CGFloat, _ height: CGFloat) -> MacWindowInfo {
            MacWindowInfo(windowID: id, pid: pid, bundle: "made.up", app: "Made up", title: "", frame: CGRect(x: x, y: y, width: width, height: height))
        }
        let front = window(0xFFFF_FF01, 501, 100, 80, 900, 600)
        func tab(_ found: MacWindowInfo, there: Bool = false) -> Bool { MacWindows.isTab(found, at: found.frame, of: front, stillThere: there) }
        check("another tab is the window whose place it takes", tab(window(0xFFFF_FF02, 501, 100, 80, 900, 600)))
        check("also as the row of tabs makes it taller", tab(window(0xFFFF_FF02, 501, 100, 52, 900, 628)))
        check("not while that one is on the screen", !tab(window(0xFFFF_FF02, 501, 100, 80, 900, 600), there: true))
        check("nor another program's window, one somewhere else or the same one", !tab(window(0xFFFF_FF02, 502, 100, 80, 900, 600))
            && !tab(window(0xFFFF_FF02, 501, 130, 110, 900, 600)) && !tab(front))

        // --- where a link goes (`MacLinks`): nothing is asked of macOS, nothing opened; the addresses are made up
        for (used, sent) in [(false, false), (true, false), (true, true)] {
            check("a link of Spatiand's own opens in SpatiMesh here, whatever a device has (\(used), \(sent))",
                  MacLinks.places(.pressed(ours: true, used: used, sent: sent)) == [.spatimesh, .browser])
        }
        check("one the device has is opened nowhere here", MacLinks.places(.pressed(ours: false, used: true, sent: true)) == [.device])
        check("one that stays, of an application in use there, opens in the Mac's own browser", MacLinks.places(.pressed(ours: false, used: true, sent: false)) == [.browser, .spatimesh])
        check("every other opens in SpatiMesh here", MacLinks.places(.pressed(ours: false, used: false, sent: false)) == [.spatimesh, .browser])
        check("one the device asks to have opened here: the Mac's own browser", MacLinks.places(.asked) == [.browser, .spatimesh])
        check("one that a device left with: SpatiMesh here", MacLinks.places(.unheard) == [.spatimesh, .browser])
        check("one that comes as Spatiand ends starts nothing of it", MacLinks.places(.ending) == [.browser])
        check("an address of the web is one, its scheme in small letters", MacLinks.web("HTTPS://example.com/A?b=C") == "https://example.com/A?b=C" && MacLinks.web("http://example.com") == "http://example.com")
        check("and nothing else is", ["", "https://", "file:///made/up", "mailto:a@example.com", "example.com", "javascript:0"].allSatisfy { MacLinks.web($0) == nil })
        func used(_ bundles: [String], windows: Set<String> = [], onScreen: Set<String> = [], launched: Set<String> = []) -> String {
            MacLinks.inUse(bundles, windows: windows, onScreen: onScreen, launched: launched).map { "\($0.app) \($0.asker)" } ?? "none"
        }
        check("an application with a window on the device is in use there", used(["mail"], windows: ["mail", "other"]) == "mail 1")
        check("also one the device started, with a window or none yet", used(["mail"], windows: ["mail"], launched: ["mail"]) == "mail 3" && used(["mail"], launched: ["mail"]) == "mail 2")
        check("one on a screen shown there goes by the screen's name", used(["mail"], onScreen: ["mail"], launched: ["mail"]) == MacScreens.bundle + " 3")
        check("a helper's link is its application's", used(["mail.helper", "mail"], windows: ["mail"]) == "mail 1")
        check("and one nobody there sees is not in use", used(["mail"], windows: ["other"], onScreen: ["third"]) == "none" && used([], windows: ["mail"]) == "none")
        func own(_ kept: String?, here: Set<String> = ["kept", "spatiand", "com.apple.Safari"]) -> String? {
            MacLinks.ownBrowser(kept: kept, isOurs: { $0 == "spatiand" }, isHere: { here.contains($0) })
        }
        check("the Mac's own browser is the one before Spatiand", own("kept") == "kept")
        check("Safari with none kept, one that is gone, or Spatiand itself", own(nil) == "com.apple.Safari" && own("gone") == "com.apple.Safari" && own("spatiand") == "com.apple.Safari")
        check("and never Spatiand", own("spatiand", here: ["spatiand"]) == nil)
        check("a link is written without what is in it", HostLink.forLog("https://example.com/made/up?code=SECRET") == "https://example.com")

        // --- the Mac's output while a device uses it (`HostSpeakers`): only what is to be done is asked,
        // no output is read or set
        func output(_ wanted: Bool, taken: Bool = false, now: String?, kept: String? = nil) -> HostSpeakers.Step {
            HostSpeakers.next(wanted: wanted, taken: taken, now: now, mine: "silent", kept: kept)
        }
        check("the Mac is made silent as a device comes, and its output kept", output(true, now: "speakers") == .take(keep: "speakers"))
        check("once, and an output chosen by hand after that is left", output(true, taken: true, now: "silent", kept: "speakers") == .nothing && output(true, taken: true, now: "phones", kept: "speakers") == .nothing)
        check("as the device leaves, what was there before is put back", output(false, taken: true, now: "silent", kept: "speakers") == .giveBack("speakers"))
        check("also by the next Spatiand, where one ended badly", output(false, now: "silent", kept: "speakers") == .giveBack("speakers"))
        check("but nothing over an output chosen by hand", output(false, taken: true, now: "phones", kept: "speakers") == .forget)
        check("nor where the silent one was chosen by hand", output(true, now: "silent") == .nothing && output(false, now: "silent") == .nothing)
        check("not chosen, nothing is done", output(false, now: "speakers") == .nothing)
        check("nor while there is no output to be read", output(true, now: nil) == .nothing && output(false, taken: true, now: nil, kept: "speakers") == .nothing)

        // --- a default device just set (`DefaultDevice.Asked`): macOS changes it a moment after
        var asked = DefaultDevice.Asked<String>()
        check("nothing asked for: what macOS says", asked.last() == nil)
        asked.ask("own", actual: "buddy")
        asked.ask("buddy", actual: "buddy")
        check("put back and set again in one go: the last one asked for", asked.last() == "buddy")
        asked.heard("own")
        check("the first of the two done, the last is still to come", asked.last() == "buddy")
        asked.heard("buddy")
        check("that one done too: what macOS says", asked.last() == nil)
        asked.ask("own", actual: "buddy")
        asked.ask("buddy", actual: "buddy")
        asked.heard("buddy")
        check("both told at once", asked.last() == nil)
        asked.ask("buddy", actual: "own")
        asked.heard("headphones")
        check("another chosen by hand at that moment is not overlooked", asked.last() == nil)
        asked.ask("own", actual: "own")
        check("one that is there already is not waited for", asked.last() == nil)
        asked.ask("buddy", actual: "own", at: Date(timeIntervalSinceNow: -6))
        check("nor one that macOS never made the default", asked.last() == nil)

        // --- the curtain over this Mac's screens while a device uses it (`CurtainRule`): nothing is covered,
        // woken or put to sleep here
        func curtain(up: Bool, attached: Bool = true, asleep: Bool = false, locked: Bool = false, hand: Bool = false, wanted: Bool = true) -> CurtainRule.Step {
            CurtainRule.next(CurtainRule.Now(attached: attached, asleep: asleep, locked: locked, hand: hand, wanted: wanted), up: up)
        }
        let nothing = CurtainRule.Step()
        let stays = CurtainRule.Step(up: true, awake: true)
        let rises = CurtainRule.Step(up: true, awake: true, wake: true)
        let sleeps = CurtainRule.Step(sleep: true)
        check("a device comes with the screens asleep, or they go to sleep while it is here: woken, black, and kept awake", curtain(up: false, asleep: true) == rises)
        check("a device comes with the screens awake: nobody's go black", curtain(up: false) == nothing)
        check("awake under the curtain, it stays", curtain(up: true) == stays)
        check("asleep under it all the same, they are woken again", curtain(up: true, asleep: true) == rises)
        check("the device leaves, or the host stops: down, and to sleep again", curtain(up: true, attached: false) == sleeps)
        check("also where it leaves before they are awake", curtain(up: true, attached: false, asleep: true) == sleeps)
        check("the Mac is locked: the same", curtain(up: true, locked: true) == sleeps)
        check("the setting is turned off: the same", curtain(up: true, wanted: false) == sleeps)
        check("a hand at the Mac: down, and awake for it", curtain(up: true, hand: true) == nothing)
        check("also before macOS has said that they are awake", curtain(up: true, asleep: true, hand: true) == nothing)
        check("and none again until they have slept", curtain(up: false, asleep: true, hand: true) == nothing && curtain(up: false, hand: true) == nothing && curtain(up: false, asleep: true) == rises)
        check("a hand, then the device leaves: they are left awake", curtain(up: false, attached: false, hand: true) == nothing)
        check("a locked Mac is neither woken nor covered", curtain(up: false, asleep: true, locked: true) == nothing)
        check("nor one whose owner does not want it", curtain(up: false, asleep: true, wanted: false) == nothing)
        check("nor one that no device uses", curtain(up: false, attached: false, asleep: true) == nothing && curtain(up: false, attached: false) == nothing)
        func isOwn(_ change: (inout CurtainRule.Screen) -> Void) -> Bool {
            var screen = CurtainRule.Screen(id: 1)
            change(&screen)
            return CurtainRule.isOwn(screen)
        }
        check("a built-in panel and a monitor that is plugged in are the Mac's own", isOwn { $0.builtIn = true } && isOwn { $0.plugged = true })
        check("a screen that nothing speaks for is not", !isOwn { _ in })
        check("nor one of Spatiand's, nor glasses, nor what shows another's picture", !isOwn { $0.spatiands = true; $0.plugged = true } && !isOwn { $0.glasses = true; $0.plugged = true } && !isOwn { $0.mirrors = true; $0.builtIn = true })
        func isHand(sender: Int64, mark: Int64 = 0, still: Bool = false) -> Bool { CurtainRule.isHand(sender: sender, mark: mark, me: 77, still: still) }
        check("the Mac's own mouse and keys are a hand's", isHand(sender: 0))
        check("what Spatiand sends for the device is not, by its mark or by who sent it", !isHand(sender: 77, mark: spatiandEventMark) && !isHand(sender: 0, mark: spatiandEventMark) && !isHand(sender: 77))
        check("another program's is taken for a hand's", isHand(sender: 5) && isHand(sender: 5, mark: 9))
        check("a movement by nothing is nobody's", !isHand(sender: 0, still: true))

        // --- glasses plugged in that get no display (`ReplugRule`): nothing is asked of any glasses
        func replug(_ change: (inout ReplugRule.Now) -> Void) -> ReplugRule.Step {
            var now = ReplugRule.Now()
            change(&now)
            return ReplugRule.next(now)
        }
        check("glasses just plugged in are given a moment", replug { $0.waited = 1 } == .look(4))
        check("then asked to come back in two eyes", replug { $0.waited = 5 } == .twoEyes)
        check("not while they change their mode, which takes three seconds", replug { $0.came = true; $0.waited = 5 } == .look(7) && replug { $0.came = true; $0.waited = 12 } == .twoEyes)
        check("nor before they are open, nor while macOS asks its question", replug { $0.held = false; $0.waited = 20; $0.missing = 20 } == .look(10) && replug { $0.question = true; $0.waited = 20; $0.missing = 20 } == .look(10))
        check("nor with the screens asleep: nothing is woken or said", replug { $0.asleep = true; $0.waited = 99; $0.missing = 99 } == .look(nil))
        check("nor where they were left plugged in and a device uses this Mac", replug { $0.left = true; $0.waited = 20; $0.missing = 20 } == .look(10))
        check("the change of mode is waited for", replug { $0.taken = .twoEyes; $0.waited = 11 } == .look(1))
        check("no display after it: the virtual screen is let go of", replug { $0.taken = .twoEyes; $0.waited = 12 } == .letGo)
        check("not where there is none, or a device is shown it: that is said, and once", replug { $0.taken = .twoEyes; $0.virtual = false; $0.waited = 12; $0.missing = 30 } == .say(.keptBack)
            && replug { $0.taken = .twoEyes; $0.virtual = false; $0.waited = 12; $0.missing = 30; $0.said = .keptBack } == .look(nil))
        check("its going is waited for, not for ever", replug { $0.taken = .letGo; $0.leaving = true; $0.waited = 1 } == .look(4) && replug { $0.taken = .letGo; $0.leaving = true; $0.waited = 5 } == .again)
        check("gone, they are asked once more, asleep or not", replug { $0.taken = .letGo } == .again && replug { $0.taken = .letGo; $0.asleep = true } == .again)
        check("and it is made again whatever came of that", replug { $0.taken = .again; $0.waited = 3 } == .look(9) && replug { $0.taken = .again; $0.waited = 12 } == .bringBack && replug { $0.taken = .again; $0.waited = 12; $0.asleep = true; $0.question = true } == .bringBack)
        check("then what helps is said", replug { $0.taken = .broughtBack; $0.waited = 1; $0.missing = 31 } == .say(.keptBack))
        check("macOS's question is said as that", replug { $0.question = true; $0.missing = 30 } == .say(.question))
        check("glasses that cannot be asked: the cable", replug { $0.held = false; $0.missing = 30 } == .say(.replug))
        check("left dark while a device uses this Mac: that is said, and no plugging in again", replug { $0.left = true; $0.missing = 30 } == .say(.usedElsewhere)
            && replug { $0.left = true; $0.held = false; $0.missing = 30 } == .say(.usedElsewhere))
        check("whatever was done for them before, and whatever macOS asks", replug { $0.left = true; $0.question = true; $0.missing = 30 } == .say(.usedElsewhere)
            && replug { $0.left = true; $0.taken = .twoEyes; $0.missing = 30 } == .say(.usedElsewhere) && replug { $0.left = true; $0.taken = .broughtBack; $0.missing = 30 } == .say(.usedElsewhere))
        check("not before its time, nor with the screens asleep, and once", replug { $0.left = true; $0.missing = 29 } == .look(1) && replug { $0.left = true; $0.asleep = true; $0.missing = 99 } == .look(nil)
            && replug { $0.left = true; $0.missing = 99; $0.said = .usedElsewhere } == .look(nil))
        check("plugged in by hand, they are the room's whoever uses this Mac", replug { $0.waited = 5; $0.missing = 30 } == .twoEyes)
        check("that device gone, they are asked, and what helps is said after all", replug { $0.waited = 12; $0.missing = 99; $0.said = .usedElsewhere } == .twoEyes
            && replug { $0.held = false; $0.missing = 99; $0.said = .usedElsewhere } == .say(.replug) && replug { $0.taken = .broughtBack; $0.missing = 99; $0.said = .usedElsewhere } == .say(.keptBack))
        check("and the next device is not told of again", replug { $0.left = true; $0.missing = 99; $0.said = .replug } == .look(nil))
        check("opened late, they are asked before anything is said", replug { $0.waited = 2; $0.missing = 31 } == .look(3))
        // A plugging in that nothing cures, second by second: each thing once, in this order.
        var plugged = ReplugRule.Now(), at = 0.0, last = 0.0
        var did: [ReplugRule.Step] = []
        while at < 200 {
            plugged.waited = at - last
            plugged.missing = at
            plugged.leaving = plugged.taken == .letGo && at - last < 1
            let step = ReplugRule.next(plugged)
            switch step {
            case .look(let seconds): at += min(seconds ?? 1, 1)
            case .twoEyes: plugged.taken = .twoEyes
            case .letGo: plugged.taken = .letGo; plugged.virtual = false
            case .again: plugged.taken = .again
            case .bringBack: plugged.taken = .broughtBack; plugged.virtual = true
            case .say(let words): plugged.said = words
            }
            if case .look = step { continue }
            did.append(step)
            if case .say = step { continue }
            last = at
        }
        check("nothing cures it: two eyes, the virtual screen gone, once more, there again, said, and no more", did == [.twoEyes, .letGo, .again, .bringBack, .say(.keptBack)])

        // --- banners that come together (`Notices.inTurn`)
        func turns(_ fresh: [String]) -> [String] { Notices.inTurn(fresh) }
        check("two or three notifications at once are shown one after the other", turns(["a", "b"]) == ["a", "b"] && turns(["a", "b", "c"]) == ["a", "b", "c"])
        check("Notification Center opened is not read out", turns(["a", "b", "c", "d"]) == ["a"])

        // --- clipboard
        let board = NSPasteboard(name: .init("id.prasetya.spatiand.selftest.\(getpid())"))
        check("the test's clipboard is not the Mac's", board.name != .general)
        let sync = ClipboardSync(board: board)
        var said: [[String: Any]] = []
        sync.send = { said.append($0) }
        sync.connected = true
        said.removeAll()   // connecting offers what is already on the pasteboard
        sync.fromHost(["Offer": ["mime_types": ["text/plain;charset=utf-8"], "text": "from the host", "bytes": 13]])
        check("a host's text lands on the pasteboard", board.string(forType: .string) == "from the host")
        sync.fromHost(["Offer": ["mime_types": ["image/png"], "text": NSNull(), "bytes": 100]])
        check("a small image is asked for", (said.last?["Clipboard"] as? [String: Any])?["Want"] != nil)
        sync.fromHost(["Offer": ["mime_types": ["image/png"], "text": NSNull(), "bytes": 100_000_000]])
        check("a huge image is left alone", said.count == 1)
        // The Mac copies something: told that it may have (`PasteboardEvents`), it offers it, and a paste there is answered.
        sync.start()
        board.clearContents()
        board.setString("from the mac", forType: .string)
        PasteboardEvents.poke()
        RunLoop.main.run(until: Date().addingTimeInterval(1.0))
        let offer = ((said.last?["Clipboard"] as? [String: Any])?["Offer"] as? [String: Any])
        check("the Mac's text is offered", (offer?["text"] as? String) == "from the mac")
        sync.fromHost(["Want": ["mime_type": "UTF8_STRING"]])
        let data = ((said.last?["Clipboard"] as? [String: Any])?["Data"] as? [String: Any])
        check("a paste is answered with the text",
              (data?["bytes"] as? String).flatMap { Data(base64Encoded: $0) }.flatMap { String(data: $0, encoding: .utf8) } == "from the mac")
        // A password manager's copy (made up): offered without its text, which a paste is given.
        board.clearContents()
        board.setString("made up", forType: .string)
        board.setData(Data(), forType: NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType"))
        PasteboardEvents.poke()
        RunLoop.main.run(until: Date().addingTimeInterval(1.0))
        let secret = ((said.last?["Clipboard"] as? [String: Any])?["Offer"] as? [String: Any])
        check("a password is offered without its text", secret?["text"] is NSNull && (secret?["mime_types"] as? [String])?.count == 2)
        sync.fromHost(["Want": ["mime_type": "text/plain;charset=utf-8"]])
        let given = ((said.last?["Clipboard"] as? [String: Any])?["Data"] as? [String: Any])
        check("and given to a paste",
              (given?["bytes"] as? String).flatMap { Data(base64Encoded: $0) }.flatMap { String(data: $0, encoding: .utf8) } == "made up")
        // One copied on the other end: promised, and asked for when something pastes it -- another program, as every
        // paste of it is (this one started once more, as `pbpaste` reads none but the Mac's own). The answer comes through the main queue, as the room's and a host's do.
        let password: [String: Any] = ["Offer": ["mime_types": ["text/plain;charset=utf-8", "x-kde-passwordManagerHint"], "text": NSNull(), "bytes": 0]]
        said.removeAll()
        sync.send = { message in
            said.append(message)
            DispatchQueue.main.async {
                sync.fromHost(["Data": ["mime_type": "text/plain;charset=utf-8", "bytes": Data("made up too".utf8).base64EncodedString()]])
            }
        }
        sync.fromHost(password)
        check("a host's password is promised, and not asked for", said.isEmpty && board.types?.contains(NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType")) == true)
        let paste = Process(), pasted = Pipe()
        paste.executableURL = Bundle.main.executableURL
        paste.arguments = ["--pasteboard-text", board.name.rawValue]
        paste.standardOutput = pasted
        var text = "(the paste did not start)"
        if (try? paste.run()) != nil {
            while paste.isRunning { RunLoop.main.run(until: Date().addingTimeInterval(0.05)) }
            text = String(decoding: pasted.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        }
        check("and asked for once by a paste, which is given it", text == "made up too" && said.count == 1)
        // A newer copy takes its place, and the promise is not fetched for that, whichever of this app's ends puts it there.
        sync.fromHost(password)
        said.removeAll()
        ClipboardSync(board: board).fromHost(["Offer": ["mime_types": ["text/plain;charset=utf-8"], "text": "newer", "bytes": 5]])
        check("a newer copy takes its place", said.isEmpty && board.string(forType: .string) == "newer")

        // --- hot keys: whether the chords can be had here is a fact about this Mac, not a pass/fail
        let keys = Hotkeys()
        keys.enable()
        print("note  Ctrl-Space registered: \(keys.status[.menu] == true), Ctrl-Tab registered: \(keys.status[.settings] == true)")
        keys.disable()

        board.releaseGlobally()
        print(failures == 0 ? "all passed" : "\(failures) failed")
        return failures == 0 ? 0 : 1
    }
}
