//! PipeWire's graph, as far as it is asked about here: what plays and what records, whose it is, and what it
//! is joined to.

use std::collections::BTreeMap;

/// What something in the graph says of itself.
pub type Properties = BTreeMap<String, String>;

/// A device, a stream, or anything else that sound goes through.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    pub properties: Properties,
    /// Whether sound goes through it now. Told of streams alone, as is the next.
    pub running: bool,
    /// Whether it is muted in the system's mixer: only where [`crate::Options::mutes`] asks for it.
    pub muted: bool,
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

    fn number<N: std::str::FromStr>(&self, key: &str) -> Option<N> {
        self.properties.get(key)?.parse().ok()
    }

    /// A stream of an application's, playing or recording.
    pub fn is_stream(&self) -> bool {
        is_stream(self.class())
    }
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
        node.number("application.process.id").or_else(|| self.clients.get(&node.client()?)?.get("application.process.id")?.parse().ok())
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
        let is = |node: &Node| node.name() == name && matches!(node.class(), "Audio/Sink" | "Audio/Source");
        self.nodes.iter().find(|(_, node)| is(node)).map(|(id, node)| (*id, node))
    }
}

impl Node {
    /// The connection it came over.
    pub(crate) fn client(&self) -> Option<u32> {
        self.number("client.id")
    }
}
