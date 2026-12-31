// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the tests share: two snapshots a node wrote on a test chain and what it said of them, the
//! blocks between the two, temporary directories, and a builder of hostile files.

#![allow(
    dead_code,
    reason = "each test file uses its own part of the shared support"
)]
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "test helpers on small fixed files: a failure is the test failure, with its location"
)]

pub(crate) mod second_reader;
#[path = "../../src/test_folders.rs"]
mod test_folders;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use bitcoin2050_primitives::{BlockHash, Hash256};
use bitcoin2050_snapshot::{
    Coin, Network, OutPoint, ReadError, ReadProgress, SetHasher, SnapshotAnchor, SnapshotCoin,
    SnapshotReader, UtxoSetHash, VerifyError, compare_in_database_order, parse_display_hex,
    verify_snapshot,
};
use bitcoin2050_utxo_store::{EngineError, PageStore};

/// A snapshot of `tests/data`, and what the node answered when it wrote it.
pub(crate) struct NodeSnapshot {
    pub(crate) height: u32,
    pub(crate) coin_count: u64,
    base_hash: &'static str,
    set_hash: &'static str,
}

/// The first one: a transaction in it has outputs 0 to 16,599.
pub(crate) const FIRST: NodeSnapshot = NodeSnapshot {
    height: 114,
    coin_count: 16_732,
    base_hash: "552b2a9fbb00b5ddd353bda64b905adaff60ae37ccbf5587cf9a6e19a0607e82",
    set_hash: "8745328347f9286e0ae0267cd38503a34115d2c325d5754bd111a6d3453a84ed",
};
/// The second one, five blocks later.
pub(crate) const SECOND: NodeSnapshot = NodeSnapshot {
    height: 119,
    coin_count: 16_731,
    base_hash: "2d45154727d3ad8f7e0441fa9a832ab3b946abeabaab48d01d2197908ab9e3d9",
    set_hash: "7b45fa6d51cb511b6d4c9af3669cff03154aff21d99fcb696a4a059cc092821b",
};

impl NodeSnapshot {
    /// The file, as the node wrote it.
    pub(crate) fn bytes(&self) -> Vec<u8> {
        let name = format!("tests/data/regtest-{}.dat", self.height);
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(name)).unwrap()
    }

    pub(crate) fn set_hash(&self) -> UtxoSetHash {
        UtxoSetHash::from_display_hex(self.set_hash).unwrap()
    }

    pub(crate) fn anchor(&self) -> SnapshotAnchor {
        self.anchor_with_hash(self.set_hash())
    }

    pub(crate) fn anchor_with_hash(&self, set_hash: UtxoSetHash) -> SnapshotAnchor {
        let base_hash = BlockHash::from_hash(parse_display_hex(self.base_hash).unwrap());
        SnapshotAnchor::from_trusted_values(Network::Regtest, self.height, base_hash, set_hash)
    }
}

/// The blocks mined between the two snapshots, serialized, in chain order.
pub(crate) fn blocks_between_snapshots() -> Vec<Vec<u8>> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/regtest-blocks-115-119.hex"
    );
    let text = std::fs::read_to_string(path).unwrap();
    text.lines().map(bytes_of_hex).collect()
}

fn bytes_of_hex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|start| u8::from_str_radix(&hex[start..start + 2], 16).unwrap())
        .collect()
}

pub(crate) fn read_all(source: impl std::io::Read) -> Result<Vec<SnapshotCoin>, ReadError> {
    let mut reader = SnapshotReader::open(source)?;
    let mut coins = Vec::new();
    let mut coin = SnapshotCoin::empty();
    while reader.read_coin(&mut coin)? == ReadProgress::CoinRead {
        coins.push(coin.clone());
    }
    Ok(coins)
}

/// The bytes of one coin in the hash of a set, written here again so that the tests do not trust
/// the crate's: txid, output index, height and coinbase bit, amount, script with its length.
pub(crate) fn hashed_coin(coin: &SnapshotCoin) -> Vec<u8> {
    let script = &coin.coin.script_pubkey;
    let height_code = coin.coin.height * 2 + u32::from(coin.coin.is_coinbase);
    let script_size = match u16::try_from(script.len()).unwrap() {
        size @ 0..=0xfc => vec![u8::try_from(size).unwrap()],
        size => [&[0xfd][..], &size.to_le_bytes()].concat(),
    };
    [
        &coin.outpoint.txid[..],
        &coin.outpoint.output_index.to_le_bytes(),
        &height_code.to_le_bytes(),
        &coin.coin.amount_sats.to_le_bytes(),
        &script_size,
        script,
    ]
    .concat()
}

/// The hash of `coins` in the order they come.
pub(crate) fn hash_in_this_order(coins: &[SnapshotCoin]) -> UtxoSetHash {
    let serialized: Vec<u8> = coins.iter().flat_map(hashed_coin).collect();
    UtxoSetHash::from_hash(Hash256::double_sha256(&serialized))
}

/// The hash of a set, computed apart: sorted by txid, then by the number of the output.
pub(crate) fn independent_hash(coins: &[SnapshotCoin]) -> UtxoSetHash {
    let mut sorted = coins.to_vec();
    sorted.sort_by_key(|coin| (coin.outpoint.txid, coin.outpoint.output_index));
    hash_in_this_order(&sorted)
}

