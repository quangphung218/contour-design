//! File access in the folders an agent can write (the user's skills,
//! plugins, design systems, memory under `<data>`): read without following
//! a link or waiting on a FIFO, write through a new file of a random name.
//! Shared by `od-content` and `od-store`.

pub mod at;
pub mod nofollow;
pub mod trash;
pub mod user_store;

/// A root as an agent leaves it at its worst, for tests (here, and in
/// another crate with the feature `test-support`).
#[cfg(all(unix, any(test, feature = "test-support")))]
pub mod hostile;
