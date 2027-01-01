//  RoomWindows.swift — windows of this Mac's own applications, in the room.
//
//  A window brought into the room is captured (`MacCapture`) and each picture handed to the
//  compositor as it is, a GPU surface with nothing copied (`sp_window_picture`). There it is an
//  ordinary window: the compositor frames it, moves it, pushes it away and points at it, and what
//  the buddy does *inside* it comes back here as "the pointer is at this pixel of window 7",
//  "this key went down" -- which is then done to the real window.
//
//  **Done as a person at the Mac would do it.** The real pointer is put over that spot of the real
//  window and the click happens there, with the application in front. Events addressed to a
//  window in the background were tried first and most things took them; what did not -- pop-up
//  buttons in Electron applications, anything that asks the system where the mouse is -- is a
//  long tail not worth chasing. A real click at a real place is what every application handles.
//  The Mac's own screen is out of sight while this happens, so its pointer moving there is not
//  something the buddy sees.

import AppKit
import ApplicationServices
import CSpatiand
import CoreVideo

final class RoomWindows {
    static let shared = RoomWindows()

    private struct Entry {
        var info: MacWindowInfo
        /// Capturing only while the window is on show in the room.
        var capture: MacCapture?
        /// Scans in a row that did not find it on the Mac.
        var missed = 0
        /// Another window's child on the Mac when it came out: a dialog, whatever its level.
        var child = false
    }

    /// Everything here is touched on this queue only: the compositor's callbacks arrive on its
    /// own threads, in the order things happened, and are done in that order.
    private let queue = DispatchQueue(label: "spatiand.roomwindows", qos: .userInteractive)
    private var entries: [UInt32: Entry] = [:]
    private var nextID: UInt32 = 1
    /// Applications whose windows are brought in as they open.
    private var following: Set<String> = []
    /// **A screen in the room stands for the windows on it.** Pulled in, it is the Mac's
    /// desktop as it is, every window where the Mac has it; and there a window covered by
    /// another, or moved off the screen, can be got at, which in the room on its own it often
    /// could not (the owner, 2026-11-10). So while a screen is on show its windows are not in
    /// the room twice: those on show are put away into the list, new ones do not come out, and
    /// when the screen goes back those put away come back where they were. One chosen from the
    /// list by hand still comes out.
    ///
    /// **And there the Mac is left to itself** (the owner, 2026-11-11: "when screen is pulled to
    /// the room, make it as native mac, don't override mac behaviour. if the screen hidden, then
    /// spatiand override the mac behaviour"). A window on a screen that is on show is not brought
    /// forward, made the active one or moved by the room on its own account -- the room giving
    /// it the keys, a scan finding it in front -- only when the buddy presses, types or scrolls
    /// in that window's own picture in the room. See `focus`, `rescan`, `follow`.
    ///
    /// The screens on show, by their entry, and the display each was asked for as
    /// (`MacScreens.virtualToBe` for the virtual one). **Not the display's number then**: the
    /// virtual screen is made anew at a lock and comes back as another number (8, 11, 14 in one
    /// evening), and what is on show is asked afresh each time (`displaysOnShow`).
    private var screensOnShow: [UInt32: CGDirectDisplayID] = [:]
    /// The window the room has given the keys without bringing it forward on the Mac, because
    /// its screen is in the room: brought forward at the first key typed into it.
    private var raiseDue: UInt32?
    /// Where the button went down in a screen, until the pointer has left that spot: a head
    /// that is never quite still made every click there a short drag.
    private var pressedInScreenAt: CGPoint?
    /// The windows put away because a screen they are on came out.
    private var putAwayForScreen: Set<UInt32> = []
    /// Whether the room is listening for the Mac's windows coming and going (`start`), and what
    /// to give `WindowEvents` and `DisplayEvents` to stop. On the main thread.
    private var watching = false
    private var windowsHeard: Int?
    private var displaysHeard: Int?
    /// How many times everything was taken out of the room (`clear`), counted on the main thread and on the
    /// queue: a look begun before that is not taken after it.
    private var clearedOnMain = 0
    private var clearedHere = 0
    /// A look a moment later is due, for what one look could not settle (`lookAgainLater`).
    private var againDue = false
    /// Whether the windows open when the room began have been listed: from then on a new one is shown.
    private var scanned = false
    /// Every window seen on the Mac's screen since the room began: one not among them is one
    /// that has just come on screen, and comes out. A window that was missing from one scan
    /// and is back is not new. **Not told by its number** -- macOS numbers windows upwards,
    /// but an application makes some long before it shows them: Finder's Connect to Server,
    /// a tab Chrome lets be dragged out into a window of its own, an extension's window. Each
    /// came on screen numbered below windows already seen and waited in the list.
    private var seen: Set<CGWindowID> = []
    /// Windows that are not windows in their own right, so as not to ask about them again.
    private var passedOver: Set<CGWindowID> = []
    /// macOS's questions that no capture is given, told of in words now (`rescan`).
    private var unpictured: [CGWindowID] = []
    /// Windows whose kind could not be told yet, and when they were first seen: asked again
    /// each scan for a few seconds before being passed over.
    /// Whether it was a window opened while the room was going is kept with it: by the time
    /// it is told, it is among those `seen`.
    private var untold: [CGWindowID: (since: Date, opened: Bool)] = [:]
    private var focused: UInt32 = 0
    /// The modifier keys the room has pressed and not yet let go, as this Mac's key codes: the
    /// real keyboard's, and those the room presses itself -- the on-screen keyboard's shift, the
    /// shift dictation holds for a capital or a question mark. Each key posted carries them, as
    /// the Beam Pro's apps' keys carry their meta state (crates/spatiand-android, `meta_after`).
    private var heldModifiers = Set<UInt16>()
    /// The window the Mac had in front at the last scan.
    private var macFront: CGWindowID?
    /// Where the pointer is in each window, in its pixels, as last said.
    private var at: [UInt32: CGPoint] = [:]
    private var down: Set<UInt32> = []
    /// Windows to be kept within reach once the button is let go (`keepWithinReach`): one each,
    /// however often they settled while it was down.
    private var reachAfterRelease: Set<UInt32> = []
    /// A drag begun in one of these windows that has gone on over another of them: the one it
    /// is over now (`dragOver`). Nil while it is in the window the button went down in.
    private var dragRef: UInt32?
    /// The drag's pointer is on none of these windows: the Mac's drag waits where it is.
    private var dragOff = false
    /// The window whose drag is offered to an application of the room's as a drag of the
    /// room's (`SP_MAC_DRAG_IN_ROOM`): the Mac's own waits, and is called off when that ends.
    private var roomDrag: UInt32?
    /// The drag pasteboard's count when the button went down, and whether the room has been
    /// told what the drag begun since carries (`tellDragged`).
    private var dragBoardAtPress = 0
    private var draggedTold = false
    private var draggedAsked = Date.distantPast
    /// The same, for `dragLag`, which is asked from the tap's thread.
    private var dragAway = false
    private var lastClick: (Date, CGPoint, Int) = (.distantPast, .zero, 0)
    private let source: CGEventSource? = {
        let source = CGEventSource(stateID: .hidSystemState)
        // Without this, each event posted silences the real mouse for a quarter of a second:
        // over a window of this Mac's, where the pointer is posted as it moves, the trackpad
        // all but stopped moving it.
        source?.localEventsSuppressionInterval = 0
        source?.setLocalEventsFilterDuringSuppressionState([.permitLocalMouseEvents, .permitLocalKeyboardEvents, .permitSystemDefinedEvents], state: .eventSuppressionStateSuppressionInterval)
        return source
    }()
    /// Whether the room's pointer is inside one of these windows now. Read from the event tap.
    private let insideLock = NSLock()
    private var insideNow = false
    var pointerInside: Bool {
        insideLock.lock()
        defer { insideLock.unlock() }
        return insideNow
    }
    private func setInside(_ on: Bool) {
        insideLock.lock()
        insideNow = on
        insideLock.unlock()
    }

    /// The windows in the room, for the menu.
    /// Whether a window is on show in the room.
    func has(_ windowID: CGWindowID) -> Bool {
        insideLock.lock()
        defer { insideLock.unlock() }
        return showing.contains { $0.info.windowID == windowID }
    }

    /// The applications with a window on show, and a process of each: whose sound is placed.
    var onShow: [String: pid_t] {
        insideLock.lock()
        defer { insideLock.unlock() }
        var out: [String: pid_t] = [:]
        for (_, info) in showing where !info.bundle.isEmpty && info.display == nil { out[info.bundle] = info.pid }
        return out
    }

    /// Whether a screen is among what is on show: its sound is everything else's.
    var screenOnShow: Bool {
        insideLock.lock()
        defer { insideLock.unlock() }
        return showing.contains { $0.info.display != nil }
    }

