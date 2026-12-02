//! Test builds only (a dev-dependency of every workspace crate): it asks for
//! the features the whole workspace turns on, so `cargo test -p <crate>`,
//! `make quick` and `make check` build each dependency once, not once per
//! feature set. Its Cargo.toml is generated: `scripts/workspace-hack.py`.
