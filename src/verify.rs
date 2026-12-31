// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Checks a whole snapshot against its anchor.

use std::fmt;
use std::io::Read;

use bitcoin2050_consensus::Network;
use bitcoin2050_primitives::BlockHash;

use crate::anchor::SnapshotAnchor;
use crate::content::{ContentChecker, ContentError};
use crate::metadata::SnapshotMetadata;
use crate::reader::{ReadError, ReadProgress, SnapshotReader};
use crate::set_hash::{SetHashError, SetHasher, UtxoSetHash};
use crate::snapshot_coin::SnapshotCoin;

/// Why a snapshot is not the one its anchor names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    /// The file cannot be decoded.
    Read(ReadError),
    /// A coin cannot belong to the set.
    Content(ContentError),
    /// The coins cannot be hashed.
    Hash(SetHashError),
    /// The snapshot was written on another network.
    NetworkMismatch {
        /// The anchor's network.
        expected: Network,
        /// The snapshot's.
        found: Network,
    },
    /// The snapshot is of another block than the anchor's.
    BaseBlockMismatch {
        /// The anchor's base block.
        expected: BlockHash,
        /// The snapshot's.
        found: BlockHash,
    },
    /// The coins are not those of the set: one is wrong, missing or added.
    HashMismatch {
        /// The anchor's hash.
        expected: UtxoSetHash,
        /// The hash of the coins read.
        computed: UtxoSetHash,
    },
}

impl fmt::Display for VerifyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VerifyError::Read(read_error) => write!(formatter, "{read_error}"),
            VerifyError::Content(content_error) => write!(formatter, "{content_error}"),
            VerifyError::Hash(hash_error) => write!(formatter, "{hash_error}"),
            VerifyError::NetworkMismatch { expected, found } => write!(
                formatter,
                "snapshot written on {found:?}, the anchor is on {expected:?}"
            ),
            VerifyError::BaseBlockMismatch { expected, found } => write!(
                formatter,
                "snapshot based on block {found}, the anchor pins block {expected}"
            ),
            VerifyError::HashMismatch { expected, computed } => write!(
                formatter,
                "snapshot content hash {computed}, the anchor pins {expected}"
            ),
        }
    }
}

impl std::error::Error for VerifyError {}

impl From<ReadError> for VerifyError {
    fn from(read_error: ReadError) -> VerifyError {
        VerifyError::Read(read_error)
    }
}

impl From<ContentError> for VerifyError {
    fn from(content_error: ContentError) -> VerifyError {
        VerifyError::Content(content_error)
    }
}

impl From<SetHashError> for VerifyError {
    fn from(hash_error: SetHashError) -> VerifyError {
        VerifyError::Hash(hash_error)
    }
}

/// What a snapshot held, given only once every coin was checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedSnapshot {
    metadata: SnapshotMetadata,
    hash_serialized: UtxoSetHash,
}

impl VerifiedSnapshot {
    /// The metadata of the snapshot; its coin count is now known to be the set's.
    #[must_use]
    pub fn metadata(&self) -> &SnapshotMetadata {
        &self.metadata
    }

    /// The hash of the set, equal to the anchor's.
    #[must_use]
    pub fn hash_serialized(&self) -> UtxoSetHash {
        self.hash_serialized
    }
}

/// Reads a whole snapshot and checks it against `anchor`: its network and its block, every coin,
/// then the hash of them all. It keeps no coin, so a hostile file, whatever its size, costs a few
/// megabytes of memory and nothing on the disk.
///
/// To load the coins, read the file a second time ([`SnapshotReader`]) and hash them again
/// ([`SetHasher`]): the file may have changed between the two.
///
/// # Errors
///
/// The first [`VerifyError`] found.
pub fn verify_snapshot<Source: Read>(
    source: Source,
    anchor: &SnapshotAnchor,
) -> Result<VerifiedSnapshot, VerifyError> {
    let mut reader = SnapshotReader::open(source)?;
    let metadata = *reader.metadata();
    check_metadata(&metadata, anchor)?;
    let mut checker = ContentChecker::new(anchor.base_height());
    let mut hasher = SetHasher::new();
    let mut coin = SnapshotCoin::empty();
    while reader.read_coin(&mut coin)? == ReadProgress::CoinRead {
        checker.check(&coin)?;
        hasher.add(&coin)?;
    }
    check_hash(hasher, anchor)?;
    Ok(VerifiedSnapshot {
        metadata,
        hash_serialized: anchor.hash_serialized(),
    })
}

/// Refuses the coins of `hasher` if they are not those of the set.
pub(crate) fn check_hash(hasher: SetHasher, anchor: &SnapshotAnchor) -> Result<(), VerifyError> {
    let computed = hasher.finish()?;
    if computed != anchor.hash_serialized() {
        return Err(VerifyError::HashMismatch {
            expected: anchor.hash_serialized(),
            computed,
        });
    }
    Ok(())
}

/// Refuses a snapshot of another network or of another block than the anchor's.
pub(crate) fn check_metadata(
    metadata: &SnapshotMetadata,
    anchor: &SnapshotAnchor,
) -> Result<(), VerifyError> {
    if metadata.network != anchor.network() {
        return Err(VerifyError::NetworkMismatch {
            expected: anchor.network(),
            found: metadata.network,
        });
    }
    if metadata.base_block_hash != anchor.base_block_hash() {
        return Err(VerifyError::BaseBlockMismatch {
            expected: anchor.base_block_hash(),
            found: metadata.base_block_hash,
        });
    }
    Ok(())
}
