//  MacEvents.swift — what the Mac says has changed, heard once here and told to whoever needs it.
//
//  The owner, 2026-12-08: "I just do not like something run in background ... could it just check
//  event based?", and on 12-11, of eleven timers: "Can they be streamed to be less timer?" So the
//  Mac's own windows, displays, sound and settings are not looked at every so often to see whether
//  something changed: macOS says when it does, here, and each part of Spatiand that cared is told.
//
//  - `WindowEvents`: an accessibility observer on every running application (a window opened,
//    closed, moved, resized, retitled, minimised, focused; a menu opened or closed), with the
//    workspace's own news (an application launched, quit, brought forward, hidden; another space).
//    What the room lists (`RoomWindows`), what each capture follows (`MacCapture`), what a host
//    offers its session (`MacHost`) and the banners (`Notices`) all hang on it.
//  - `DisplayEvents`: CoreGraphics' word that a display came, went, or changed its mode or place.
//  - `AudioEvents`: CoreAudio's word that a process began or stopped playing or recording, or a
//    device came or went: the room's placed sound (`MacSound`) and the host's microphone.
//  - `FolderWatch`: FSEvents on a folder: the settings and the owner's list of devices.
//
//  Bursts are told once: a window dragged says "moved" sixty times a second, and that is told at
//  most ten times a second, by one short deadline that is set by the first and not by each.

import AppKit
import ApplicationServices
import CoreAudio

// MARK: windows

final class WindowEvents {
    static let shared = WindowEvents()

    /// Everything below is touched on this queue only.
    private let queue = DispatchQueue(label: "spatiand.windowevents", qos: .userInitiated)
    /// The observers' callbacks arrive on a thread of their own: an application that is slow to
    /// answer an accessibility question holds up that thread and not the main one, where the
    /// mouse and keys come in.
    private var loop: CFRunLoop?
    private var observers: [pid_t: AXObserver] = [:]
    /// Applications that could not be listened to, and what they are called: each said once.
    private var unheard: [pid_t: String] = [:]
    /// Applications being tried again, still starting up when first asked.
    private var retrying: Set<pid_t> = []
    private var windowSubscribers: [Int: (Set<pid_t>) -> Void] = [:]
    private var frameSubscribers: [Int: (Set<CGWindowID>) -> Void] = [:]
    private var pendingApps: Set<pid_t> = []
    private var pendingFrames: Set<CGWindowID> = []
    private var appsDue = false
    private var framesDue = false
    private var started = false
    private var running: NSKeyValueObservation?
    private var said: Set<String> = []

    /// The applications whose windows say when they move or change size: a capture of any other
    /// application's window looks at it itself (`MacCapture`). Read from any thread.
    private let heardLock = NSLock()
    private var framesHeard: Set<pid_t> = []
    private var tokens = 0

    /// "All of them": a space changed, the session's own idea of what is open may be stale.
    static let everyone: pid_t = 0

    /// What is asked of each application: told of it, at the application.
    private static let atApplication: [String] = [
        kAXWindowCreatedNotification, kAXFocusedWindowChangedNotification, kAXWindowMovedNotification,
        kAXWindowResizedNotification, kAXTitleChangedNotification, kAXUIElementDestroyedNotification,
        kAXMenuOpenedNotification, kAXMenuClosedNotification,
    ]
    /// And of a few applications, more: Notification Center puts its banners up in windows it may
    /// keep, and what changes is what is in them (`Notices`). Each kind heard is said once.
    private static let more: [String: [String]] = [
        "com.apple.notificationcenterui": [kAXCreatedNotification, kAXLayoutChangedNotification, kAXValueChangedNotification],
    ]
    private var moreHeard: [pid_t: String] = [:]
    /// And of each window: macOS tells these only to whoever asked the window itself.
    private static let atWindow: [String] = [
        kAXUIElementDestroyedNotification, kAXWindowMiniaturizedNotification, kAXWindowDeminiaturizedNotification,
    ]

