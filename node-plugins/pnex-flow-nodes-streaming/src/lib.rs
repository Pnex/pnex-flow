//! Kafka and NATS nodes. Node-RED has no such core nodes: their contract is
//! `docs/architecture/streaming.md` (D33).

mod common;
#[cfg(feature = "kafka")]
mod kafka;
#[cfg(feature = "nats")]
mod nats;
