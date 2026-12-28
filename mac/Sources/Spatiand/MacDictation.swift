//
//  MacDictation.swift
//  Dictation with no glasses on: a switch in the menu bar, and while it is on the microphone is
//  open and what is said is typed into the Mac's front window. The work is the room's own
//  (`dictate::on_a_desktop`, docs/ai-integrations.md); what is here is the switch, what is in
//  front, the typing, and the card a terminal's words wait on.
//
//  In the glasses this gives way to the keyboard's mic key: the room holds the Mac's keyboard
//  then, and its windows are what is being spoken to.
//

import AppKit
import AVFoundation
import CSpatiand

final class MacDictation {
    static let shared = MacDictation()

    /// Called on the main thread as listening starts and stops.
    var onListening: ((Bool) -> Void)?

    /// The switch, kept across launches.
    var enabled: Bool {
        get { UserDefaults.standard.bool(forKey: "dictation") }
        set {
            UserDefaults.standard.set(newValue, forKey: "dictation")
            if newValue {
                allowThenApply()
            } else {
                apply()
            }
        }
    }

    private(set) var listening = false
    /// When it last stopped listening: its last phrase is written a little after, and typed only
    /// where it was said, so what comes to the front is still told for a minute.
    private var stopped = Date.distantPast
    private var writing: Bool { listening || Date().timeIntervalSince(stopped) < 60 }
    private let typing = DispatchQueue(label: "spatiand.dictation.typing", qos: .userInitiated)
    private let card = DictationCard()

    /// Begin following the switch, at launch.
    ///
    /// **Nothing here runs by the clock** (it looked ten times a second, from launch, whether or
    /// not dictation was on): what is said is told by the Rust side as it is said
    /// (`sp_dictation_on_said`); whether to listen follows the switch, the microphone's
    /// permission and the room going into the glasses and out (`roomChanged`); what is in front
    /// is told when another application comes forward, and again after each phrase is typed.
    func begin() {
        sp_dictation_on_said(nil) { _ in DispatchQueue.main.async { MacDictation.shared.drain() } }
        NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
        ) { [weak self] _ in
            // (And whether the microphone has been allowed meanwhile, in System Settings.)
            self?.apply()
            if self?.writing == true { self?.tellFocus() }
        }
        if enabled { allowThenApply() }
        drain()
    }

    /// The room went into the glasses or came out of them.
    func roomChanged() {
        DispatchQueue.main.async { self.apply() }
    }

    /// Asked where its questions can be seen: the switch is pressed here, not in the room.
    private func allowThenApply() {
        _ = RoomTap.allowed(ask: true)
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized:
            sp_microphone_allowed(true)
            apply()
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .audio) { granted in
                DispatchQueue.main.async {
                    sp_microphone_allowed(granted)
                    if !granted {
                        self.enabled = false
                        self.card.show("macOS has not allowed Spatiand the microphone.")
                    }
                    self.apply()
                }
            }
        default:
            enabled = false
            card.show("Allow Spatiand the microphone in System Settings \u{2192} Privacy & Security, then turn dictation on.")
        }
    }

    private func apply() {
        let wanted = enabled && !Room.shared.inGlasses
            && AVCaptureDevice.authorizationStatus(for: .audio) == .authorized
        guard wanted != listening else { return }
        listening = wanted
        if wanted { tellFocus() } else { stopped = Date() }
        sp_dictation_listen(wanted)
        print("dictation: \(wanted ? "listening" : "not listening")")
        onListening?(wanted)
    }

    private func tellFocus() {
        guard let front = NSWorkspace.shared.frontmostApplication, let bundle = front.bundleIdentifier else { return }
        let pid = front.processIdentifier
        MacDescribe.describe(bundle: bundle) { json in
            json.withCString { sp_dictation_focus(pid, $0) }
        }
    }

    private func drain() {
        var kind: Int32 = 0
        while let words = sp_dictation_next(&kind) {
            let said = String(cString: words)
            sp_dictation_free(words)
            switch kind {
            case 1:
                type(said)
                // What is in the window now, for the next phrase's sake.
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { [weak self] in
                    if self?.listening == true { self?.tellFocus() }
                }
            case 2: offer(said, heading: "Type into the terminal?")
            case 5: offer(said, heading: "Said to another window. Type it here?")
            case 4:
                enabled = false
                card.show(said)
            default: card.show(said)
            }
        }
    }

    /// Words that wait on the card: typed where the buddy agreed to. The card stays until it is
    /// answered, and another application may be in front by then: it is asked again, for that one.
    private func offer(_ said: String, heading: String) {
        let meant = NSWorkspace.shared.frontmostApplication?.processIdentifier
        card.show(said, heading: heading) { [weak self] in
            if NSWorkspace.shared.frontmostApplication?.processIdentifier == meant {
                self?.type(said)
            } else {
                self?.offer(said, heading: "Another window is in front now. Type it there?")
            }
        }
    }

    private func type(_ words: String) {
        guard RoomTap.allowed(ask: false) else {
            card.show("Allow Spatiand Accessibility, to type what was said.")
            return
        }
        typing.async {
            guard let source = CGEventSource(stateID: .hidSystemState) else { return }
            SpatiKeyTyping.post(text: words, source: source)
        }
    }
}

