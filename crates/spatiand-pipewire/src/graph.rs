//! PipeWire's graph, as far as it is asked about here: what plays and what records, whose it is, and what it
//! is joined to.

use std::collections::BTreeMap;

/// What something in the graph says of itself.
pub type Properties = BTreeMap<String, String>;

/// A device, a stream, or anything else that sound goes through.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    pub properties: Properties,
    /// Whether sound goes through it now. Told of streams, and of devices where [`crate::Options::devices`] asks.
    pub running: bool,
    /// Whether it is muted in the system's mixer: only where [`crate::Options::mutes`] or, for a device,
    /// [`crate::Options::devices`] asks for it.
    pub muted: bool,
    /// How loud a device is, as a mixer shows it: 1 is as loud as what is played. Only where
    /// [`crate::Options::devices`] asks for it, and none where the device does not say.
    pub volume: Option<f32>,
    /// How many channels a device has, as told with that.
    pub channels: usize,
}

impl Node {
    /// What the graph calls it.
    pub fn name(&self) -> &str {
        self.says("node.name")
    }

    /// What it is: `Audio/Sink`, `Audio/Source`, `Stream/Output/Audio`, `Stream/Input/Audio`.
    pub fn class(&self) -> &str {
        self.says("media.class")
    }

    /// The number the session manager knows it by, and by which a stream is sent to it. Never used twice, as
    /// its id is.
    pub fn serial(&self) -> Option<u64> {
        self.number("object.serial")
    }

    /// What it says under this key; nothing where it says nothing.
    pub fn says(&self, key: &str) -> &str {
        self.properties.get(key).map_or("", String::as_str)
    }

    pub(crate) fn number<N: std::str::FromStr>(&self, key: &str) -> Option<N> {
        self.properties.get(key)?.parse().ok()
    }

    /// An output or an input.
    pub fn is_device(&self) -> bool {
        is_device(self.class())
    }

    /// A stream of an application's, playing or recording.
    pub fn is_stream(&self) -> bool {
        is_stream(self.class())
    }

    /// Whether this is a stream that records what outputs play, and not an input: a recording of the screen's has the
    /// sound beside it so, and a mixer its meters. It is one that says so, of itself or by PipeWire's PulseAudio.
    pub fn listens_to_outputs(&self) -> bool {
        self.class() == "Stream/Input/Audio" && ["stream.capture.sink", "stream.monitor"].iter().any(|key| matches!(self.says(key), "true" | "1"))
    }
}

/// Whether applications can play into this, or record from it.
pub(crate) fn is_device(class: &str) -> bool {
    matches!(class, "Audio/Sink" | "Audio/Source" | "Audio/Source/Virtual")
}

pub(crate) fn is_stream(class: &str) -> bool {
    class == "Stream/Output/Audio" || class == "Stream/Input/Audio"
}

/// All of it, by the ids that things have while they are there.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Graph {
    /// Which PipeWire's it is: a number each makes up as it starts.
    pub cookie: u32,
    pub nodes: BTreeMap<u32, Node>,
    /// What each link joins: the node it comes out of, and the one it goes into.
    pub links: BTreeMap<u32, (u32, u32)>,
    /// The programs whose streams do not say themselves which process they are of.
    pub clients: BTreeMap<u32, Properties>,
    /// The output and the input that the session manager gives whoever asks for none, by their names; empty where there
    /// is none.
    pub default_output: String,
    pub default_input: String,
}

impl Graph {
    /// Which process a stream is of.
    ///
    /// **A program that talks to PipeWire itself says which process it is on its connection only.** Its
    /// streams name the connection and nothing more, where one that speaks PulseAudio has the process on
    /// both. OpenAL Soft is such a one: SpatiWorld opened its sound again when another output became this
    /// computer's default, and played there from then on, since a stream without a process was nobody's
    /// (2026-12-22).
    pub fn process_of(&self, node: &Node) -> Option<i32> {
        self.says_of(node, "application.process.id")?.parse().ok()
    }

    /// The program that a stream is of: the name of its file.
    pub fn program_of<'a>(&'a self, node: &'a Node) -> Option<&'a str> {
        self.says_of(node, "application.process.binary")
    }

    /// What a stream says of whose it is, or else its connection.
    fn says_of<'a>(&'a self, node: &'a Node, key: &str) -> Option<&'a str> {
        node.properties.get(key).or_else(|| self.clients.get(&node.client()?)?.get(key)).map(String::as_str)
    }

    /// Whether these two are joined, either way round.
    pub fn joined(&self, one: u32, other: u32) -> bool {
        self.links.values().any(|link| *link == (one, other) || *link == (other, one))
    }

    /// Whether anything is joined to this.
    pub fn joined_to_any(&self, node: u32) -> bool {
        self.links.values().any(|(from, to)| *from == node || *to == node)
    }

    /// The device of this name, and its id.
    pub fn device(&self, name: &str) -> Option<(u32, &Node)> {
        let is = |node: &Node| node.name() == name && is_device(node.class());
        self.nodes.iter().find(|(_, node)| is(node)).map(|(id, node)| (*id, node))
    }
}

impl Node {
    /// The connection it came over.
    pub(crate) fn client(&self) -> Option<u32> {
        self.number("client.id")
    }
}
