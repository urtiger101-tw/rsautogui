//! CLI commands and MCP tool session behind `autogui-control`.
//! The PyAutoGUI-compatible library API lives in the `autogui` crate.
#![warn(clippy::unwrap_used, clippy::expect_used)]
pub(crate) mod action_log;
pub mod cli;
pub(crate) mod commands;
pub(crate) mod cover;
pub(crate) mod desktop;
#[cfg(feature = "agent")]
pub(crate) mod marker;
#[cfg(feature = "agent")]
pub mod mcp;
#[cfg(feature = "agent")]
pub(crate) mod overlay;
pub(crate) mod user_config;
pub(crate) mod vision;
#[cfg(feature = "agent")]
pub(crate) mod window_pick;
