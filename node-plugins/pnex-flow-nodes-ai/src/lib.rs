//! AI nodes: a language model, an agent with tools, an MCP client and embeddings. Node-RED has no such
//! core nodes: their contract is `docs/architecture/ai.md` (D45).

mod agent;
mod chat;
mod common;
mod embedding;
mod http;
mod mcp;
mod memory;
mod model;
mod protocol;
mod tool;
