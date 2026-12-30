//  MacSound.swift — the sound of the Mac's applications whose windows are in the room, placed where those windows are.
//
//  One tap for each application that has a window on show in the room (see `MacTap`); what it takes is handed to the
//  compositor (`sp_app_sound`), whose audio engine -- the Deck's -- puts it where the window is, through a measured head,
//  and moves it as the head turns. macOS asks, the first time, whether Spatiand may take other applications' sound, and
//  an application whose sound is taken is silent on the Mac's own speakers: it is heard from its window instead.
//
//  One that was muted or turned down in the room as its last window left it keeps its tap for as long as it goes on
//  playing (the owner, 2026-12-28: "Mac own app stay mute after last window leave room"): let go of, it would be on
//  the speakers at its full volume. The room knows how loud it is (`sp_app_sound_kept`, crates/spatiand/src/heard.rs),
//  and Core Audio whether it still plays.
//
//  If the permission is refused macOS does not say so; the tap simply delivers silence. But an application can also be
//  "playing" silence (a paused video, a call nobody is speaking in). So one whose tap has heard nothing for a good while
//  while Core Audio says it is playing is only let go -- its sound comes back on the speakers, and it is not tapped again
//  for a minute -- and the owner is told once, in case it is the permission.
//
//  A device that uses this Mac takes the sound of the windows it is shown in the same way (`MacHost`), with one of these
//  of its own that hands it to the device: what is heard there is silent here. An application that both the room and a
//  device show has one tap, and is heard in both, as its picture is seen in both.

import AppKit
import AudioToolbox
import CSpatiand

final class MacSound {
    /// Everything here is done on it, the room's and a device's, off the main thread: CoreAudio is asked about every
    /// process that plays, which takes as long as it takes.
    static let queue = DispatchQueue(label: "spatiand.sound", qos: .utility)

    /// Who hears it, how it is handed over, whether a sound is to be kept though its windows have gone, and what is
    /// said as one is let go of.
    private let who: String
    private let hand: (String, [Int16]) -> Void
    private let kept: (String) -> Bool
    private let ended: (String) -> Void
    private var isRoom: Bool { who == "room" }

    /// The room's.
    init() {
        who = "room"
        hand = { sp_app_sound($0, $1, UInt32($1.count / 2), 2) }
        kept = { sp_app_sound_kept($0) }
        ended = { sp_app_sound_ended($0) }
    }

    /// Another's: each application's sound, and a screen's under `MacScreens.bundle`, as interleaved 16-bit stereo at
    /// 48 kHz, on the queue of its tap.
    init(for who: String, hand: @escaping (String, [Int16]) -> Void) {
        self.who = who
        self.hand = hand
        kept = { _ in false }
        ended = { _ in }
    }

    /// Whether a tap has brought any sound since Spatiand started: then it is allowed, and one that brings none is of
    /// an application that plays silence. Under `workedLock`: each tap says so from a queue of its own.
    private static var worked = false
    private static let workedLock = NSLock()
    private static var hasWorked: Bool {
        workedLock.lock(); defer { workedLock.unlock() }
        return worked
    }

    /// Why no application's sound is to be taken where nobody is at the Mac to answer a question of macOS's, or nil: it
    /// is where macOS says that it is allowed, or where it has been seen to be. **Asks nobody anything.** On `queue`.
    static func refused() -> String? {
        guard #available(macOS 14.2, *) else { return "this macOS is older than 14.2" }
        if MacTap.mightAskForMicrophone() { return "the sound output has a microphone of its own, and macOS would ask whether Spatiand may use it" }
        return hasWorked || MacTap.allowed() ? nil : "macOS does not say that Spatiand may take it (System Settings \u{2192} Privacy & Security \u{2192} Screen & System Audio Recording \u{2192} System Audio Recording Only)"
    }

    private var taps: [String: AnyObject] = [:]
    private var heard: [String: Date] = [:]
    private var playingSince: [String: Date] = [:]
    /// Applications let go of for want of sound, and until when; and which have been told of.
    private var restUntil: [String: Date] = [:]
    private var told: Set<String> = []
    /// The applications left out of the screen's sound when its tap was made.
    private var screenApart: [pid_t] = []
    /// Over `heard` and `carried`, which each tap writes from a queue of its own as its sound comes.
    private let lock = NSLock()
    /// Said, on the main thread, when the sound could not be taken: the reason, for the hint.
    var onProblem: ((String) -> Void)?

