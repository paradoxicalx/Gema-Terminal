//! Headless AI Terminal Assistant for Gema Terminal:
//! fail-closed command risk classifier, bounded Autopilot loop, `0600` audit logger,
//! BYOK multi-provider client, and local Hermes Agent inspector.

pub mod agent;
pub mod audit;
pub mod classifier;
pub mod client;
pub mod hermes;
pub mod tools;
mod windows_classifier;
