//! The JumaBek cockpit. `app` and `view` know how to react to keys and how to
//! draw; they do not know about the agent. The program that embeds this crate
//! turns what the agent does into [`app::Event`]s and carries out the
//! [`app::Effect`]s that come back, so the whole screen can be driven in a test
//! with no terminal. `term` is the thin layer that does touch the terminal.

pub mod app;
pub mod commands;
pub mod term;
pub mod theme;
pub mod view;
