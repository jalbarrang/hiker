//! Committed shim so `cargo test` discovers the gitignored generated tests.
//! Run `hiker gen .hiker/checkout.tent --target rust --module checkout
//! -o .hiker-cache/rust/checkout.rs` BEFORE `cargo test`.
include!("../../../.hiker-cache/rust/checkout.rs");