    /// Begin listening. Safe to call again. Needs Accessibility; without it nothing is heard, and
    /// it is tried again each time an application is brought forward.
    func start() {
        queue.async { [self] in
            guard !started else { return }
            started = true
            let ready = DispatchSemaphore(value: 0)
            let thread = Thread { [weak self] in
                self?.loop = CFRunLoopGetCurrent()
                ready.signal()
                // A port, so that the run loop has something to wait on before the first observer.
                RunLoop.current.add(NSMachPort(), forMode: .default)
                while true { RunLoop.current.run(mode: .default, before: .distantFuture) }
            }
            thread.name = "spatiand.windowevents"
            thread.qualityOfService = .userInitiated
            thread.start()
            ready.wait()
            DispatchQueue.main.async { [self] in
                let centre = NSWorkspace.shared.notificationCenter
                for name in [NSWorkspace.didActivateApplicationNotification, NSWorkspace.didHideApplicationNotification,
                             NSWorkspace.didUnhideApplicationNotification, NSWorkspace.didLaunchApplicationNotification,
                             NSWorkspace.didTerminateApplicationNotification] {
                    centre.addObserver(forName: name, object: nil, queue: nil) { [weak self] note in
                        let pid = (note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication)?.processIdentifier ?? Self.everyone
                        self?.queue.async { self?.workspaceSaid(pid, activated: name == NSWorkspace.didActivateApplicationNotification) }
                    }
                }
                centre.addObserver(forName: NSWorkspace.activeSpaceDidChangeNotification, object: nil, queue: nil) { [weak self] _ in
                    self?.queue.async { self?.changed(Self.everyone) }
                }
                // Every application, agents and the system's own askers among them: the
                // workspace's launch news is not said for all of them.
                running = NSWorkspace.shared.observe(\.runningApplications) { [weak self] _, _ in
                    self?.queue.async { self?.follow() }
                }
                queue.async { [self] in follow() }
            }
        }
    }

    /// Told, on this hub's queue, of the applications whose windows came, went, were retitled,
    /// focused or minimised, or that launched, quit, came forward or were hidden; `everyone` for
    /// a change of space. Returns what `cancel` takes.
    @discardableResult
    func onWindows(_ told: @escaping (Set<pid_t>) -> Void) -> Int {
        let token = nextToken()
        queue.async { [self] in windowSubscribers[token] = told }
        return token
    }

    /// Told, on this hub's queue, of the windows that moved or changed size.
    @discardableResult
    func onFrames(_ told: @escaping (Set<CGWindowID>) -> Void) -> Int {
        let token = nextToken()
        queue.async { [self] in frameSubscribers[token] = told }
        return token
    }

    func cancel(_ token: Int) {
        queue.async { [self] in
            windowSubscribers[token] = nil
            frameSubscribers[token] = nil
        }
    }

    /// Whether this application's windows say when they move and change size.
    func hearsFrames(of pid: pid_t) -> Bool {
        heardLock.lock(); defer { heardLock.unlock() }
        return framesHeard.contains(pid)
    }

    private func nextToken() -> Int {
        heardLock.lock(); defer { heardLock.unlock() }
        tokens += 1
        return tokens
    }

    // MARK: on the queue

    private func workspaceSaid(_ pid: pid_t, activated: Bool) {
        // One that could not be listened to (Accessibility not yet allowed, or still starting)
        // is asked again when it comes forward.
        if activated, pid != Self.everyone, observers[pid] == nil, let app = NSRunningApplication(processIdentifier: pid) {
            unheard[pid] = nil
            observe(app)
        }
        changed(pid)
    }

    /// Listen to every application running, and stop listening to the ones that have gone.
    private func follow() {
        let apps = NSWorkspace.shared.runningApplications
        let now = Set(apps.map(\.processIdentifier))
        moreHeard = moreHeard.filter { now.contains($0.key) }
        for (pid, observer) in observers where !now.contains(pid) {
            if let loop { CFRunLoopRemoveSource(loop, AXObserverGetRunLoopSource(observer), .commonModes) }
            observers[pid] = nil
            heardLock.lock(); framesHeard.remove(pid); heardLock.unlock()
            changed(pid)
        }
        unheard = unheard.filter { now.contains($0.key) }
        retrying.formIntersection(now)
        let me = ProcessInfo.processInfo.processIdentifier
        // Only what can put up a window: not the background processes that have none, which do
        // not answer and would each be waited for. The system's askers, and Notification
        // Center, whatever they call themselves; and its text input, whose question about
        // dictation and whose bubbles are windows too.
        for app in apps where app.processIdentifier != me && observers[app.processIdentifier] == nil
            && (app.activationPolicy != .prohibited || MacWindows.promptAgents.contains(app.bundleIdentifier ?? "") || MacWindows.isTextInput(app.processIdentifier) || Self.more[app.bundleIdentifier ?? ""] != nil)
            && unheard[app.processIdentifier] == nil && !retrying.contains(app.processIdentifier) {
            observe(app)
        }
    }

