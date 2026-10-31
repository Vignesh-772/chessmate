//! ChessMate server library.
//!
//! `main.rs` is a thin binary over this; everything testable lives here so
//! integration tests can reach it.

pub mod accounts;
pub mod api;
pub mod auth;
pub mod carrom;
pub mod config;
pub mod config_source;
pub mod game;
pub mod google_auth;
pub mod platform;
pub mod rating;
pub mod store;
pub mod voice;
pub mod ws;
