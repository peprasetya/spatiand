//  ReplugRule.swift — what is done when, for glasses that are plugged in and get no display.
//
//  macOS 27.2.1 keeps a display plugged in beside Spatiand's virtual screen out of use, as a "TV", and
//  asks nobody anything (docs/mac.md, "Glasses plugged in while Spatiand runs"). What brings them on is
//  another plugging in, and that the glasses can do by themselves: going from one eye to two or back,
//  their display goes and comes back. `GlassesScreen` waits for the display, asks this
//  rule as something changes, and does what it says. From what is known and nothing else:
//  `--selftest-local` holds it to its cases.

import Foundation

enum ReplugRule {
    /// What has been done since the glasses were plugged in: each once.
    enum Taken: Equatable {
        case nothing
        /// They were asked to come back in two eyes.
        case twoEyes
        /// That brought no display: the virtual screen is let go of.
        case letGo
        /// And they were asked to come back once more, with no virtual screen there.
        case again
        /// Nor did that: the virtual screen is made again.
        case broughtBack
    }

    /// What is known.
    struct Now: Equatable {
        /// The glasses are open over their USB: they can be asked something.
        var held = true
        /// macOS is asking what to show on a display (`DisplayPrompt`), which is another matter.
        var question = false
        /// The Mac's screens are asleep: no display is there then, and that is no fault.
        var asleep = false
        /// A device uses this Mac, and nobody plugged the glasses in since its screens last slept: they are
        /// left dark, and the device's screens as they are.
        var left = false
        /// Their display has been there since they were plugged in, and went: by a change of mode it is
        /// back in some three seconds.
        var came = false
        /// Spatiand's virtual screen is there, and no device is being shown it.
        var virtual = true
        /// macOS lists the virtual screen that was let go of still.
        var leaving = false
        var taken = Taken.nothing
        /// Seconds since the last thing done, or since their display could first have come.
        var waited: TimeInterval = 0
        /// Seconds their display has been missing with the Mac's screens awake.
        var missing: TimeInterval = 0
        /// What has been said aloud of their having no display, if anything.
        var said: Words?
    }

    enum Words: Equatable {
        /// macOS is asking what to show on them.
        case question
        /// macOS keeps their display back, whatever they do.
        case keptBack
        /// Nothing could be asked of them.
        case replug
        /// They are `left` dark, as they are meant to be: a device uses this Mac.
        case usedElsewhere
    }

    enum Step: Equatable {
        /// Nothing now. Looked at again as something changes, or in so many seconds.
        case look(TimeInterval?)
        case twoEyes, letGo, again, bringBack
        case say(Words)
    }

    /// Their display comes within a second or two where macOS has nothing against it.
    static let startsIn: TimeInterval = 5
    /// The longest that a change of mode takes until macOS has the display: their answer, three seconds
    /// away, and three more where they had to go to one eye first.
    static let comesIn: TimeInterval = 12
    /// The virtual screen's going.
    static let leavesIn: TimeInterval = 5
    /// Not said before.
    static let saidIn: TimeInterval = 30

    static func next(_ now: Now) -> Step {
        // **Begun, the second step is gone through with**, asleep or not: the Mac has no screen meanwhile.
        if now.taken == .letGo { return !now.leaving || now.waited >= leavesIn ? .again : .look(leavesIn - now.waited) }
        if now.taken == .again { return now.waited >= comesIn ? .bringBack : .look(comesIn - now.waited) }
        guard !now.asleep else { return .look(nil) }
        if now.held, !now.question, !now.left {
            if now.taken == .nothing {
                let due = now.came ? comesIn : startsIn
                return now.waited >= due ? .twoEyes : .look(due - now.waited)
            }
            if now.taken == .twoEyes {
                if now.waited < comesIn { return .look(comesIn - now.waited) }
                if now.virtual { return .letGo }
            }
        }
        // Nothing is left to be done, or nothing can be: said, once. (That a device uses this Mac is no longer
        // so once it has gone, and says nothing of what is wrong with them: what helps is said after it.)
        if let said = now.said, said != .usedElsewhere || now.left { return .look(nil) }
        guard now.missing >= saidIn else { return .look(saidIn - now.missing) }
        // Nothing is wrong with these: plugging them in again is no advice for them.
        if now.left { return .say(.usedElsewhere) }
        if now.question { return .say(.question) }
        return .say(now.taken == .nothing ? .replug : .keptBack)
    }
}
