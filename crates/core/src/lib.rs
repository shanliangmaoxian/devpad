//! DevPad 核心逻辑：不依赖任何 GUI 框架，方便单测和将来复用（CLI / TUI）。

pub mod error;
pub mod localfs;
pub mod markdown;
pub mod notes;
pub mod pathkey;
pub mod sftp;
pub mod ssh_secrets;
pub mod ssh_store;
pub mod terminal;
pub mod textcodec;
pub mod todo;
pub mod transfer;
pub mod workspace;

pub use error::{Error, Result};
