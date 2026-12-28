//! Whether another application is recording from the microphone, not muted.
//!
//! The owner, 2026-12-19: "Is spatiand/spatipal, can detect if one app using mic? ... It only
//! hear, even call pal name, when no app actively (not muted) using mic." In a call, what is
//! said is for the people in it, and the pal's name said there is not for the pal.
//!
//! On Linux an application records through a PipeWire stream (`Stream/Input/Audio`), whether it
//! speaks PipeWire or PulseAudio. The registry says when one comes and goes, each node says
//! when it runs (a stream paused by its application is not running) and its properties say
//! when it is muted in the system's mixer. All of it is told as it happens (`spatiand-pipewire`):
//! nothing is polled.
//!
//! **Not seen from here**: a mute inside the application that leaves its stream running and
//! records silence (a meeting's own mute button, in most of them). To the system that is an
//! application still recording.
//!
//! Left out: the room's own streams (dictation, the assistant's ears, a remote host's
//! microphone, a recording), streams that only measure a level (a mixer's meters), a filter's own
//! (whoever records through it is seen for themselves), and streams that record what is played
//! rather than the microphone (a screen recording's sound). Of its own, the room counts dictation's
//! and a host's itself, as it knows them (`assist::MicTaken`), the same on every platform.

use spatiand_pipewire::{Client, Node, Options};

/// Whether this is a recording stream of someone else's, from the microphone; and its name to say.
fn theirs(node: &Node) -> Option<String> {
    if node.class() != "Stream/Input/Audio" {
        return None;
    }
    let ours = ["node.name", "media.name", "node.description", "application.name"].iter().any(|k| node.says(k).to_lowercase().starts_with("spatiand"));
    let meter = node.says("stream.monitor") == "true" || node.says("media.name") == "Peak detect";
    let played = node.says("stream.capture.sink") == "true";
    // One end of a filter, which a microphone made of another has -- its noise taken out, its echo, the
    // sound server's own copy of a device --: it records for whoever records from that, the room's
    // assistant with them. Counted, the assistant listening was itself what kept it from hearing.
    let filter = !node.says("node.link-group").is_empty();
    if ours || meter || played || filter {
        return None;
    }
    let name = ["application.name", "node.description", "node.name"].iter().map(|k| node.says(k)).find(|says| !says.is_empty());
    Some(name.unwrap_or("an application").to_string())
}

/// Watch for other applications recording: `changed` is told, on a thread of its own, the name of
/// one that records unmuted, or None when none does, each time that changes -- and once at the
/// start. Goes on for as long as the process does; while PipeWire is not there `changed` is not
/// called.
///
/// **PipeWire started again** -- its service restarted, an update -- breaks the connection, and it
/// is made again as soon as PipeWire is back: the assistant went on hearing a call begun after it,
/// unwarned (the review of 2026-12-22). What was last said is kept: PipeWire back is no news by
/// itself.
pub fn watch(changed: impl Fn(Option<String>) + Send + 'static) {
    let mut last = None;
    let watching = Client::watching(Options { mutes: true, ..Options::default() }, move |graph, _| {
        let Some(graph) = graph else { return };
        let now = graph.nodes.values().filter(|node| node.running && !node.muted).filter_map(theirs).min();
        if last.as_ref() != Some(&now) {
            last = Some(now.clone());
            changed(now);
        }
    });
    match watching {
        // For good.
        Ok(client) => std::mem::forget(client),
        Err(why) => log::warn!("microphone use: not watched ({why})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(says: &[(&str, &str)]) -> Node {
        let properties = says.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect();
        Node { properties, ..Node::default() }
    }

    /// A microphone made of another -- its noise taken out, its echo, a copy of it -- records that other
    /// one for whoever records from it, the room's own assistant too.
    #[test]
    fn a_microphone_made_of_another_is_no_application() {
        use spatiand_pipewire::made_up::{PipeWire, LONG};
        let Some(made) = PipeWire::made_up() else { return };
        let started = made.run("pw-loopback").args(["-n", "quiet", "-C", "none", "--playback-props", "media.class=Audio/Source node.name=quiet_mic"]).spawn();
        let Ok(mut filter) = started else {
            return eprintln!("left out: there is no pw-loopback");
        };
        let (say, told) = std::sync::mpsc::channel();
        let watching = Client::watching(made.options(), move |graph, _| {
            let graph = graph.into_iter().flat_map(|graph| graph.nodes.values());
            graph.filter(|node| node.class() == "Stream/Input/Audio").for_each(|node| drop(say.send(node.clone())));
        });
        let records = told.recv_timeout(LONG);
        drop(watching);
        let _ = filter.kill();
        let _ = filter.wait();
        let records = records.expect("its recording end is in the graph");
        assert_eq!(theirs(&records), None, "{:?}", records.properties);
    }

    #[test]
    fn a_recording_is_somebodys_unless_it_is_the_rooms_a_meter_or_of_what_is_played() {
        let records = ("media.class", "Stream/Input/Audio");
        assert_eq!(theirs(&stream(&[records, ("application.name", "A meeting"), ("node.name", "RecordStream")])), Some("A meeting".into()));
        assert_eq!(theirs(&stream(&[records, ("application.name", ""), ("node.name", "arecord")])), Some("arecord".into()));
        for left_out in [("media.name", "Spatiand dictation"), ("stream.monitor", "true"), ("media.name", "Peak detect"), ("stream.capture.sink", "true")] {
            assert_eq!(theirs(&stream(&[records, ("application.name", "Somebody"), left_out])), None, "{left_out:?}");
        }
        assert_eq!(theirs(&stream(&[("media.class", "Stream/Output/Audio"), ("application.name", "A song")])), None);
    }
}
