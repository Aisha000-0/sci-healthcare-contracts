#![no_std]

//! # SCI Healthcare — shared upgrade event
//!
//! Split from `sci-common` so only upgradable contracts (`registry`,
//! `voucher`, `receipt`) link it. An event's interface spec is a static in a
//! custom wasm section: the linker keeps it for every crate a contract
//! touches, whether or not the event is ever emitted, so dead-code
//! elimination does not remove it from a contract that has no `upgrade`.
//!
//! A separate crate rather than a cargo feature: the release builds every
//! contract in one cargo invocation, which unifies features, so a feature
//! one contract enables would be linked into all of them.

use soroban_sdk::{contractevent, BytesN};

/// Emitted when a contract's WASM executable is upgraded in place.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Upgraded {
    pub new_wasm_hash: BytesN<32>,
}