    /// The windows on show, kept for whoever asks from another thread. **Nothing waits for the
    /// queue**: it does things to other applications that take as long as those applications
    /// like, and the main thread -- which is where the mouse and keyboard come in -- waiting
    /// behind that is a pointer that has stopped and a button that never comes up.
    private var showing: [(id: UInt32, info: MacWindowInfo)] = []
    private var shownCaptures: [UInt32: MacCapture] = [:]
    private func publish() {
        let now = entries.filter { $0.value.capture != nil }.map { (id: $0.key, info: $0.value.info) }
        var captures: [UInt32: MacCapture] = [:]
        for (id, entry) in entries { if let capture = entry.capture { captures[id] = capture } }
        insideLock.lock()
        shownCaptures = captures
        showing = now
        insideLock.unlock()
        // What is a window of its own in the room is not part of another's picture, and what goes
        // may have been in one: each capture of its program's looks (`MacCapture.lookSoon`).
        let ids = Set(now.filter { $0.info.display == nil }.map(\.info.windowID))
        if ids != lastShown {
            let changed = ids.symmetricDifference(lastShown)
            lastShown = ids
            MacWindows.setShown(ids, by: "room")
            for capture in captures.values where !changed.contains(capture.info.windowID) || changed.count > 1 { capture.lookSoon() }
        }
        // Whose sound is placed follows what is on show (`Room`'s sound).
        let sounding = Set(now.filter { $0.info.display == nil }.map(\.info.bundle)).union(now.contains { $0.info.display != nil } ? [MacScreens.bundle] : [])
        if sounding != lastSounding {
            lastSounding = sounding
            onShowChanged?()
        }
    }
    private var lastSounding: Set<String> = []
    private var lastShown: Set<CGWindowID> = []
    /// Said, off the main thread, when which applications have a window on show, or whether a
    /// screen is, has changed.
    var onShowChanged: (() -> Void)?

    /// The window the left button is down in, while it is: a drag there is the real mouse's.
    private var dragIn: UInt32?
    private func setDragOff(_ off: Bool) {
        dragOff = off
        insideLock.lock()
        dragAway = off
        insideLock.unlock()
    }
    private func noteDrag(_ id: UInt32?) {
        insideLock.lock()
        dragIn = id
        insideLock.unlock()
    }

    /// While a drag is going on in one of these windows: how far the room's pointer is from
    /// where the Mac's real cursor is, in the window's pixels (nil with no drag, or no way to say).
    func dragLag(cursor: CGPoint) -> CGPoint? {
        insideLock.lock()
        let id = dragIn
        let info = id.flatMap { id in showing.first { $0.id == id } }
        let at = id.flatMap { pointerNow[$0] }
        let capture = id.flatMap { shownCaptures[$0] }
        insideLock.unlock()
        guard id != nil, info != nil, !dragAway else { return nil }
        guard let at, let capture else { return .zero }
        let inWindow = capture.pixel(at: cursor)
        return CGPoint(x: inWindow.x - at.x, y: inWindow.y - at.y)
    }

    /// For tests: where the room's pointer is in a window, in its picture's pixels.
    func pointerIn(_ windowID: CGWindowID) -> CGPoint? {
        insideLock.lock()
        defer { insideLock.unlock() }
        guard let id = showing.first(where: { $0.info.windowID == windowID })?.id else { return nil }
        return pointerNow[id]
    }
    private var pointerNow: [UInt32: CGPoint] = [:]
    /// Where the room's pointer is on the Mac's screen, in points, while it is in a screen.
    private var inScreenAt: CGPoint?

    /// While the room's pointer is in a screen of this Mac's: where, in the Mac's points.
    func screenPointer() -> CGPoint? {
        insideLock.lock(); defer { insideLock.unlock() }
        return inScreenAt
    }

    /// Where the pointer has been sent: until the room says, this is where it is.
    func noteScreenPointer(_ p: CGPoint) {
        insideLock.lock(); defer { insideLock.unlock() }
        if inScreenAt != nil { inScreenAt = p }
    }

    private func setScreenPointer(_ p: CGPoint?) {
        insideLock.lock(); defer { insideLock.unlock() }
        inScreenAt = p
    }
    private func notePointer(_ id: UInt32, _ p: CGPoint?) {
        insideLock.lock()
        pointerNow[id] = p
        insideLock.unlock()
    }

    /// For tests: whether a drag of the Mac's is offered to an application of the room's now.
    /// Waits for this queue, so not to be called from it.
    var offeredInRoom: Bool { queue.sync { roomDrag != nil } }

    /// For tests: the room's number of a window that is on show.
    func roomID(of windowID: CGWindowID) -> UInt32? {
        insideLock.lock()
        defer { insideLock.unlock() }
        return showing.first { $0.info.windowID == windowID }?.id
    }

    /// For tests: the room's number and the details of an application's window that is on show.
    func shownWindow(bundle: String) -> (id: UInt32, info: MacWindowInfo)? {
        insideLock.lock()
        defer { insideLock.unlock() }
        return showing.first { $0.info.bundle == bundle }
    }

    /// A drag by a window's corner asks for a new size with every frame, and a real window takes
    /// a good part of a second over each. So while the sizes keep coming the picture is only
    /// stretched, which the room does by itself, and the real window is resized once, to the last
    /// size asked for, when they stop: the button let go, or the hand held still.
    private let sizes = SettledResize()

    private func wantSize(_ id: UInt32, width: Double, height: Double) {
        sizes.want(id) { [self] in
            insideLock.lock()
            let info = showing.first { $0.id == id }?.info
            insideLock.unlock()
            guard let info else { return }
            // A question of macOS's own (Touch ID, a password: `MacWindows.listed`) is as large
            // as macOS makes it. It is not this program's to size, and macOS refuses the try
            // (seen 2026-12-29: "was 260x221 ... now 1280x800 -- refused").
            guard !info.prompt else { return }
            let scale = NSScreen.main?.backingScaleFactor ?? 2
            let size = CGSize(width: width / scale, height: height / scale)
            // On a screen that is in the room it is the buddy's to put and size as on any Mac.
            // Anywhere else it is given as near as the pointer can then use all of:
            // `MacWindows.keepWithinReach`.
            if queue.sync(execute: { onScreenInRoom(info) }) { MacWindows.resize(info, toPoints: size) }
            else { MacWindows.keepWithinReach(info, wanted: size, besides: Room.shared.screen.display) }
        }
    }

    // MARK: dialogs and tool panels

    /// For tests with no room: told what is brought out, and before what.
    var onBroughtOut: ((UInt32, UInt32?) -> Void)?
    /// For tests: what is on show, by the room's numbers. Waits for this queue.
    var onShowForTests: [(id: UInt32, info: MacWindowInfo, capture: MacCapture)] {
        queue.sync { entries.compactMap { id, e in e.capture.map { (id, e.info, $0) } }.sorted { $0.id < $1.id } }
    }

    /// Bring a window that is listed out onto show. **A dialog or a panel comes out before the
    /// window it belongs to** (its parent on the Mac, or `belongsTo`), which is where a person at the Mac finds it, and not
    /// wherever they happen to look in the room as it opens.
    private func comeOut(_ id: UInt32, _ info: MacWindowInfo) {
        let above = MacWindows.parent(of: info.windowID)
        entries[id]?.child = above != nil
        let parent = entries.first { above != nil && $0.value.info.windowID == above && $0.value.capture != nil }?.key ?? (info.layer > 0 ? belongsTo(info) : nil)
        if let parent {
            print("windows: \(info.app)'s window \(info.windowID), at level \(info.layer), comes out before \(entries[parent]?.info.app ?? "?")'s (\(parent))")
            sp_window_show_before(id, parent)
        } else { sp_window_show(id) }
        onBroughtOut?(id, parent)
    }

    /// The window on show that a dialog or a panel belongs to: of its own program's, the one it
    /// lies over on the Mac, or the nearest; for a program with none in the room -- the system's
    /// text input asking whether to begin dictation -- the one that has the keys.
    private func belongsTo(_ info: MacWindowInfo) -> UInt32? {
        let shown = Dictionary(entries.filter { $0.value.capture != nil && $0.value.info.display == nil && $0.value.info.windowID != info.windowID }
            .map { ($0.value.info.windowID, $0.key) }, uniquingKeysWith: { first, _ in first })
        guard !shown.isEmpty else { return nil }
        let its = MacWindows.onScreen().filter { $0.pid == info.pid && shown[$0.id] != nil }.map { MacWindowRule.Shown(id: $0.id, frame: $0.frame) }
        if let over = MacWindowRule.hangsBy(info.frame, among: its) { return shown[over] }
        guard let entry = entries[focused], entry.capture != nil, entry.info.display == nil else { return nil }
        return focused
    }

    // MARK: the Mac's windows, all of them

    /// **Every window open on this Mac is in the room's list of windows, put away.** They are
    /// announced as they are found and cost nothing while they are only listed; one is captured
    /// from the moment it is brought out -- from that list, from the launcher by opening its
    /// application, or from the app's menu -- until it is put away again.
    ///
    /// **Looked at when the Mac says something changed, not every two seconds** (the owner,
    /// 2026-12-08: "could it just check event based?"): a window opened, closed, retitled,
    /// minimised or focused, an application launched, quit, brought forward or hidden, another
    /// space, a display come or gone (`WindowEvents`, `DisplayEvents`); and after a click or a
    /// Command key in one of these windows (`rescanSoon`), and a menu chosen. An application
    /// that cannot be listened to has its new windows found at the next of those.
    func start() {
        DispatchQueue.main.async { [self] in
            guard !watching else { return }
            watching = true
            WindowEvents.shared.start()
            windowsHeard = WindowEvents.shared.onWindows { [weak self] _ in self?.queue.async { self?.rescanSoon() } }
            displaysHeard = DisplayEvents.subscribe { [weak self] _, _ in self?.queue.async { self?.rescanSoon() } }
            rescan()
        }
    }