    private func observe(_ app: NSRunningApplication, attempt: Int = 0) {
        let pid = app.processIdentifier
        guard pid > 0, observers[pid] == nil, let loop, !app.isTerminated else { return }
        guard AXIsProcessTrusted() else { return }
        let name = app.localizedName ?? app.bundleIdentifier ?? "process \(pid)"
        var made: AXObserver?
        guard AXObserverCreate(pid, WindowEvents.callback, &made) == .success, let observer = made else {
            unheard[pid] = name
            say("window events: \(name) cannot be listened to; its windows are looked at by other means")
            return
        }
        let element = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(element, 0.5)
        let refcon = UnsafeMutableRawPointer(bitPattern: Int(pid))
        var refused: [String: AXError] = [:]
        for kind in Self.atApplication {
            let result = AXObserverAddNotification(observer, element, kind as CFString, refcon)
            if result != .success && result != .notificationAlreadyRegistered { refused[kind] = result }
        }
        if let extra = Self.more[app.bundleIdentifier ?? ""] {
            for kind in extra { _ = AXObserverAddNotification(observer, element, kind as CFString, refcon) }
            moreHeard[pid] = name
        }
        if refused[kAXWindowCreatedNotification] != nil {
            // Still starting, most often: asked again a little later, a few times.
            let why = refused[kAXWindowCreatedNotification]!
            if why == .cannotComplete, attempt < (app.activationPolicy == .regular ? 5 : 1) {
                retrying.insert(pid)
                queue.asyncAfter(deadline: .now() + 0.5 * Double(1 << attempt)) { [weak self] in
                    guard let self else { return }
                    self.retrying.remove(pid)
                    if let again = NSRunningApplication(processIdentifier: pid) { self.observe(again, attempt: attempt + 1) }
                }
                return
            }
            unheard[pid] = name
            // Only an application with windows is worth a line.
            if app.activationPolicy != .prohibited {
                say("window events: \(name) does not say when its windows come and go (\(why.rawValue)); they are found when it comes forward or is clicked in")
            }
            // The system's text input is started to put something up: looked at as it has.
            if MacWindows.isTextInput(pid) { queue.asyncAfter(deadline: .now() + 1) { [weak self] in self?.changed(pid) } }
            return
        }
        CFRunLoopAddSource(loop, AXObserverGetRunLoopSource(observer), .commonModes)
        observers[pid] = observer
        if refused[kAXWindowMovedNotification] == nil && refused[kAXWindowResizedNotification] == nil {
            heardLock.lock(); framesHeard.insert(pid); heardLock.unlock()
        } else if app.activationPolicy == .regular {
            say("window events: \(name) does not say when its windows move or change size; a window of it in the room is looked at while it is shown")
        }
        // Each window it has now, for what is told only at the window.
        var value: CFTypeRef?
        if AXUIElementCopyAttributeValue(element, kAXWindowsAttribute as CFString, &value) == .success, let windows = value as? [AXUIElement] {
            for window in windows { watch(window, observer, refcon) }
        }
        // What it opened before it was listened to is looked at now.
        changed(pid)
    }

    private func watch(_ window: AXUIElement, _ observer: AXObserver, _ refcon: UnsafeMutableRawPointer?) {
        for kind in Self.atWindow { _ = AXObserverAddNotification(observer, window, kind as CFString, refcon) }
    }

    private func say(_ line: String) {
        if said.insert(line).inserted { print(line) }
    }

    /// The observers' callback, on the observers' thread.
    private static let callback: AXObserverCallback = { _, element, notification, refcon in
        let pid = pid_t(truncatingIfNeeded: Int(bitPattern: refcon))
        WindowEvents.shared.heard(pid, element, notification as String)
    }

    private func heard(_ pid: pid_t, _ element: AXUIElement, _ kind: String) {
        switch kind {
        case kAXWindowMovedNotification, kAXWindowResizedNotification:
            guard let id = MacWindows.number(of: element) else { return }
            queue.async { [self] in moved(id) }
        case kAXWindowCreatedNotification:
            queue.async { [self] in
                if let observer = observers[pid] { watch(element, observer, UnsafeMutableRawPointer(bitPattern: Int(pid))) }
                if let name = moreHeard[pid] { say("window events: \(name) said \(kind)") }
                changed(pid)
            }
        case kAXTitleChangedNotification:
            // Told of every element's title; only a window's is news here.
            var role: CFTypeRef?
            guard AXUIElementCopyAttributeValue(element, kAXRoleAttribute as CFString, &role) == .success,
                  (role as? String) == (kAXWindowRole as String) else { return }
            queue.async { [self] in changed(pid) }
        default:
            queue.async { [self] in
                if let name = moreHeard[pid] { say("window events: \(name) said \(kind)") }
                changed(pid)
            }
        }
    }

