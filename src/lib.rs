// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Reads, checks and writes a snapshot: the file of every unspent coin of Bitcoin after a given
//! block, that a node writes with `dumptxoutset`.
//!
//! - [`verify_snapshot`] says whether a file is the set its [`SnapshotAnchor`] names. The anchors
//!   that nodes accept are in [`pinned_anchors`].
//! - [`SnapshotReader`] gives the coins one by one, to load them where you like.
//! - [`SnapshotWriter`] writes a file that nodes load.
//! - [`check_store`] reads the coins back from the store you put them in, and says whether they are
//!   still those of the snapshot.
//! - [`SetHasher`] hashes a set of your own, to compare it with a node's.
//!
//! The file may come from anyone: what is wrong is refused with its place in the file, and the
//! memory used does not depend on its size. A snapshot that is not checked proves nothing: check it
//! first.

#![warn(missing_debug_implementations)]

mod anchor;
mod content;
mod metadata;
mod parts;
mod reader;
mod script_form;
mod set_hash;
mod snapshot_coin;
mod snapshot_file;
mod stored_set;
#[cfg(test)]
mod test_folders;
mod verify;
mod writer;

pub use anchor::{SnapshotAnchor, pinned_anchor, pinned_anchors};
pub use bitcoin2050_consensus::Network;
pub use bitcoin2050_primitives::BlockHash;
pub use bitcoin2050_utxo_store::{Coin, OutPoint, SetInParts};
pub use content::{ContentChecker, ContentError, MAX_OUTPUTS_PER_TRANSACTION};
pub use metadata::{MetadataError, SnapshotMetadata};
pub use reader::{ReadError, ReadProgress, SnapshotReader};
pub use set_hash::{
    HashHexError, SetHashError, SetHasher, SetPart, UtxoSetHash, parse_display_hex,
};
pub use snapshot_coin::{SnapshotCoin, compare_in_database_order};
pub use snapshot_file::{SnapshotFile, SnapshotFileError};
pub use stored_set::{StoredSet, StoredSetError, check_store, hash_of_store, hash_of_walk};
pub use verify::{VerifiedSnapshot, VerifyError, verify_snapshot};
pub use writer::{ExportError, SnapshotWriter, write_sorted_snapshot};

/// Compiles the examples of the README with the doctests, so that they never go stale.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExample;
