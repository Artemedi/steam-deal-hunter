//! Steam Deal Hunter — 100% Safe Rust backend crate.
//!
//! Enforces `#![forbid(unsafe_code)]` across every module.

#![forbid(unsafe_code)]

pub mod api;
pub mod api_ext;
pub mod api_stores_wishlist;
pub mod bench_parity;
pub mod cli;
pub mod collectors;
pub mod db;
pub mod fx;
pub mod logging;
pub mod matchers;
pub mod models;
pub mod security;
pub mod service;
pub mod static_assets;
pub mod steam_client;
pub mod updater;
