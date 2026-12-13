//! Lets an agent inspect the receivers that are open in the app.
//!
//! Owner: the agent slice.
//!
//! ```text
//! agent  <- MCP on stdio ->  `ubloxide mcp`  <- one JSON line ->  the app
//!                                              on 127.0.0.1      link thread
//!                                                                  -> tools
//!                                                                  -> Roster
//! ```
//!
//! This crate has the two parts on the right. The command `ubloxide mcp`,
//! which speaks MCP to the agent, is the next step and is not in the app
//! yet.
//!
//! - [`tools`] holds the tools: their names, the descriptions the agent
//!   reads, and the code that makes each result from the newest
//!   [`Snapshot`](gnss_link::Snapshot) of a receiver.
//! - [`link`] carries a tool call from another process to the app. The app
//!   starts one thread that listens on this computer only.
//!
//! A tool call reads the copy of the state that the UI reads. The receiver
//! threads and the UI thread do no work for it. This crate has no UI code,
//! so the tests call each tool through the real link without a window.

pub mod link;
pub mod tools;

mod context;

pub use context::Context;