/// A hash no set of the tests has.
pub(crate) fn wrong_hash() -> UtxoSetHash {
    UtxoSetHash::from_display_hex(&"11".repeat(32)).unwrap()
}

/// The hash the crate computes for a crafted file.
pub(crate) fn computed_hash(snapshot: &[u8]) -> UtxoSetHash {
    match verify_snapshot(snapshot, &crafted_anchor(wrong_hash())) {
        Err(VerifyError::HashMismatch { computed, .. }) => computed,
        other => unreachable!("expected the computed hash, got {other:?}"),
    }
}

/// A path of its own, removed when the test ends.
pub(crate) struct TestDirectory(PathBuf);

impl TestDirectory {
    /// The directory itself is not created.
    pub(crate) fn new(label: &str) -> TestDirectory {
        static NEXT_NUMBER: AtomicUsize = AtomicUsize::new(0);
        let number = NEXT_NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("snapshot-{label}-{}-{number}", std::process::id());
        TestDirectory(test_folders::own_folder().join(name))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        // A leftover in the temporary directory is harmless.
        let _was_removed = std::fs::remove_dir_all(&self.0).is_ok();
    }
}

/// Builds snapshot files byte by byte, valid or not.
pub(crate) struct SnapshotBytes {
    pub(crate) bytes: Vec<u8>,
}

/// The four bytes that name regtest.
const REGTEST_MAGIC: [u8; 4] = [0xfa, 0xbf, 0xb5, 0xda];
/// The base block of the crafted files.
const CRAFTED_BASE_BLOCK: [u8; 32] = [0x42; 32];
/// The base height of the crafted files.
pub(crate) const CRAFTED_BASE_HEIGHT: u32 = 1_000;

impl SnapshotBytes {
    /// Valid metadata on regtest, announcing `coin_count` coins.
    pub(crate) fn with_coin_count(coin_count: u64) -> SnapshotBytes {
        let mut bytes = b"utxo\xff".to_vec();
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        bytes.extend_from_slice(&REGTEST_MAGIC);
        bytes.extend_from_slice(&CRAFTED_BASE_BLOCK);
        bytes.extend_from_slice(&coin_count.to_le_bytes());
        SnapshotBytes { bytes }
    }

    /// A transaction header: its txid and the count of coins that follow.
    pub(crate) fn group(mut self, txid_byte: u8, coin_count: u8) -> SnapshotBytes {
        self.bytes.extend_from_slice(&[txid_byte; 32]);
        self.bytes.push(coin_count);
        self
    }

    /// A coin: its output index on one byte, then its stored form.
    pub(crate) fn coin(mut self, output_index: u8, stored_form: &[u8]) -> SnapshotBytes {
        self.bytes.push(output_index);
        self.bytes.extend_from_slice(stored_form);
        self
    }

    pub(crate) fn raw(mut self, extra: &[u8]) -> SnapshotBytes {
        self.bytes.extend_from_slice(extra);
        self
    }
}

/// A coin's stored form: height 100, not coinbase (code 200, written `80 48`), one bitcoin
/// (compressed 9), then a script stored as is (its size plus six).
pub(crate) fn plain_coin(script: &[u8]) -> Vec<u8> {
    let mut stored = vec![0x80, 0x48, 0x09];
    stored.push(u8::try_from(script.len() + 6).unwrap());
    stored.extend_from_slice(script);
    stored
}

/// The anchor of crafted files whose set hashes to `hash`.
pub(crate) fn crafted_anchor(hash: UtxoSetHash) -> SnapshotAnchor {
    let base_block_hash = BlockHash::from_hash(Hash256::from_bytes(CRAFTED_BASE_BLOCK));
    SnapshotAnchor::from_trusted_values(
        Network::Regtest,
        CRAFTED_BASE_HEIGHT,
        base_block_hash,
        hash,
    )
}

/// The hash of the coins a store holds, one by one on one thread: a second way to it than that of
/// the crate.
pub(crate) fn hash_one_by_one(store: &PageStore) -> Result<UtxoSetHash, Box<dyn Error>> {
    let mut hasher = SetHasher::new();
    let mut transaction: Vec<(OutPoint, Coin)> = Vec::new();
    store.for_each_coin_in_key_order(|outpoint, coin| {
        let is_of_another = transaction
            .first()
            .is_some_and(|(first, _)| first.txid != outpoint.txid);
        if is_of_another {
            hash_transaction(&mut hasher, &mut transaction)?;
        }
        transaction.push((*outpoint, coin.clone()));
        Ok(())
    })?;
    hash_transaction(&mut hasher, &mut transaction)?;
    Ok(hasher.finish()?)
}

fn hash_transaction(
    hasher: &mut SetHasher,
    transaction: &mut Vec<(OutPoint, Coin)>,
) -> Result<(), EngineError> {
    transaction
        .sort_unstable_by(|(first, _), (second, _)| compare_in_database_order(first, second));
    for (outpoint, coin) in transaction.drain(..) {
        let added = hasher.add(&SnapshotCoin { outpoint, coin });
        added.map_err(|error| EngineError::WalkStopped {
            reason: error.to_string(),
        })?;
    }
    Ok(())
}
