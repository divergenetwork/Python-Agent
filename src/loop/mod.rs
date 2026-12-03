//! The agentic loop: the script, plus the tools the proxy serves.

mod decision;
mod error;
mod item;
mod r#loop;

pub use decision::decide;
pub use error::*;
pub use item::*;
pub use r#loop::r#loop;
