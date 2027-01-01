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

import AppKit
import AudioToolbox
import CSpatiand

final class MacSound {
    private var taps: [String: AnyObject] = [:]
    private var heard: [String: Date] = [:]
    private var playingSince: [String: Date] = [:]
    /// Applications let go of for want of sound, and until when; and which have been told of.
    private var restUntil: [String: Date] = [:]
    private var told: Set<String> = []
    /// Taps that could not be made again, and when each is tried next.
    private var failed: [String: (next: Date, wait: TimeInterval)] = [:]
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
            if let tap = object as? MacTap, sp_app_sound_kept(bundle), tap.isPlaying() { wanted[bundle] = tap.appPID }
        }
        // **A screen on show has the sound of everything on it**: all this Mac plays, but for
        // the applications that have windows of their own in the room, whose sound is at
        // those. Made again whenever which applications those are changes.
        let apart = wanted.values.sorted()
        if screen {
            if let existing = taps[MacScreens.bundle] as? MacTap {
                if apart != screenApart { existing.stop(); taps[MacScreens.bundle] = nil } else if existing.needsRefresh() { remake(existing) }
            }
            if taps[MacScreens.bundle] == nil {
                let tap = MacTap(everythingBut: apart)
                tap.onSound = { [weak self] block, rate in self?.sound(MacScreens.bundle, block, rate) }
                if tap.start() { taps[MacScreens.bundle] = tap; screenApart = apart; print("sound: a screen is on show, and has the sound of everything but \(wanted.keys.sorted())") }
            }
        } else if taps[MacScreens.bundle] != nil {
            drop(MacScreens.bundle)
        }
        for bundle in Array(taps.keys) where wanted[bundle] == nil && bundle != MacScreens.bundle { drop(bundle) }
        for (bundle, pid) in wanted {
            if let until = restUntil[bundle], until > Date() { lookBy(until); continue }
            if let existing = taps[bundle] as? MacTap {
                // More of its processes are playing than when the tap was made: made again with them in it.
                if existing.needsRefresh() { remake(existing) }
                // One muted or turned down in the room has been heard through its tap, so there is no permission to
                // doubt; let go of in a quiet moment, it would be on the speakers with its next sound. Nor is there
                // any of one that could not be made again: that nothing comes through it is no wonder.
                if sp_app_sound_kept(bundle) || !existing.running { playingSince[bundle] = nil } else { check(bundle, existing) }
                continue
            }
            let tap = MacTap(bundle: bundle, pid: pid)
            tap.onSound = { [weak self] block, rate in self?.sound(bundle, block, rate) }
            // Nothing of the application may have played yet; it is tried again next time.
            if tap.start() {
                taps[bundle] = tap
                lock.lock(); heard[bundle] = Date(); lock.unlock()
            }
        }
        return nextLook.map { max(0, $0.timeIntervalSinceNow) }
    }

    /// When the next look is needed by itself, if sooner than any other.
    private var nextLook: Date?
    private func lookBy(_ when: Date) {
        if nextLook.map({ when < $0 }) ?? true { nextLook = when }
    }

    /// A tap made again. **Where that fails -- the output it is to be read through has only just come, say --
    /// its application is on the speakers** until it is made, so it is tried again: after a second, then after
    /// twice as long each time, a minute at most, and not sooner for the changes that trying itself makes.
    @available(macOS 14.2, *)
    private func remake(_ tap: MacTap) {
        let now = Date(), before = failed[tap.bundle]
        if let before, before.next > now { lookBy(before.next); return }
        if tap.start() { failed[tap.bundle] = nil; return }
        let wait = before.map { min(60, $0.wait * 2) } ?? 1
        if before == nil { print("sound: \(tap.bundle) is on the speakers for now: \(tap.lastError)") }
        failed[tap.bundle] = (now.addingTimeInterval(wait), wait)
        lookBy(now.addingTimeInterval(wait))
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

    private func sound(_ bundle: String, _ block: [Float], _ rate: Double) {
        guard block.contains(where: { abs($0) > 1e-5 }) else { return }
        lock.lock(); heard[bundle] = Date(); lock.unlock()
        let stereo = rate > 0 && abs(rate - 48_000) > 1 ? resampled(bundle, block, from: rate) : block
        var pcm = [Int16](repeating: 0, count: stereo.count)
        for i in 0..<stereo.count { pcm[i] = Int16(max(-1, min(1, stereo[i])) * 32767) }
        sp_app_sound(bundle, pcm, UInt32(pcm.count / 2), 2)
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
        if #available(macOS 14.2, *) { (taps[bundle] as? MacTap)?.stop() }
        taps[bundle] = nil
        sp_app_sound_ended(bundle)
        lock.lock(); heard[bundle] = nil; lock.unlock()
        playingSince[bundle] = nil
        failed[bundle] = nil
    }

    /// Every application's sound back on the Mac's own speakers.
    func stopAll() {
        for bundle in Array(taps.keys) { drop(bundle) }
    }
}