/// A small card at the top right of the screen, which takes no focus from what is being typed in.
private final class DictationCard {
    private var panel: NSPanel?
    private var action: (() -> Void)?
    private var closing: DispatchWorkItem?

    /// With an action it stays until it is answered; without, it goes by itself.
    func show(_ words: String, heading: String = "Dictation", action: (() -> Void)? = nil) {
        self.panel?.orderOut(nil)
        self.action = action
        closing?.cancel()
        let width: CGFloat = 380
        let panel = NSPanel(contentRect: NSRect(x: 0, y: 0, width: width, height: 100),
                            styleMask: [.nonactivatingPanel, .titled, .fullSizeContentView], backing: .buffered, defer: false)
        panel.level = .floating
        panel.isReleasedWhenClosed = false
        panel.titleVisibility = .hidden
        panel.titlebarAppearsTransparent = true
        panel.hidesOnDeactivate = false
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]

        let title = NSTextField(labelWithString: heading)
        title.font = .boldSystemFont(ofSize: 13)
        let body = NSTextField(wrappingLabelWithString: words)
        body.preferredMaxLayoutWidth = width - 32
        let stack = NSStackView(views: [title, body])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 6
        stack.edgeInsets = NSEdgeInsets(top: 24, left: 16, bottom: 14, right: 16)
        if action != nil {
            let type = NSButton(title: "Type", target: self, action: #selector(answerType))
            type.keyEquivalent = ""
            let discard = NSButton(title: "Discard", target: self, action: #selector(answerDiscard))
            let buttons = NSStackView(views: [type, discard])
            stack.addArrangedSubview(buttons)
        }
        panel.contentView = stack
        stack.layoutSubtreeIfNeeded()
        let size = stack.fittingSize
        let screen = NSScreen.main?.visibleFrame ?? .zero
        panel.setFrame(NSRect(x: screen.maxX - width - 12, y: screen.maxY - size.height - 12, width: width, height: size.height), display: true)
        panel.orderFrontRegardless()
        self.panel = panel
        if action == nil {
            let later = DispatchWorkItem { [weak self] in self?.dismiss() }
            closing = later
            DispatchQueue.main.asyncAfter(deadline: .now() + 8, execute: later)
        }
    }

    private func dismiss() {
        panel?.orderOut(nil)
        panel = nil
        action = nil
    }

    @objc private func answerType() {
        let action = self.action
        dismiss()
        action?()
    }

    @objc private func answerDiscard() {
        dismiss()
    }
}