    var bundles: [String] { Array(taps.keys) }

    /// Make the taps match the applications that have a window in the room. Called when they
    /// change, when a process's sound begins or ends (`AudioEvents`), and when this says: the
    /// seconds until it needs another look though nothing changes -- a tap that has heard
    /// nothing while its application plays (`check`), one resting -- or nil.
    @discardableResult
    func reconcile(wanted: [String: pid_t], screen: Bool = false) -> TimeInterval? {
        guard #available(macOS 14.2, *) else { return nil }
        nextLook = nil
        // Muted or turned down as its last window left the room, it stays so for as long as it plays.
        var wanted = wanted
        for (bundle, object) in taps where wanted[bundle] == nil && bundle != MacScreens.bundle {
            if let tap = object as? MacTap, kept(bundle), tap.isPlaying() { wanted[bundle] = tap.appPID }
        }
        // **A screen on show has the sound of everything on it**: all this Mac plays, but for
        // the applications that have windows of their own in the room, whose sound is at
        // those. Made again whenever which applications those are changes.
        let apart = wanted.values.sorted()
        if screen {
            if let existing = taps[MacScreens.bundle] as? MacTap {
                if apart != screenApart { existing.letGo(by: who); taps[MacScreens.bundle] = nil } else if existing.needsRefresh(), !existing.start() { failed(MacScreens.bundle, existing) }
            }
            if let until = restUntil[MacScreens.bundle], until > Date() {
                lookBy(until)
            } else if taps[MacScreens.bundle] == nil {
                let tap = MacTap(everythingBut: apart)
                if tap.hand(to: who, { [weak self] block, rate in self?.sound(MacScreens.bundle, block, rate) }) {
                    taps[MacScreens.bundle] = tap
                    screenApart = apart
                    print("sound: a screen is on show\(isRoom ? "" : " to a device"), and has the sound of everything but \(wanted.keys.sorted())")
                } else {
                    failed(MacScreens.bundle, tap)
                }
            }
        } else if taps[MacScreens.bundle] != nil {
            drop(MacScreens.bundle)
        }
        for bundle in Array(taps.keys) where wanted[bundle] == nil && bundle != MacScreens.bundle { drop(bundle) }
        for (bundle, pid) in wanted {
            if let until = restUntil[bundle], until > Date() { lookBy(until); continue }
            // (Started again, or the first of two of it has quit.)
            if !isRoom, let existing = taps[bundle] as? MacTap, existing.appPID != pid { drop(bundle) }
            if let existing = taps[bundle] as? MacTap {
                // More of its processes are playing than when the tap was made: made again with them in it.
                // (For a device also one that the room could not make again.)
                if existing.needsRefresh() || !isRoom && !existing.running, !existing.start(), failed(bundle, existing) { continue }
                // One muted or turned down in the room has been heard through its tap, so there is no permission to
                // doubt; let go of in a quiet moment, it would be on the speakers with its next sound.
                // (Nor for a device, once a tap has worked: a film paused for a while is not to begin on the speakers.)
                if kept(bundle) || !isRoom && Self.hasWorked { playingSince[bundle] = nil } else { check(bundle, existing) }
                continue
            }
            let tap = MacTap.of(bundle, pid: pid)
            // Nothing of the application may have played yet; it is tried again next time.
            if tap.hand(to: who, { [weak self] block, rate in self?.sound(bundle, block, rate) }) {
                taps[bundle] = tap
                lock.lock(); heard[bundle] = Date(); lock.unlock()
            } else {
                failed(bundle, tap)
            }
        }
        return nextLook.map { max(0, $0.timeIntervalSinceNow) }
    }

    /// A tap that could not be made, or made again, for a device: it is let go of, so that the sound goes there the old
    /// way (`MacAudio`), and not tried again for half a minute where something of the application's does play -- making
    /// one is itself a change that a look follows (`AudioEvents`). The room tries at its next look, as it always has.
    /// Says whether it was let go of.
    @available(macOS 14.2, *)
    @discardableResult
    private func failed(_ bundle: String, _ tap: MacTap) -> Bool {
        guard !isRoom else { return false }
        if taps[bundle] != nil { drop(bundle) }
        guard tap.isEverything || !tap.processObjects().isEmpty else { return true }
        restUntil[bundle] = Date().addingTimeInterval(30)
        lookBy(Date().addingTimeInterval(30.5))
        if told.insert(bundle).inserted { onProblem?("The sound of \(bundle) could not be taken from the Mac's speakers: \(tap.lastError)") }
        return true
    }