    /// What one look cannot settle is looked at again a moment later, and only while it lasts:
    /// a window missing from one listing (gone after two), one whose kind cannot be told yet.
    private func lookAgainLater() {
        guard !againDue else { return }
        againDue = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) { [self] in
            queue.async { self.againDue = false }
            rescan()
        }
    }

    /// Announce a window, on this queue. Returns its number in the room.
    private func announce(_ info: MacWindowInfo, hidden: Bool) -> UInt32 {
        if let known = entries.first(where: { $0.value.info.windowID == info.windowID })?.key { return known }
        let id = nextID
        nextID += 1
        entries[id] = Entry(info: info, capture: nil)
        let scale = NSScreen.main?.backingScaleFactor ?? 2
        sp_window_open(id, info.bundle, info.title.isEmpty ? info.app : info.app + " \u{2014} " + info.title,
                       UInt32(info.frame.width * scale), UInt32(info.frame.height * scale), hidden)
        return id
    }

    /// Bring one window out, in front of the buddy.
    func bring(_ info: MacWindowInfo) {
        queue.async { [self] in
            let id = announce(info, hidden: true)
            comeOut(id, info)
        }
    }

    /// Bring out every window an application has, and the ones it opens from now on.
    func follow(bundle: String) {
        queue.async { [self] in
            following.insert(bundle)
            var left = 0
            for (id, entry) in entries where entry.info.bundle == bundle {
                // On a screen that is in the room it is there already.
                if onScreenInRoom(entry.info) { left += 1; continue }
                comeOut(id, entry.info)
            }
            if left > 0 { print("windows: \(bundle) was asked for; \(left) window(s) of it are on a screen that is in the room, and are left there") }
        }
        start()
        DispatchQueue.main.async { self.rescan() }
    }

    private func rescan() {
        // (Not after `clear`: a look already on its way when the room stopped.)
        guard watching, MacWindows.allowed(ask: false) else { return }
        // Every screen but the one the room itself is on. A screen is listed with the windows
        // and waits there: it is never brought out unasked.
        let glasses = Room.shared.screen.display
        let round = clearedOnMain
        Task {
            // (`SPATIAND_TEST_NO_MAC_WINDOWS`: a test's room that is to have none of this Mac's
            // own -- the window it looks at comes to it from this Mac's host.)
            let none = ProcessInfo.processInfo.environment["SPATIAND_TEST_NO_MAC_WINDOWS"] != nil
            let listed: (windows: [MacWindowInfo], unpictured: [MacWindows.Unpictured]) = none ? ([], []) : await MacWindows.listed()
            let all = none ? [] : listed.windows + MacScreens.list(excluding: glasses)
            queue.async { [self] in
                // (The room was emptied while the Mac's windows were being listed: they were all announced again to
                // a session with no glasses, and what was opened until those were back came out as new.)
                guard round == clearedHere else { return }
                // **A question of macOS's that no capture is given is told of in words**, under the
                // clock, for as long as it is on the Mac's screen (`MacWindows.listed`): it waits on
                // an answer, and without them nobody in the glasses knows it is there.
                let asks = listed.unpictured
                if asks.map(\.id) != unpictured {
                    for ask in asks where !unpictured.contains(ask.id) {
                        print("windows: macOS asks something (\(ask.id)) that it gives to no capture: \(ask.bundle), \(Int(ask.size.width))x\(Int(ask.size.height)) at level \(ask.layer). Said in words under the clock")
                    }
                    if asks.isEmpty { print("windows: the question that no capture was given has gone") }
                    unpictured = asks.map(\.id)
                    Notices.shared.asks(asks.first.map(MacWindows.words(for:)) ?? "")
                }
                var broughtThisScan = 0
                for found in all where !entries.values.contains(where: { $0.info.windowID == found.windowID }) && !passedOver.contains(found.windowID) {
                    // (Moved only if the room's pointer could not reach it: not one that is
                    // partly on a screen in the room, where the buddy put it there.)
                    let info = reachableOnScreenInRoom(found, glasses: glasses) ? found : MacWindows.bringOntoMain(found, glasses: glasses)
                    if info.display != nil {
                        _ = announce(info, hidden: true)
                        continue
                    }
                    // **macOS asking something comes out at once**, however many came this scan and
                    // whether or not it was there when the room began: it waits on an answer,
                    // and the Mac's own screen is not seen from the glasses.
                    if info.prompt {
                        let id = announce(info, hidden: true)
                        // On a screen that is in the room it is there already.
                        if !onScreenInRoom(info) { sp_window_show(id) } else { print("windows: macOS asks something (\(info.windowID)) on a screen that is in the room; left to the screen") }
                        continue
                    }
                    // Only windows in their own right; see `MacWindows.isOrdinary`.
                    let openedNow = untold[info.windowID]?.opened ?? (scanned && !seen.contains(info.windowID))
                    switch MacWindows.ordinary(info) {
                    case true?:
                        untold[info.windowID] = nil
                    case false?:
                        untold[info.windowID] = nil
                        passedOver.insert(info.windowID)
                        MacWindows.isNoWindow(info)
                        continue
                    case nil:
                        let first = untold[info.windowID]?.since ?? Date()
                        untold[info.windowID] = (first, openedNow)
                        // (One that floats is not waited for so long: told to be no window, it
                        // may be something that hangs by one -- `MacWindows.hung`.)
                        if Date().timeIntervalSince(first) > (info.layer > 0 ? 1.5 : 8) {
                            print("room windows: passing over \(info.app) window \(info.windowID) (\(info.title)): its kind never became known")
                            untold[info.windowID] = nil
                            passedOver.insert(info.windowID)
                            MacWindows.isNoWindow(info)
                        }
                        continue
                    }
                    // **A tab is not a window** (`MacWindows.isTab`): it is the same window in the
                    // room, showing something else -- not a second one beside it.
                    if ProcessInfo.processInfo.environment["SPATIAND_DEBUG_TABS"] != nil {
                        print("tabs: new \(info.app) window \(info.windowID) at \(info.frame)")
                        for (id, entry) in entries where entry.info.pid == info.pid {
                            print("tabs:   known \(id) window \(entry.info.windowID) at \(String(describing: MacWindows.bounds(entry.info.windowID))), on the screen's list \(all.contains(where: { $0.windowID == entry.info.windowID })), among the application's \(MacWindows.axWindow(entry.info) != nil), shown \(entry.capture != nil)")
                        }
                    }
                    // (Told at once by the application no longer counting the one that went
                    // among its windows; it is a moment longer on the screen's own list.)
                    if let (id, _) = entries.first(where: { _, entry in
                        MacWindows.isTab(info, at: info.frame, of: entry.info,
                                         stillThere: all.contains(where: { $0.windowID == entry.info.windowID }) && MacWindows.axWindow(entry.info) != nil)
                    }) {
                        becomes(id, info)
                        continue
                    }
                    // **What was open when the room began waits in the list; what is opened
                    // while it is going comes out at once**, in front of the buddy -- a new
                    // browser window asked for with Command-N is wanted where it can be seen.
                    let id = announce(info, hidden: true)
                    let opened = openedNow
                    if scanned { print("windows: \(info.app) \u{201C}\(info.title)\u{201D} (\(info.windowID)) has come on screen\(opened ? "" : ", but was there before")") }
                    // Never a crowd at once: what macOS lists can come back short for a scan
                    // and whole the next, and a burst of windows each being captured has
                    // brought the Mac to its knees. Two a scan; the rest wait in the list.
                    // Not while it is on a screen that is in the room: it is there already.
                    // (A dialog is counted out of that: its program waits on it.)
                    if (opened && (broughtThisScan < 2 || info.layer == MacWindowRule.modalPanel)) || following.contains(info.bundle) {
                        if onScreenInRoom(info) {
                            print("windows: \(info.app) \u{201C}\(info.title)\u{201D} (\(info.windowID)) opened on a screen that is in the room; left to the screen, not shown twice")
                        } else {
                            broughtThisScan += 1
                            print("windows: \(info.app) \u{201C}\(info.title)\u{201D} (\(info.windowID)) is new and on no screen that is in the room; it comes out")
                            comeOut(id, info)
                        }
                    }
                }
                // And one taken for a new window all the same, because the tab it replaced had
                // not yet gone when it was found: put right now that it has. The window that
                // was in the room stays where it is and shows the tab; the other goes.
                for (id, entry) in entries where entry.capture != nil && !all.contains(where: { $0.windowID == entry.info.windowID }) {
                    guard let (other, now) = entries.first(where: { key, e in
                        key != id && e.info.pid == entry.info.pid && all.contains(where: { $0.windowID == e.info.windowID })
                            && MacWindows.isTab(e.info, at: MacWindows.bounds(e.info.windowID) ?? e.info.frame, of: entry.info, stillThere: false)
                    }) else { continue }
                    let info = now.info
                    now.capture?.onEnded = nil
                    now.capture?.onFrame = nil
                    now.capture?.invalidate()
                    entries[other] = nil
                    at[other] = nil
                    down.remove(other)
                    if focused == other { focused = id }
                    sp_window_close(other)
                    becomes(id, info)
                    break
                }
                // **A window the Mac brings to the front comes out**, if it was waiting in
                // the list: `open .` in a terminal for a folder Finder already has a window
                // of, or an application asked for again, opens nothing new -- the Mac raises
                // the window it has, which was put away in the room, and nothing was seen.
                // Not while the buddy is working on a whole screen of the Mac's: there,
                // windows come to the front under their own hand, and are seen on the screen.
                // **Nor one that is on a screen in the room**, whatever has the room's keys:
                // it is seen there, in front, already. (Only the keys being the screen's was
                // asked, and a link pressed in a window beside the screen brought the browser
                // out of the screen as a second picture of itself: littleotter, 2026-11-11.)
                let front = MacWindows.frontWindow()
                if scanned, let front, front != macFront, entries[focused]?.info.display == nil,
                   let (id, entry) = entries.first(where: { $0.value.info.windowID == front && $0.value.capture == nil && $0.value.info.display == nil }) {
                    if onScreenInRoom(entry.info) {
                        print("windows: the Mac brought \(entry.info.app) \u{201C}\(entry.info.title)\u{201D} to the front on a screen that is in the room; left to the screen")
                    } else {
                        print("windows: the Mac brought \(entry.info.app) \u{201C}\(entry.info.title)\u{201D} to the front; it comes out")
                        comeOut(id, entry.info)
                    }
                }
                macFront = front
                scanned = true
                seen.formUnion(all.map(\.windowID))
                passedOver.formIntersection(Set(all.map(\.windowID)))
                untold = untold.filter { id, _ in all.contains(where: { $0.windowID == id }) }
                let onMac = entries.values.contains(where: { ($0.info.layer > 0 || $0.child) && $0.capture != nil }) ? MacWindows.onScreen() : nil
                for (id, entry) in entries {
                    if let now = all.first(where: { $0.windowID == entry.info.windowID }) {
                        entries[id]?.missed = 0
                        // Where it is now is kept as well as what it is called: it is where a
                        // tab that takes its place will be.
                        if !now.title.isEmpty || now.frame != entry.info.frame { 
                            var kept = now
                            if now.title.isEmpty { kept.title = entry.info.title }
                            entries[id]?.info = kept
                        }
                        if now.title != entry.info.title, !now.title.isEmpty {
                            sp_window_title(id, now.app + " \u{2014} " + now.title)
                        }
                    } else if entry.capture == nil {
                        // Gone from the Mac's screen, and not one being shown (whose capture
                        // says when it ends): after a second look, gone from the list.
                        // Two looks, two seconds apart, not one: a single short list from
                        // macOS is not every window closing.
                        entries[id]?.missed += 1
                        if entry.missed >= 2 { gone(id) }
                    } else if entry.info.layer > 0 || entry.child, entry.info.display == nil, !(onMac ?? MacWindows.onScreen()).contains(where: { $0.id == entry.info.windowID }) {
                        // **A dialog that is put away on the Mac goes from the room**, though it is
                        // on show and its program keeps the window for the next time, with a
                        // capture that never ends. At once, both of the Mac's lists being without
                        // it; and the next time it is new.
                        seen.remove(entry.info.windowID)
                        gone(id)
                    }
                }
                if entries.values.contains(where: { $0.missed > 0 }) || !untold.isEmpty { lookAgainLater() }
            }
        }
    }

    // MARK: scrolling

    private var readied = Date.distantPast

    /// Two fingers are scrolling over one of these windows, and macOS is left to do it: so the
    /// Mac's real pointer is put where the room's is, which is where macOS scrolls, and the
    /// window is brought to the top of the Mac's screen if something lies over it there. That
    /// last is not for the scroll's sake. **A window that is wholly covered is not drawn by its
    /// application**: a browser scrolled while it lay under another window showed the part of
    /// the page that had been in view and grey for the rest, since nothing was there to see it.
    func readyToScroll() {
        insideLock.lock()
        let due = Date().timeIntervalSince(readied) > 0.25
        if due { readied = Date() }
        insideLock.unlock()
        guard due else { return }
        queue.async { [self] in
            guard let id = at.keys.first, let info = entries[id]?.info, let p = point(id) else { return }
            if info.display == nil, let top = topWindow(at: p, for: info.pid), top.pid != info.pid || (top.id != info.windowID && entries.values.contains(where: { $0.info.windowID == top.id })),
               let ax = MacWindows.axWindow(info) {
                // (Also where its screen is in the room: the buddy is scrolling this window's
                // own picture, and what is scrolled is what lies under the real pointer.)
                if onScreenInRoom(info) { print("windows: \(info.app) is scrolled in its own picture while something lies over it on its screen, which is in the room; brought to the top there") }
                AXUIElementPerformAction(ax, kAXRaiseAction as CFString)
                // Raised among its own application's windows; and that application's above the others'.
                if top.pid != info.pid { NSRunningApplication(processIdentifier: info.pid)?.activate(options: []) }
            }
            let here = CGEvent(source: nil)?.location ?? p
            if hypot(here.x - p.x, here.y - p.y) > 4 {
                PointerLog.shared.note(String(format: "raise %.1f %.1f from %.1f %.1f (window %ld of %ld pointed at)", p.x, p.y, here.x, here.y, Int(id), at.count))
                RoomTap.shared.warp(to: p)
            }
        }
    }

    // MARK: the application's menus

    /// The menu button on a window's bar: the window is brought forward on the Mac, so that
    /// what is chosen is done to it and not to whichever was in front, and its application's
    /// menus are read out to the room.
    func menu(of id: UInt32) {
        queue.async { [self] in
            guard let info = entries[id]?.info else { sp_menu_close(); return }
            focus(id, acting: true)
            RoomMenus.shared.onChosen = { [weak self] in self?.queue.async { self?.rescanSoon() }; PasteboardEvents.poke() }
            RoomMenus.shared.open(pid: info.pid, name: info.app)
        }
    }

    func menuChosen(_ index: Int) { queue.async { RoomMenus.shared.choose(index) } }
    func menuBack() { queue.async { RoomMenus.shared.back() } }

    /// The window in the room is now this one of the Mac's: another tab of the same window.
    private func becomes(_ id: UInt32, _ info: MacWindowInfo) {
        guard let entry = entries[id] else { return }
        print("windows: \(info.app) has another tab in front, \u{201C}\(info.title)\u{201D}; it is the same window, \(id)")
        entry.capture?.onEnded = nil
        entry.capture?.onFrame = nil
        entry.capture?.invalidate()
        entries[id] = Entry(info: info, capture: nil)
        sp_window_title(id, info.title.isEmpty ? info.app : info.app + " \u{2014} " + info.title)
        if entry.capture != nil { shown(id) } else { publish() }
    }

    /// Look again soon: after a key with Command or a click, either of which may have opened a
    /// window or chosen a tab, and neither of which should wait for the next look in its turn.
    private var lookingSoon = false
    private func rescanSoon() {
        guard !lookingSoon else { return }
        lookingSoon = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) { [self] in
            queue.async { self.lookingSoon = false }
            rescan()
        }
    }

    /// The window is on show in the room: capture it.
    /// Which display a window is on now: the one under its middle.
    /// (Or, with its middle pulled off every screen, the one most of it is on.)
    private func displayOf(_ info: MacWindowInfo) -> CGDirectDisplayID? {
        let frame = MacWindows.bounds(info.windowID) ?? info.frame
        var found: CGDirectDisplayID = 0
        var count: UInt32 = 0
        if CGGetDisplaysWithPoint(CGPoint(x: frame.midX, y: frame.midY), 1, &found, &count) == .success, count > 0 { return found }
        var ids = [CGDirectDisplayID](repeating: 0, count: 16)
        guard CGGetActiveDisplayList(16, &ids, &count) == .success else { return nil }
        var best: (CGDirectDisplayID, CGFloat)?
        for id in ids.prefix(Int(count)) {
            let part = CGDisplayBounds(id).intersection(frame)
            let area = part.isNull ? 0 : part.width * part.height
            if area > (best?.1 ?? 0) { best = (id, area) }
        }
        return best?.0
    }

    /// The displays that are on show in the room as screens, as they are numbered now.
    private func displaysOnShow() -> Set<CGDirectDisplayID> {
        Set(screensOnShow.values.compactMap { MacScreens.current($0) })
    }

    /// Whether a window is on a screen that is on show in the room.
    private func onScreenInRoom(_ info: MacWindowInfo) -> Bool {
        guard info.display == nil, !screensOnShow.isEmpty, let display = displayOf(info) else { return false }
        return displaysOnShow().contains(display)
    }

    /// Whether a window just found can be got at on a screen that is in the room: some of it
    /// is there, and none of it on the glasses.
    private func reachableOnScreenInRoom(_ info: MacWindowInfo, glasses: CGDirectDisplayID?) -> Bool {
        guard info.display == nil, !screensOnShow.isEmpty else { return false }
        if let glasses, CGDisplayBounds(glasses).intersects(info.frame) { return false }
        return displaysOnShow().contains { CGDisplayBounds($0).intersects(info.frame) }
    }

    /// A screen has come out: the windows on show that are on it are put away.
    private func screenOut(_ id: UInt32, _ info: MacWindowInfo) {
        guard let wanted = info.display, let display = MacScreens.resolve(wanted) else { return }
        screensOnShow[id] = wanted
        var put = 0
        for (other, entry) in entries where other != id && entry.capture != nil && entry.info.display == nil && displayOf(entry.info) == display {
            putAwayForScreen.insert(other)
            sp_window_hide(other)
            put += 1
        }
        raiseDue = nil
        print("windows: the screen \(info.title) (display \(display)) is in the room; \(put) window(s) on it put away until it goes, and the Mac is left to arrange what is on it")
    }

    /// A screen has gone back (or away): the windows put away for it come back where they were.
    private func screenIn(_ id: UInt32) {
        guard screensOnShow.removeValue(forKey: id) != nil else { return }
        pressedInScreenAt = nil
        let stillOut = displaysOnShow()
        var back = 0
        for other in putAwayForScreen {
            guard let entry = entries[other] else { putAwayForScreen.remove(other); continue }
            if let display = displayOf(entry.info), stillOut.contains(display) { continue }
            putAwayForScreen.remove(other)
            sp_window_restore(other)
            back += 1
        }
        print("windows: a screen has left the room; \(back) window(s) back where they were\(screensOnShow.isEmpty ? ", and the room brings windows forward on the Mac again" : "")")
    }

    private func shown(_ id: UInt32) {
        guard var entry = entries[id], entry.capture == nil else { return }
        let info = entry.info
        if info.display != nil { screenOut(id, info) } else { putAwayForScreen.remove(id) }
        let capture = MacCapture(info)
        var seenThrough = false
        capture.onFrame = { [weak capture] pixels, _ in
            guard let surface = CVPixelBufferGetIOSurface(pixels)?.takeUnretainedValue() else { return }
            let c = capture?.lastContent ?? .zero
            // With a menu hung beside it the picture has corners that are nothing: seen through.
            let beside = capture?.hasBeside ?? false
            if beside != seenThrough {
                seenThrough = beside
                sp_window_clear(id, beside)
            }
            // **Which part of the picture is the window**, where the capture says: the window in
            // the room stays that, and what hangs beside it is shown past its edge
            // (`CapturePart`; a host says the same of its windows to a session).
            guard let part = capture?.part else {
                sp_window_picture(id, Unmanaged.passUnretained(surface).toOpaque(), UInt32(max(0, c.minX)), UInt32(max(0, c.minY)), UInt32(max(0, c.width)), UInt32(max(0, c.height)))
                return
            }
            let source = [part.source.minX, part.source.minY, part.source.width, part.source.height].map { UInt32(max(0, $0)) }
            let across = [part.across.width, part.across.height].map { UInt32(max(0, $0)) }
            let four = { (r: CGRect) in [r.minX, r.minY, r.width, r.height].map { Int32($0) } }
            let inside = four(part.inside)
            let hung = part.beside.flatMap(four)
            sp_window_picture_part(id, Unmanaged.passUnretained(surface).toOpaque(), source, across, inside, hung, UInt32(part.beside.count))
        }
        capture.onEnded = { [weak self] in self?.gone(id) }
        if info.display == nil { capture.onSettled = { [weak self] in self?.queue.async { self?.keepWithinReach(id) } } }
        entry.capture = capture
        entries[id] = entry
        publish()
        Task {
            do { try await capture.start() } catch {
                print("windows: could not capture \(info.app): \(error)")
                self.gone(id)
            }
        }
        print("windows: \(info.app) \u{201C}\(info.title)\u{201D} is on show as \(id)")
        // **A window brought out brings the dialogs of its program that wait with it**: one open
        // before the room began is in the list, and its program waits for it.
        if info.display == nil, info.layer == 0 {
            for (other, waiting) in entries where waiting.info.pid == info.pid && waiting.info.layer > 0 && waiting.capture == nil && !onScreenInRoom(waiting.info) {
                comeOut(other, waiting.info)
            }
        }
    }

    /// **A window on show is kept where the pointer can use all of it**
    /// (`MacWindows.keepWithinReach`), when it has been moved or sized and has stopped, and when it
    /// comes out: it may have been put past its screen's edge or under the Dock by its
    /// application, by macOS as the screens changed, or before it came into the room. Said by its
    /// capture, which looks at the window anyway; no timer of its own. Not while a button is down
    /// in one (looked at again when it is let go: a retry each second, one more for every time
    /// the window settled meanwhile, never ended while a release went missing), nor on a screen
    /// that is in the room, where it is the buddy's to put.
    private func keepWithinReach(_ id: UInt32) {
        guard let entry = entries[id], entry.capture != nil, entry.info.display == nil else { return }
        if !down.isEmpty {
            reachAfterRelease.insert(id)
            return
        }
        if onScreenInRoom(entry.info) { return }
        MacWindows.keepWithinReach(entry.info, besides: Room.shared.screen.display)
    }

    /// Put away: nothing needs its picture.
    private func hidden(_ id: UInt32) {
        screenIn(id)
        letGoOfPress(in: id)
        guard let capture = entries[id]?.capture else { return }
        capture.invalidate()
        entries[id]?.capture = nil
        publish()
        at[id] = nil
        if raiseDue == id { raiseDue = nil }
        setInside(!at.isEmpty)
    }

    private func gone(_ id: UInt32) {
        queue.async { [self] in
            screenIn(id)
            putAwayForScreen.remove(id)
            guard let entry = entries.removeValue(forKey: id) else { return }
            entry.capture?.invalidate()
            publish()
            at[id] = nil
            setInside(!at.isEmpty)
            letGoOfPress(in: id)
            reachAfterRelease.remove(id)
            if focused == id { focused = 0 }
            if raiseDue == id { raiseDue = nil }
            sp_window_close(id)
        }
    }

    /// **A window put away or gone with the button down in it is let go of here.** Its picture
    /// going and the room's release come from different threads, and when the picture went first
    /// the release found no place in the window and was dropped: the Mac was left with a press
    /// and no release, and the window kept as the one the drag was in until the next click.
    /// Let go where the real cursor is; the room's own release, when it comes, finds nothing down.
    private func letGoOfPress(in id: UInt32) {
        guard down.contains(id) else { return }
        down.remove(id)
        noteDrag(nil)
        setDragOff(false)
        pressedInScreenAt = nil
        let p = CGEvent(source: nil)?.location ?? .zero
        let event = CGEvent(mouseEventSource: source, mouseType: .leftMouseUp, mouseCursorPosition: p, mouseButton: .left)
        event?.setIntegerValueField(.mouseEventClickState, value: Int64(lastClick.2))
        post(event)
        print("windows: the button down in \(id) is let go of, as its picture goes")
        reachOnRelease()
    }

    /// What waited for the button to be let go (`keepWithinReach`), after what is being done now.
    private func reachOnRelease() {
        guard down.isEmpty, !reachAfterRelease.isEmpty else { return }
        let due = reachAfterRelease
        reachAfterRelease.removeAll()
        queue.async { [self] in for id in due { keepWithinReach(id) } }
    }

    /// Everything out of the room, as the session ends.
    func clear() {
        DispatchQueue.main.async { [self] in
            watching = false
            clearedOnMain += 1
            if let windowsHeard { WindowEvents.shared.cancel(windowsHeard) }
            if let displaysHeard { DisplayEvents.cancel(displaysHeard) }
            windowsHeard = nil
            displaysHeard = nil
        }
        queue.async { [self] in
            clearedHere += 1
            // **A button down in one of them is let go of on the Mac too.** The glasses unplugged in a
            // three-finger drag, no release comes that the Mac would hear: its button stayed down until the
            // next click. A drag that carries something is called off, not let go of over whatever is there.
            if let id = down.first {
                if NSPasteboard(name: .drag).changeCount != dragBoardAtPress {
                    print("windows: what is being dragged from \(id) is called off, as the room goes")
                    MacDragOut.shared.swallow()
                } else {
                    letGoOfPress(in: id)
                }
            }
            for (id, entry) in entries {
                entry.capture?.invalidate()
                sp_window_close(id)
            }
            entries.removeAll()
            following.removeAll()
            scanned = false
            seen.removeAll()
            passedOver.removeAll()
            untold.removeAll()
            // (Said again by the room's next look, if it still waits: `Notices` has let go of it.)
            unpictured.removeAll()
            // **And everything said of them.** Left as it was, the pointer was "inside a Mac
            // window" for good once the glasses came back (no window was left to say it had
            // gone: scrolls and pinches went to macOS, not the room), and a screen was "on show"
            // that no longer was, so nothing opened on it ever came out.
            let screens = screensOnShow.count, away = putAwayForScreen.count
            screensOnShow.removeAll()
            putAwayForScreen.removeAll()
            at.removeAll()
            down.removeAll()
            dragRef = nil
            roomDrag = nil
            sp_mac_drag(0, nil)
            setDragOff(false)
            MacDragOut.shared.leave()
            focused = 0
            raiseDue = nil
            pressedInScreenAt = nil
            heldModifiers.removeAll()
            macFront = nil
            catchUpDue = false
            insideLock.lock()
            pointerNow.removeAll()
            dragIn = nil
            inScreenAt = nil
            insideNow = false
            insideLock.unlock()
            PointerLog.shared.inScreen = false
            publish()
            print("windows: out of the room, all of them\(screens > 0 ? "; \(screens) screen(s) were on show, \(away) window(s) put away for them" : "")")
        }
    }

    // MARK: what the compositor asks

    /// Called from the compositor's threads; see `spatiand_mac.h` for what each means.
    func asked(_ what: Int32, id: UInt32, a: Double, b: Double, c: Double) {
        if what == SP_WINDOW_RESIZE { wantSize(id, width: a, height: b); return }
        queue.async { [self] in
            guard what == SP_WINDOW_FOCUS || what == SP_WINDOW_DRAG_OVER || what == SP_MAC_DRAG_END || entries[id] != nil else { return }
            switch Int(what) {
            case SP_MAC_DRAG_IN_ROOM:
                roomDrag = id
                print("windows: the drag begun in \(entries[id]?.info.app ?? "?") (\(id)) carries files and is over an application of the room's: offered to it, the Mac's own waits")
            case SP_MAC_DRAG_END:
                // Let go of in the room. The Mac's own is let go of over a window that takes
                // nothing, so that no application of the Mac's is given the files as well.
                print("windows: the drag offered in the room was let go of there; the Mac's own is called off")
                roomDrag = nil
                MacDragOut.shared.swallow()
                down.removeAll(); noteDrag(nil); pressedInScreenAt = nil
                if let over = dragRef { dragRef = nil; at[over] = nil; notePointer(over, nil) }
                setDragOff(false)
                draggedTold = false
            case SP_WINDOW_DRAG_OVER: dragOver(id, x: a, y: b, pressed: UInt32(c))
            case SP_WINDOW_SHOWN: shown(id)
            case SP_WINDOW_HIDDEN: hidden(id)
            case SP_WINDOW_FOCUS: focus(id)
            case SP_WINDOW_MOTION: motion(id, x: a, y: b)
            case SP_WINDOW_LEAVE:
                if entries[id]?.info.display != nil { setScreenPointer(nil); PointerLog.shared.inScreen = false }
                at[id] = nil
                notePointer(id, nil)
                setInside(!at.isEmpty)
            case SP_WINDOW_BUTTON: button(id, code: Int(a), pressed: b != 0)
            case SP_WINDOW_SCROLL: scroll(id, across: a, down: b)
            case SP_WINDOW_KEY: if a >= 0 { key(UInt16(a), down: b != 0) }
            case SP_WINDOW_CLOSE: close(id)
            default: break
            }
        }
    }

    /// A key held down and repeating, which only the window that has the keys is told.
    func repeated(_ code: UInt16) {
        queue.async { [self] in if focused != 0, entries[focused] != nil { key(code, down: true, isRepeat: true) } }
    }

    /// Files dragged out of an application of the room's are over one of these windows, have
    /// left them, or were let go of over one (`MacDragOut`, which drags them as the Mac's own).
    func askedFiles(_ what: Int32, id: UInt32, a: Double, b: Double, text: String) {
        queue.async { [self] in
            switch Int(what) {
            case SP_FILES_OVER:
                guard let capture = entries[id]?.capture else { return }
                let p = capture.screenPoint(x: a, y: b)
                let files = text.isEmpty ? nil : text.split(separator: "\n").compactMap { URL(string: String($0)) }.filter { $0.isFileURL }
                if files != nil {
                    print("windows: files dragged in the room are over \(entries[id]?.info.app ?? "?") (\(id)); brought to the top for them")
                    bringUnder(id, at: p)
                }
                MacDragOut.shared.over(p, files: files)
            case SP_FILES_DROP: MacDragOut.shared.drop()
            default: MacDragOut.shared.leave()
            }
        }
    }

    /// The window is made the one on top at `p` of the Mac's screen, for what is dragged to it:
    /// macOS lets go of a drag onto whatever is on top under its own cursor. Not when it is
    /// already, which is every movement but the first.
    private func bringUnder(_ id: UInt32, at p: CGPoint) {
        guard let info = entries[id]?.info, info.display == nil else { return }
        if let top = topWindow(at: p, for: info.pid), top.id == info.windowID { return }
        raise(id)
    }

    /// The Mac's own drag taken to `p`: the real cursor put there, and a movement with the
    /// button held said from there. `always`: even with the hand moving it itself.
    private func dragTo(_ p: CGPoint, always: Bool) {
        let here = CGEvent(source: nil)?.location ?? p
        guard always || (!RoomTap.shared.handIsDragging && hypot(here.x - p.x, here.y - p.y) > 2) else { return }
        PointerLog.shared.note(String(format: "drag %.1f %.1f from %.1f %.1f (%@)", p.x, p.y, here.x, here.y, always ? "onto another window" : "head"))
        RoomTap.shared.warp(to: p)
        let event = CGEvent(mouseEventSource: source, mouseType: .leftMouseDragged, mouseCursorPosition: p, mouseButton: .left)
        event?.setIntegerValueField(.mouseEventDeltaX, value: Int64((p.x - here.x).rounded()))
        event?.setIntegerValueField(.mouseEventDeltaY, value: Int64((p.y - here.y).rounded()))
        post(event)
    }

    /// **A drag goes on into another of these windows.** The button went down in `pressed` and
    /// is held, and the room's pointer is at (`x`, `y`) of window `id` -- another, or `pressed`
    /// again after another. The Mac's drag is where the Mac's cursor is on the Mac's screen,
    /// where these windows lie as they happen to, one over another: so the window pointed at is
    /// brought to the top there and the cursor taken to the point of it pointed at, dragging.
    /// (The room keeps saying the pointer's movements to the window pressed, in this window's
    /// own measure: `motion` leaves those be while the drag is over another.)
    private func dragOver(_ id: UInt32, x: Double, y: Double, pressed: UInt32) {
        guard down.contains(pressed) else { return }
        // **On none of them**: the room's pointer goes on by itself, and the Mac's drag waits
        // where it was. (What the room says of the pointer to the window pressed is then no
        // place in that window at all, and the cursor used to be sent to it.)
        tellDragged(pressed)
        if roomDrag != nil, id != 0 {
            print("windows: the drag is over a window of this Mac's again, and the Mac's own once more")
            roomDrag = nil
        }
        guard id != 0 else {
            if !dragOff {
                setDragOff(true)
                print("windows: a drag begun in \(entries[pressed]?.info.app ?? "?") (\(pressed)) has left this Mac's windows; it waits where it is")
            }
            return
        }
        guard entries[id]?.capture != nil else { return }
        let before = dragRef ?? pressed
        let wasOff = dragOff
        if before == id, id == pressed, !wasOff { return }
        setDragOff(false)
        at[id] = CGPoint(x: x, y: y)
        notePointer(id, at[id])
        guard let p = point(id) else { return }
        guard before != id || wasOff else { dragTo(p, always: false); return }
        if before != pressed, before != id { at[before] = nil; notePointer(before, nil) }
        dragRef = id == pressed ? nil : id
        noteDrag(id)
        pressedInScreenAt = nil
        print("windows: a drag begun in \(entries[pressed]?.info.app ?? "?") (\(pressed)) is over \(entries[id]?.info.app ?? "?") (\(id)) now")
        bringUnder(id, at: p)
        dragTo(p, always: true)
        // And again in a moment: an application hears a drag come in with its first movement
        // there, and says what it would do with it at the next.
        queue.asyncAfter(deadline: .now() + 0.06) { [self] in
            guard down.contains(pressed), !dragOff, (dragRef ?? pressed) == id, let p = point(id) else { return }
            dragTo(CGPoint(x: p.x + 1, y: p.y), always: true)
            dragTo(p, always: true)
        }
    }

    /// **What the Mac's drag carries, said to the room** once the drag has left the window it
    /// began in: its files, which are what an application of the room's can be offered. macOS
    /// keeps what is dragged on a pasteboard of its own, written when the drag begins -- which
    /// may be a moment after the pointer has left, so it is looked at again until it is there.
    private func tellDragged(_ pressed: UInt32) {
        guard !draggedTold, Date().timeIntervalSince(draggedAsked) > 0.1 else { return }
        draggedAsked = Date()
        let board = NSPasteboard(name: .drag)
        guard board.changeCount != dragBoardAtPress else { return }
        draggedTold = true
        let urls = board.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
        print("windows: the drag begun in \(entries[pressed]?.info.app ?? "?") (\(pressed)) carries \(urls.count) file(s)")
        sp_mac_drag(pressed, urls.map { $0.absoluteString }.joined(separator: "\n"))
    }

    private func post(_ event: CGEvent?) {
        guard let event else { return }
        event.setIntegerValueField(.eventSourceUserData, value: spatiandEventMark)
        event.post(tap: .cghidEventTap)
    }

    /// Bring the window's application to the front and the window to the top of it, and wait --
    /// briefly -- until it is: a click made before then lands on whatever was there.
    private func raise(_ id: UInt32) {
        // A screen is not a window of anything's to bring forward.
        guard let entry = entries[id], entry.info.display == nil else { return }
        let info = entry.info
        if let ax = MacWindows.axWindow(info) {
            AXUIElementPerformAction(ax, kAXRaiseAction as CFString)
            AXUIElementSetAttributeValue(ax, kAXMainAttribute as CFString, kCFBooleanTrue)
        }
        let app = NSRunningApplication(processIdentifier: info.pid)
        if app?.isActive != true {
            app?.activate(options: [])
            let deadline = Date().addingTimeInterval(0.25)
            while app?.isActive != true, Date() < deadline { usleep(5_000) }
        }
    }

    /// SpatiKey is about to type into this window (`SpatiKeyTyping`): it is brought forward as
    /// for a press in it, whether or not its screen is in the room, and what it is on the Mac is
    /// handed back for the typing to check against. Nil for one that has gone, and for a screen,
    /// which is no one window. Waits for this queue, so not to be called from it.
    func bringForTyping(_ id: UInt32) -> MacWindowInfo? {
        queue.sync { () -> MacWindowInfo? in
            guard let info = entries[id]?.info, info.display == nil else { return nil }
            if raiseDue == id { raiseDue = nil }
            raise(id)
            return info
        }
    }

    /// What one of these windows is on the Mac (`MacDescribe`). Nil for one that has gone. Waits for
    /// this queue, so not to be called from it.
    func info(_ id: UInt32) -> MacWindowInfo? { queue.sync { entries[id]?.info } }

    /// Whether this window of the Mac's is in the room's list, shown or not. The same.
    func lists(_ window: CGWindowID) -> Bool { queue.sync { entries.values.contains { $0.info.windowID == window } } }

    /// The window on top at this point of the Mac's screen, and whose it is.
    /// Among ordinary windows and whatever `pid` has up: the system's own see-through sheets
    /// (the one notifications come down on covers the whole screen) are over everything, always.
    private func topWindow(at p: CGPoint, for pid: pid_t) -> (pid: pid_t, id: CGWindowID)? { MacInput.top(at: p, for: pid) }

    /// The room's keys are this window's now. `acting`: the buddy is doing something in the
    /// window itself (a press in it, its menu), not only the room saying whose the keys are.
    private func focus(_ id: UInt32, acting: Bool = false) {
        // A window that loses the keys is told no more of them, its releases neither.
        if id != focused {
            heldModifiers.removeAll()
            // What was copied in the window that had them is the clipboard's before a paste in the next.
            PasteboardEvents.poke()
        }
        focused = id
        raiseDue = nil
        guard id != 0, let info = entries[id]?.info, info.display == nil else { return }
        // **Not brought forward for being given the keys, while its screen is in the room.**
        // The room gives a window the keys when its bar is taken hold of to move it, when its
        // edge is pulled, when it comes out, when the window that had them is put away: none of
        // which is the buddy using it. Each made its application the Mac's active one and put
        // it over whatever was being used in the screen (the owner, 2026-11-11: "claude ...
        // become focus app, and close the window I used"). It is brought forward when it is
        // pressed, or at the first key typed into it.
        if !acting, onScreenInRoom(info) {
            raiseDue = id
            print("windows: \(info.app) (\(id)) has the room's keys; its screen is in the room, so the Mac's front window is left as it is until it is pressed or typed in")
            return
        }
        raise(id)
    }

    private func point(_ id: UInt32) -> CGPoint? {
        guard let capture = entries[id]?.capture, let p = at[id] else { return nil }
        return capture.screenPoint(x: Double(p.x), y: Double(p.y))
    }

    private var catchUpDue = false

    /// The hand has stopped (or is still moving: asked again): the cursor goes to the pointer.
    private func catchUp() {
        catchUpDue = false
        guard let (id, room) = at.first(where: { entries[$0.key]?.info.display != nil }) else { return }
        if RoomTap.shared.handIsMoving {
            catchUpDue = true
            queue.asyncAfter(deadline: .now() + 0.1) { [self] in catchUp() }
            return
        }
        motion(id, x: room.x, y: room.y)
    }

    private func motion(_ id: UInt32, x: Double, y: Double) {
        // Onto a window it was not on: that window comes to the top, so that what is under the
        // real pointer is this window and not whichever lay over it on the Mac's own screen.
        // (It is not brought to the front for being pointed at: that took a quarter of a second
        // each time, and pointing across one window on the way to the room's keyboard made it
        // the Mac's front window, which is where the keys then went. A press brings it forward.)
        // A drag that has gone on over another window is that window's (`dragOver`).
        if !down.isEmpty, dragOff || roomDrag != nil || (dragRef != nil && dragRef != id) { return }
        at[id] = CGPoint(x: x, y: y)
        notePointer(id, at[id])
        setInside(true)
        guard let p = point(id) else { return }
        // A real pointer, really there: what makes hover, tooltips and the cursor's shape work.
        // **A drag is the real mouse's, untouched.** While the button is down in one of these
        // windows the hand's own events go straight to the application (see `RoomTap`), with
        // its own travel and its own cursor -- which an application turning a 3D object holds
        // still, or hides, as it likes -- and the room's pointer is the one that follows.
        // **But a drag goes where the head takes the pointer.** With the hand still, a pointer
        // that moves moved with the head; the real cursor is taken there, dragging, so that
        // what is held follows the pointer the buddy sees.
        if down.contains(id) {
            // **In a screen, not until the pointer has left where it was pressed** by more than
            // a head held still, or a finger pressing the trackpad down, moves it. Every press
            // there was a press, a drag of a few points and a release -- macOS steadies its own
            // cursor while a trackpad is pressed, and the room's pointer has nothing of the kind --
            // and a window pressed to bring it forward is not brought by a drag begun in it: macOS
            // leaves a window behind while something is dragged out of it (a list's row, a file,
            // chosen text). That is the "not direct" of 2026-11-11. Four points, about what an
            // application itself lets pass before it calls a press a drag.
            if let pressed = pressedInScreenAt {
                if hypot(p.x - pressed.x, p.y - pressed.y) < 4 { return }
                pressedInScreenAt = nil
            }
            dragTo(p, always: false)
            return
        }
        // **In a screen the pointer is the Mac's real one**: put where the room's is, and moved
        // as a mouse moves it, so that whatever is under it there knows.
        PointerLog.shared.inScreen = entries[id]?.info.display != nil
        // **While the hand moves, the hand has the cursor.** The room says where its pointer is
        // a frame or two late: put there, the cursor went back to where the hand had been,
        // the hand's next movement sent the pointer on from there, further each time -- 324,
        // 1012, 1678 points (pointer.log). So the head puts the cursor only with the hand still,
        // and until then what the room says is not taken over what the hand has done.
        let screen = entries[id]?.info.display != nil
        // (Not with a finger on the trackpad: then the fingers drive the pointer and the cursor
        // is only ever put, so it goes with the pointer, always.)
        if screen, !RoomTap.shared.fingerDriven, RoomTap.shared.handIsMoving, !down.contains(id) {
            let here = CGEvent(source: nil)?.location ?? p
            let gap = hypot(here.x - p.x, here.y - p.y)
            if gap > 6 { entries[id]?.capture?.showCursor(false) } else if gap < 3 { entries[id]?.capture?.showCursor(true) }
            // The hand may stop with no more word from the room: then the cursor is put
            // where the pointer is, and shown, a moment after.
            if !catchUpDue {
                catchUpDue = true
                queue.asyncAfter(deadline: .now() + 0.1) { [self] in catchUp() }
            }
            return
        }
        setScreenPointer(screen && !down.contains(id) ? p : nil)
        if screen { entries[id]?.capture?.showCursor(true) }
        if screen {
            // Only when it has strayed: the hand moves both the room's pointer and the real
            // cursor by the same travel, so they stay together. Put on every movement, as it
            // was, each put came back inside a later movement, and with the Mac busy the
            // pointer jumped about the screen.
            let here = CGEvent(source: nil)?.location ?? p
            if hypot(here.x - p.x, here.y - p.y) > (RoomTap.shared.fingerDriven ? 0.5 : 3) {
                PointerLog.shared.note(String(format: "put %.1f %.1f from %.1f %.1f (room %.1f %.1f in window %ld)", p.x, p.y, here.x, here.y, x, y, Int(id)))
                RoomTap.shared.warp(to: p)
                post(CGEvent(mouseEventSource: source, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left))
            }
            return
        }
        PointerLog.shared.note(String(format: "window %.1f %.1f -> %.1f %.1f (window %ld)", x, y, p.x, p.y, Int(id)))
        // Only pointed at, the real cursor is left alone and the application is told by an
        // event of its own: enough for what lights up under a pointer.
        if let pid = entries[id]?.info.pid, let event = CGEvent(mouseEventSource: source, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left) {
            event.setIntegerValueField(.eventSourceUserData, value: spatiandEventMark)
            event.postToPid(pid)
        }
    }

    private func button(_ id: UInt32, code: Int, pressed: Bool) {
        // **A release is never dropped**: with the window's picture gone there is no place in it,
        // and it is let go where the real cursor is -- unless it was let go of already, as the
        // picture went (`letGoOfPress`).
        let found = point(id)
        let left = code != 0x111 && code != 0x112
        if found == nil, pressed || (left && down.isEmpty) { return }
        guard let p = found ?? CGEvent(source: nil)?.location else { return }
        let (button, downType, upType): (CGMouseButton, CGEventType, CGEventType)
        switch code {
        case 0x111: (button, downType, upType) = (.right, .rightMouseDown, .rightMouseUp)
        case 0x112: (button, downType, upType) = (.center, .otherMouseDown, .otherMouseUp)
        default: (button, downType, upType) = (.left, .leftMouseDown, .leftMouseUp)
        }
        if pressed {
            // **Not brought forward when the press is on what the application has put up
            // itself.** A list of profiles, a bubble, a popover is a window of its own that
            // goes away when another of the application's windows is made the main one --
            // which bringing the window forward does. So a press on one closed it, and what
            // was pressed in it was never chosen. Where what is on top at that point is the
            // window itself, or something of the application's that is not one of its windows,
            // there is nothing to bring: the application is made the active one and no more.
            if entries[id]?.info.display != nil {
                // A screen: the press is the Mac's own, and what it brings forward is the Mac's to say.
                focused = id
                raiseDue = nil
                pressedInScreenAt = button == .left ? p : nil
            } else if let info = entries[id]?.info, let top = topWindow(at: p, for: info.pid), top.pid == info.pid,
               top.id == info.windowID || !entries.values.contains(where: { $0.info.windowID == top.id }) {
                focused = id
                let app = NSRunningApplication(processIdentifier: info.pid)
                if top.id != info.windowID { print("windows: a press on something \(info.app) has put up beside its window; the window is left where it is\(app?.isActive == true ? "" : ", and the application made the active one")") }
                if app?.isActive != true {
                    app?.activate(options: [])
                    let deadline = Date().addingTimeInterval(0.25)
                    while app?.isActive != true, Date() < deadline { usleep(5_000) }
                }
            } else if focused != id { focus(id, acting: true) } else { raise(id) }
            // Pressed: whatever was waiting to be brought forward has been, or is not wanted.
            if entries[id]?.info.display == nil {
                if raiseDue != nil, let info = entries[id]?.info, onScreenInRoom(info) { print("windows: \(info.app) (\(id)) is pressed in its own picture; brought forward on its screen, which is in the room") }
                raiseDue = nil
            }
            RoomTap.shared.warp(to: p)
            // Twice in the same place, soon enough, is a double click: said in the event, since
            // the system that would have counted them never saw them.
            let now = Date()
            let near = hypot(p.x - lastClick.1.x, p.y - lastClick.1.y) < 6
            let count = button == .left && near && now.timeIntervalSince(lastClick.0) < NSEvent.doubleClickInterval ? lastClick.2 + 1 : 1
            if button == .left {
                lastClick = (now, p, count); down.insert(id); noteDrag(id)
                dragBoardAtPress = NSPasteboard(name: .drag).changeCount
                draggedTold = false
            }
            let event = CGEvent(mouseEventSource: source, mouseType: downType, mouseCursorPosition: p, mouseButton: button)
            event?.setIntegerValueField(.mouseEventClickState, value: Int64(count))
            PointerLog.shared.note({
                let front = NSWorkspace.shared.frontmostApplication
                let top = topWindow(at: p, for: entries[id]?.info.pid ?? 0)
                return String(format: "press window %ld at %.1f %.1f count %ld flags %llx | front %@ (app wanted %@) | top window there %@ (wanted %@) | cursor now %@", Int(id), p.x, p.y, count, RoomTap.shared.flags.rawValue, front?.bundleIdentifier ?? "?", entries[id]?.info.bundle ?? "?", top.map { String($0.id) } ?? "none", entries[id].map { String($0.info.windowID) } ?? "?", String(describing: CGEvent(source: nil)?.location))
            }())
            post(event)
        } else {
            // Not the buddy's: the window is told its button is up when the pointer is taken
            // from it for the room's drag.
            if button == .left, roomDrag != nil { return }
            // Let go of in whichever window the drag has gone on to: the drag's release.
            let dragged = button == .left && !down.isEmpty
            if button == .left {
                down.removeAll(); noteDrag(nil); pressedInScreenAt = nil
                if draggedTold || dragRef != nil || dragOff { sp_mac_drag(0, nil) }
                draggedTold = false
                // Let go of over another window: the room says where its pointer is afresh.
                if let over = dragRef { dragRef = nil; at[over] = nil; notePointer(over, nil) }
                setDragOff(false)
                reachOnRelease()
            }
            rescanSoon()
            lookBeside(id)
            // A click may have been a menu's Copy.
            PasteboardEvents.poke()
            // Let go where the real cursor is, which is where the drag has taken it.
            let p = dragged ? (CGEvent(source: nil)?.location ?? p) : p
            let event = CGEvent(mouseEventSource: source, mouseType: upType, mouseCursorPosition: p, mouseButton: button)
            event?.setIntegerValueField(.mouseEventClickState, value: Int64(button == .left ? lastClick.2 : 1))
            PointerLog.shared.note(String(format: "release window %ld at %.1f %.1f flags %llx", Int(id), p.x, p.y, RoomTap.shared.flags.rawValue))
            post(event)
        }
    }

    private func scroll(_ id: UInt32, across: Double, down: Double) {
        guard let p = point(id) else { return }
        // The compositor's units are a wheel's: fifteen to a notch, and near enough to pixels.
        let event = CGEvent(scrollWheelEvent2Source: source, units: .pixel, wheelCount: 2, wheel1: Int32(-down.rounded()), wheel2: Int32(-across.rounded()), wheel3: 0)
        event?.location = p
        post(event)
    }

    /// The flags a key posted now carries: the real keyboard's (caps lock among them), and the
    /// modifiers the room holds, whoever pressed them. The real keyboard's alone left the
    /// on-screen keyboard's shift and dictation's off every key (2026-11-10: "?" typed as "/").
    /// The real keyboard's as the tap hears it, whoever has the keys (`RoomTap.flags`) -- never
    /// macOS's HID state, which the keys posted here are part of: read for each key, a Shift
    /// posted for one capital was still in it when its release was posted, which then carried
    /// Shift too, and every key dictated after came out shifted ("IT IS NOT FIXED>", 2026-12-05).
    private func keyFlags() -> CGEventFlags {
        var flags = RoomTap.shared.flags
        let held = heldModifiers
        if held.contains(0x38) || held.contains(0x3C) { flags.insert(.maskShift) }
        if held.contains(0x3B) || held.contains(0x3E) { flags.insert(.maskControl) }
        if held.contains(0x3A) || held.contains(0x3D) { flags.insert(.maskAlternate) }
        if held.contains(0x37) || held.contains(0x36) { flags.insert(.maskCommand) }
        return flags
    }

    private func key(_ code: UInt16, down: Bool, isRepeat: Bool = false) {
        // As macOS calls the key on this keyboard (an ISO one has two the other way about).
        // A repeat comes straight from the tap, as macOS said it.
        let code = isRepeat ? code : KeyMap.place(code)
        // Modifier keys are not posted as keys: they are the flags on the keys that follow.
        if [0x38, 0x3C, 0x3B, 0x3E, 0x3A, 0x3D, 0x37, 0x36, 0x39].contains(code) {
            if code != 0x39 {
                if down { heldModifiers.insert(code) } else { heldModifiers.remove(code) }
            }
            let event = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(code), keyDown: down)
            event?.type = .flagsChanged
            event?.flags = keyFlags()
            post(event)
            return
        }
        // To the window the room says has the keys, whatever the Mac has in front by now.
        // (And one given the keys without being brought forward, its screen being in the room,
        // is brought now: the buddy is typing into it.)
        if down, focused != 0, entries[focused]?.info.display == nil, let pid = entries[focused]?.info.pid,
           raiseDue == focused || NSWorkspace.shared.frontmostApplication?.processIdentifier != pid {
            if raiseDue == focused, let info = entries[focused]?.info { print("windows: \(info.app) (\(focused)) is typed in; brought forward on its screen, which is in the room") }
            raiseDue = nil
            raise(focused)
        }
        let event = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(code), keyDown: down)
        let flags = keyFlags()
        event?.flags = flags
        if isRepeat { event?.setIntegerValueField(.keyboardEventAutorepeat, value: 1) }
        post(event)
        // (And the clipboard: Command-C, -X.)
        if !down, flags.contains(.maskCommand) { rescanSoon(); PasteboardEvents.poke() }
        // An input method's candidates, a list under a field.
        if down { lookBeside(focused) }
    }

    /// Something was pressed or typed in this window: what may have come to hang by it, or by
    /// another window of its program's, is looked at in a moment.
    private func lookBeside(_ id: UInt32) {
        guard let pid = entries[id]?.info.pid, entries[id]?.info.display == nil else { return }
        for entry in entries.values where entry.info.pid == pid && entry.info.display == nil { entry.capture?.lookSoon() }
    }

    private func close(_ id: UInt32) {
        guard let entry = entries[id] else { return }
        // The window's own close button, pressed: so a document that is unsaved asks, as it would.
        if let ax = MacWindows.axWindow(entry.info) {
            var button: CFTypeRef?
            if AXUIElementCopyAttributeValue(ax, kAXCloseButtonAttribute as CFString, &button) == .success, let button {
                AXUIElementPerformAction(button as! AXUIElement, kAXPressAction as CFString)
                return
            }
        }
        gone(id)
    }
}

/// Sizes asked for in a stream, given once the stream stops. For this Mac's own windows only: a
/// Wayland application resizes as fast as it is asked and is not treated so.
final class SettledResize {
    private let queue = DispatchQueue(label: "spatiand.resize", qos: .userInitiated)
    private let lock = NSLock()
    private var waiting: [UInt32: DispatchWorkItem] = [:]
    /// How long nothing new must have been asked for.
    var quiet = 0.15

    func want(_ window: UInt32, _ apply: @escaping () -> Void) {
        let item = DispatchWorkItem(block: apply)
        lock.lock()
        waiting[window]?.cancel()
        waiting[window] = item
        lock.unlock()
        queue.asyncAfter(deadline: .now() + quiet, execute: item)
    }
}
