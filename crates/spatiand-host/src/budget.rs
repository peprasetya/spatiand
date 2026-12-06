//! How the bandwidth ceiling is shared out between the windows being sent: the same on every
//! host, so it is kept with the wire. See `spatiand_stream::budget`.

pub use spatiand_stream::budget::*;