    private func changed(_ pid: pid_t) {
        pendingApps.insert(pid)
        guard !appsDue else { return }
        appsDue = true
        queue.asyncAfter(deadline: .now() + 0.15) { [self] in
            appsDue = false
            let apps = pendingApps
            pendingApps = []
            for told in windowSubscribers.values { told(apps) }
        }
    }

    private func moved(_ id: CGWindowID) {
        pendingFrames.insert(id)
        guard !framesDue else { return }
        framesDue = true
        queue.asyncAfter(deadline: .now() + 0.1) { [self] in
            framesDue = false
            let ids = pendingFrames
            pendingFrames = []
            for told in frameSubscribers.values { told(ids) }
        }
    }
}

// MARK: displays

/// CoreGraphics' word that the displays changed: one came or went, changed its mode, moved,
/// began or stopped mirroring. Registered once; each subscriber is told on the main thread.
enum DisplayEvents {
    private static var subscribers: [Int: (CGDirectDisplayID, CGDisplayChangeSummaryFlags) -> Void] = [:]
    private static var registered = false
    private static var tokens = 0

    /// Told on the main thread of each display that changed, and how (`[]` and display 0 when
    /// AppKit says the screens changed without CoreGraphics naming one). Call on the main thread.
    @discardableResult
    static func subscribe(_ told: @escaping (CGDirectDisplayID, CGDisplayChangeSummaryFlags) -> Void) -> Int {
        start()
        tokens += 1
        subscribers[tokens] = told
        return tokens
    }

    static func cancel(_ token: Int) {
        DispatchQueue.main.async { subscribers[token] = nil }
    }

    private static func start() {
        guard !registered else { return }
        registered = true
        CGDisplayRegisterReconfigurationCallback({ display, flags, _ in
            // Said twice for each change: before it, and once it is done. Only the second is news.
            guard !flags.contains(.beginConfigurationFlag) else { return }
            DispatchQueue.main.async { for told in DisplayEvents.subscribers.values { told(display, flags) } }
        }, nil)
        NotificationCenter.default.addObserver(forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main) { _ in
            for told in subscribers.values { told(0, []) }
        }
    }
}

// MARK: sound

/// CoreAudio's word that a process opened or closed its sound, began or stopped playing or
/// recording, or that a sound device came, went, or began or stopped being used. Told, after a
/// burst has settled, on the main thread.
final class AudioEvents {
    static let shared = AudioEvents()

    private let queue = DispatchQueue(label: "spatiand.audioevents", qos: .utility)
    private var listening: [AudioObjectID: [(AudioObjectPropertyAddress, AudioObjectPropertyListenerBlock)]] = [:]
    private var subscribers: [Int: () -> Void] = [:]
    private var tokens = 0
    private var due = false
    private var started = false

    /// Told on the main thread. Call on the main thread.
    @discardableResult
    func subscribe(_ told: @escaping () -> Void) -> Int {
        start()
        tokens += 1
        subscribers[tokens] = told
        return tokens
    }

    func cancel(_ token: Int) {
        DispatchQueue.main.async { [self] in subscribers[token] = nil }
    }

    private static func address(_ selector: AudioObjectPropertySelector, _ scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
    }

    private static func objects(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector) -> [AudioObjectID] {
        var a = address(selector)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(object, &a, 0, nil, &size) == noErr, size > 0 else { return [] }
        var list = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
        guard AudioObjectGetPropertyData(object, &a, 0, nil, &size, &list) == noErr else { return [] }
        return list
    }

    private func start() {
        guard !started else { return }
        started = true
        queue.async { [self] in begin() }
    }

    /// The Mac's sound service has been started again (a driver put on this Mac or taken off it), and
    /// may have forgotten who listens: all of it is listened to anew, and told. On the main thread.
    func again() {
        guard started else { return }
        queue.async { [self] in
            for (object, those) in listening {
                for (address, block) in those {
                    var a = address
                    AudioObjectRemovePropertyListenerBlock(object, &a, queue, block)
                }
            }
            listening = [:]
            begin()
        }
    }

