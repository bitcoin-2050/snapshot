// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The coins of a store, read back and hashed: are they those of the snapshot?

use std::fmt;
use std::num::NonZeroUsize;
use std::ops::ControlFlow;

use bitcoin2050_utxo_store::{
    Coin, CoinWalkSnapshot, EngineError, OutPoint, PageStore, WalkedCoins,
};

use crate::anchor::SnapshotAnchor;
use crate::set_hash::{SetHashError, SetHasher, SetPart, UtxoSetHash};

/// The coins that a store holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredSet {
    /// Their hash, the one a node gives after the same block.
    pub hash_serialized: UtxoSetHash,
    /// How many they are.
    pub coin_count: u64,
}

/// Why the coins of a store are not those of a snapshot, or could not be hashed.
#[derive(Debug)]
pub enum StoredSetError {
    /// The store cannot be read.
    Store(EngineError),
    /// The store holds a coin that no set may have.
    Coin(SetHashError),
    /// The coins are not those of the anchor.
    HashMismatch {
        /// The hash of the anchor.
        expected: UtxoSetHash,
        /// The hash of the coins in the store.
        computed: UtxoSetHash,
    },
}

impl fmt::Display for StoredSetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoredSetError::Store(engine_error) => write!(formatter, "{engine_error}"),
            StoredSetError::Coin(hash_error) => write!(formatter, "{hash_error}"),
            StoredSetError::HashMismatch { expected, computed } => write!(
                formatter,
                "the coins in the store hash to {computed}, not to {expected}"
            ),
        }
    }
}

impl std::error::Error for StoredSetError {}

impl From<EngineError> for StoredSetError {
    fn from(engine_error: EngineError) -> StoredSetError {
        StoredSetError::Store(engine_error)
    }
}

impl From<SetHashError> for StoredSetError {
    fn from(hash_error: SetHashError) -> StoredSetError {
        StoredSetError::Coin(hash_error)
    }
}

/// Reads every coin of `store` back on `thread_count` threads, and checks that they are those of
/// `anchor`. Call it once a snapshot is loaded: the file may have changed since it was checked. Do
/// not use a store that is refused.
///
/// # Errors
///
/// [`StoredSetError::HashMismatch`] when the coins are others, the other variants when they could
/// not be hashed.
pub fn check_store(
    store: &PageStore,
    anchor: &SnapshotAnchor,
    thread_count: NonZeroUsize,
) -> Result<StoredSet, StoredSetError> {
    let stored = hash_of_store(store, thread_count)?;
    let expected = anchor.hash_serialized();
    if stored.hash_serialized != expected {
        return Err(StoredSetError::HashMismatch {
            expected,
            computed: stored.hash_serialized,
        });
    }
    Ok(stored)
}

/// The hash of the coins of `store`, and their number, on `thread_count` threads.
///
/// # Errors
///
/// [`StoredSetError::Store`] when a coin cannot be read, [`StoredSetError::Coin`] when no set may
/// have it.
pub fn hash_of_store(
    store: &PageStore,
    thread_count: NonZeroUsize,
) -> Result<StoredSet, StoredSetError> {
    let mut hasher = StoredSetHasher::default();
    // Nothing ends this walk but a coin refused, which `finish` gives.
    let _walked = hasher.walk(&store.coin_walk_snapshot()?, thread_count, &|| false)?;
    hasher.finish()
}

/// The hash of the coins that `walk` goes through, as [`hash_of_store`]; `None` as soon as
/// `is_stopping` says so.
///
/// # Errors
///
/// Those of [`hash_of_store`].
pub fn hash_of_walk(
    walk: &CoinWalkSnapshot,
    thread_count: NonZeroUsize,
    is_stopping: &dyn Fn() -> bool,
) -> Result<Option<StoredSet>, StoredSetError> {
    let mut hasher = StoredSetHasher::default();
    let walked = hasher.walk(walk, thread_count, is_stopping)?;
    if walked.is_break() && hasher.refusal.is_none() {
        return Ok(None);
    }
    hasher.finish().map(Some)
}

/// A part of a set, made ready for its hash while the parts before it are hashed.
#[derive(Default)]
struct HashedPart {
    coins: SetPart,
    refusal: Option<SetHashError>,
}

impl WalkedCoins for HashedPart {
    fn add(&mut self, outpoint: &OutPoint, coin: &Coin) {
        if let Err(refusal) = self.coins.add(outpoint, coin) {
            self.refusal.get_or_insert(refusal);
        }
    }
}

/// The parts of a walk, hashed in their order.
#[derive(Default)]
struct StoredSetHasher {
    hasher: SetHasher,
    coin_count: u64,
    refusal: Option<SetHashError>,
}

impl StoredSetHasher {
    fn walk(
        &mut self,
        walk: &CoinWalkSnapshot,
        thread_count: NonZeroUsize,
        is_stopping: &dyn Fn() -> bool,
    ) -> Result<ControlFlow<()>, EngineError> {
        walk.walk_in_parts(thread_count, &HashedPart::default, &mut |part| {
            if is_stopping() {
                return ControlFlow::Break(());
            }
            self.add_part(&part)
        })
    }

    /// Breaks at the first coin refused, and keeps why.
    fn add_part(&mut self, part: &HashedPart) -> ControlFlow<()> {
        let added = match part.refusal {
            Some(refusal) => Err(refusal),
            None => self.hasher.add_part(&part.coins),
        };
        if let Err(refusal) = added {
            self.refusal = Some(refusal);
            return ControlFlow::Break(());
        }
        self.coin_count = self.coin_count.saturating_add(part.coins.coin_count());
        ControlFlow::Continue(())
    }

    fn finish(self) -> Result<StoredSet, StoredSetError> {
        if let Some(refusal) = self.refusal {
            return Err(StoredSetError::Coin(refusal));
        }
        Ok(StoredSet {
            hash_serialized: self.hasher.finish()?,
            coin_count: self.coin_count,
        })
    }
}
