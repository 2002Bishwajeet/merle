//! The other files' tests of the tools again, over HTTP: their clients connect as `common` has them here.
#![allow(clippy::duplicate_mod)] // guard: each of these files is also a test binary of its own and brings `common`

#[path = "attachments.rs"]
mod attachments;
#[path = "changes.rs"]
mod changes;
#[path = "formats.rs"]
mod formats;
#[path = "read_attachment.rs"]
mod read_attachment;
#[path = "server.rs"]
mod server;
