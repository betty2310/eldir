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
//! - [`tools`] holds the tools: their names, the descriptions the agent
//!   reads, and the code that makes each result from the newest
//!   [`Snapshot`](gnss_link::Snapshot) of a receiver.
//! - [`actions`] is what an agent can make the app do, and the door
//!   through which the app gets it.
//! - [`link`] carries a tool call from another process to the app. The app
//!   starts one thread that listens on this computer only.
//! - [`presence`] is who the agents are that stay connected, so that the
//!   app can show them.
//! - [`stdio`] speaks MCP to the agent, for the command `ubloxide mcp`.
//! - [`agent_file`] is how the command finds the app: the app writes its
//!   port and its token to a file that only the user can read.
//!
//! A tool call reads the copy of the state that the UI reads. The receiver
//! threads and the UI thread do no work for it. This crate has no UI code,
//! so the tests call each tool through the real link without a window.

pub mod actions;
pub mod agent_file;
pub mod link;
pub mod presence;
pub mod stdio;
pub mod tools;

mod context;

pub use context::Context;