    private func begin() {
        let system = AudioObjectID(kAudioObjectSystemObject)
        listen(system, kAudioHardwarePropertyDevices) { [weak self] in self?.relisten() }
        if #available(macOS 14.2, *) {
            listen(system, kAudioHardwarePropertyProcessObjectList) { [weak self] in self?.relisten() }
        }
        relisten()
    }

    private func listen(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector, then: @escaping () -> Void) {
        var a = Self.address(selector)
        let block: AudioObjectPropertyListenerBlock = { _, _ in then() }
        if AudioObjectAddPropertyListenerBlock(object, &a, queue, block) == noErr {
            listening[object, default: []].append((a, block))
        }
    }

    /// Listen to each process and device there is now, and to none that has gone; then tell.
    private func relisten() {
        let system = AudioObjectID(kAudioObjectSystemObject)
        var now = Set(Self.objects(system, kAudioHardwarePropertyDevices))
        var processes: Set<AudioObjectID> = []
        if #available(macOS 14.2, *) { processes = Set(Self.objects(system, kAudioHardwarePropertyProcessObjectList)) }
        now.formUnion(processes)
        for (object, those) in listening where object != system && !now.contains(object) {
            for (address, block) in those {
                var a = address
                AudioObjectRemovePropertyListenerBlock(object, &a, queue, block)
            }
            listening[object] = nil
        }
        for object in now where listening[object] == nil {
            if processes.contains(object) {
                if #available(macOS 14.2, *) {
                    listen(object, kAudioProcessPropertyIsRunningOutput) { [weak self] in self?.changed() }
                    listen(object, kAudioProcessPropertyIsRunningInput) { [weak self] in self?.changed() }
                    listen(object, kAudioProcessPropertyDevices) { [weak self] in self?.changed() }
                }
            } else {
                listen(object, kAudioDevicePropertyDeviceIsRunningSomewhere) { [weak self] in self?.changed() }
            }
            // (One that could not be listened to is not asked again each time.)
            if listening[object] == nil { listening[object] = [] }
        }
        changed()
    }

    private func changed() {
        guard !due else { return }
        due = true
        queue.asyncAfter(deadline: .now() + 0.25) { [self] in
            due = false
            DispatchQueue.main.async { [self] in for told in subscribers.values { told() } }
        }
    }
}

// MARK: folders

/// FSEvents on some folders, and everything under them: `changed` on the main thread, once for
/// what comes within `latency` seconds.
final class FolderWatch {
    private var stream: FSEventStreamRef?
    private let changed: () -> Void

    init?(_ paths: [String], latency: TimeInterval, changed: @escaping () -> Void) {
        self.changed = changed
        var context = FSEventStreamContext(version: 0, info: nil, retain: nil, release: nil, copyDescription: nil)
        context.info = Unmanaged.passUnretained(self).toOpaque()
        let callback: FSEventStreamCallback = { _, info, _, _, _, _ in
            guard let info else { return }
            Unmanaged<FolderWatch>.fromOpaque(info).takeUnretainedValue().changed()
        }
        guard let stream = FSEventStreamCreate(kCFAllocatorDefault, callback, &context, paths as CFArray,
                                               FSEventStreamEventId(kFSEventStreamEventIdSinceNow), latency,
                                               FSEventStreamCreateFlags(kFSEventStreamCreateFlagNone)) else { return nil }
        FSEventStreamSetDispatchQueue(stream, DispatchQueue.main)
        FSEventStreamStart(stream)
        self.stream = stream
    }

    func stop() {
        guard let stream else { return }
        FSEventStreamStop(stream)
        FSEventStreamInvalidate(stream)
        FSEventStreamRelease(stream)
        self.stream = nil
    }

    deinit { stop() }
}

// MARK: the clipboard

/// **macOS says nothing when the pasteboard changes.** So it is looked at when a change could
/// matter, and not every so often: when an application is brought forward (a copy made in one
/// and pasted in another), and when something here is told that one may have been made -- a
/// Command key or a click let go of in a Mac window in the room or a session's, a menu chosen,
/// the room's keys going to another window (`ClipboardSync`).
enum PasteboardEvents {
    static let mayHaveChanged = Notification.Name("spatiand.pasteboardMayHaveChanged")

    /// Something was done that may have copied: looked at now, and once more a moment later,
    /// since an application writes its copy when it gets round to it.
    static func poke() {
        DispatchQueue.main.async {
            NotificationCenter.default.post(name: mayHaveChanged, object: nil)
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { NotificationCenter.default.post(name: mayHaveChanged, object: nil) }
        }
    }
}