    /// When the next look is needed by itself, if sooner than any other.
    private var nextLook: Date?
    private func lookBy(_ when: Date) {
        if nextLook.map({ when < $0 }) ?? true { nextLook = when }
    }

    @available(macOS 14.2, *)
    private func check(_ bundle: String, _ tap: MacTap) {
        let now = Date()
        lock.lock()
        let last = heard[bundle] ?? now
        lock.unlock()
        guard tap.isPlaying() else { playingSince[bundle] = nil; return }
        let since = playingSince[bundle] ?? now
        playingSince[bundle] = since
        // Looked at again when ten seconds of playing with nothing heard would be up.
        lookBy(max(since, last).addingTimeInterval(10.5))
        if now.timeIntervalSince(since) > 10, now.timeIntervalSince(last) > 10 {
            // Playing, and nothing has come through the tap: let go of it, so that if it is the permission the application
            // is not left silent, and try again in a minute.
            drop(bundle)
            restUntil[bundle] = now.addingTimeInterval(60)
            lookBy(now.addingTimeInterval(60.5))
            if told.insert(bundle).inserted {
                onProblem?("No sound came through for \(bundle), so it is left on the Mac's speakers. If it should have, allow Spatiand in System Settings \u{2192} Privacy & Security \u{2192} Screen & System Audio Recording \u{2192} System Audio Recording Only.")
            }
        }
    }

    /// What a tap has taken, handed on: at 48 kHz, in 16 bits, and nothing of silence.
    func sound(_ bundle: String, _ block: [Float], _ rate: Double) {
        guard block.contains(where: { abs($0) > 1e-5 }) else { return }
        Self.workedLock.lock(); Self.worked = true; Self.workedLock.unlock()
        lock.lock(); heard[bundle] = Date(); lock.unlock()
        let stereo = rate > 0 && abs(rate - 48_000) > 1 ? resampled(bundle, block, from: rate) : block
        var pcm = [Int16](repeating: 0, count: stereo.count)
        for i in 0..<stereo.count { pcm[i] = Int16(max(-1, min(1, stereo[i])) * 32767) }
        hand(bundle, pcm)
    }

    /// Where each application's sound has got to between two of its samples, and the last of
    /// the block before: so that one block runs on into the next with nothing lost or said
    /// twice. (Each block made the right length by itself was a fraction of a sample short,
    /// every block, and a click where two met.)
    private var carried: [String: (phase: Double, last: (Float, Float))] = [:]

    /// Interleaved stereo to 48 kHz by straight lines between samples: a Mac whose output runs at 44.1 kHz.
    private func resampled(_ bundle: String, _ block: [Float], from rate: Double) -> [Float] {
        let frames = block.count / 2
        guard frames > 0 else { return block }
        let step = rate / 48_000
        lock.lock()
        let before = carried[bundle]
        lock.unlock()
        var (position, last) = before ?? (0, (block[0], block[1]))
        var out: [Float] = []
        out.reserveCapacity(Int(Double(frames) / step) * 2 + 4)
        // From just before this block's first sample to its last.
        while position <= Double(frames - 1) {
            let a = Int(position.rounded(.down))
            let t = Float(position - Double(a))
            let (l0, r0) = a < 0 ? last : (block[a * 2], block[a * 2 + 1])
            let b = min(frames - 1, a + 1)
            out.append(l0 * (1 - t) + block[b * 2] * t)
            out.append(r0 * (1 - t) + block[b * 2 + 1] * t)
            position += step
        }
        lock.lock()
        carried[bundle] = (position - Double(frames), (block[(frames - 1) * 2], block[(frames - 1) * 2 + 1]))
        lock.unlock()
        return out
    }

    private func drop(_ bundle: String) {
        if #available(macOS 14.2, *) { (taps[bundle] as? MacTap)?.letGo(by: who) }
        taps[bundle] = nil
        ended(bundle)
        lock.lock(); heard[bundle] = nil; lock.unlock()
        playingSince[bundle] = nil
    }

    /// Every application's sound back on the Mac's own speakers.
    func stopAll() {
        for bundle in Array(taps.keys) { drop(bundle) }
    }
}
