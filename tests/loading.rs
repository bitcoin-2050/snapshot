// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! From a snapshot to a store on disk, with the code of `examples/load_snapshot.rs`: the store
//! holds the coins of the node, follows the chain to the next snapshot, and nothing unchecked is
//! ever left behind.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "test helpers: a failing unwrap or index is the test failure, with its location"
)]

#[path = "../examples/loading/mod.rs"]
mod loading;
mod support;

use std::cell::Cell;
use std::error::Error;
use std::path::Path;

use bitcoin2050_primitives::Block;
use bitcoin2050_snapshot::{
    Coin, Network, OutPoint, ReadError, SnapshotAnchor, SnapshotCoin, SnapshotMetadata,
    SnapshotReader, SnapshotWriter, VerifyError, write_sorted_snapshot,
};
use bitcoin2050_utxo_store::{
    BlockChanges, BlockTag, BulkLoad, CoinCreation, CreationRule, EngineError, PageStore,
    PageStoreOptions, ScriptTable, TransactionChanges, UtxoStore,
};
use loading::load_snapshot;
use support::{
    FIRST, NodeSnapshot, SECOND, SnapshotBytes, TestDirectory, blocks_between_snapshots,
    computed_hash, crafted_anchor, hash_one_by_one, plain_coin, read_all, wrong_hash,
};

/// Coins of the large loads: more than one segment file of the options below.
const MANY_COINS: u32 = 200_000;

/// Every coin goes to the pages, frequent merges: both ways through the store are taken.
fn options() -> PageStoreOptions {
    PageStoreOptions {
        segment_target_bytes: 256 * 1024,
        young_age_blocks: 0,
        checkpoint_interval_units: 2,
        merge_cycle_checkpoints: 1,
        ..PageStoreOptions::default()
    }
}

fn load(bytes: &[u8], anchor: &SnapshotAnchor, path: &Path) -> Result<PageStore, Box<dyn Error>> {
    load_snapshot(|| Ok(bytes), anchor, path, options())
}

fn loaded(snapshot: &NodeSnapshot, directory: &TestDirectory) -> PageStore {
    load(&snapshot.bytes(), &snapshot.anchor(), directory.path()).unwrap()
}

fn verify_error_of(outcome: Result<PageStore, Box<dyn Error>>) -> VerifyError {
    let error = outcome.err().unwrap();
    error.downcast_ref::<VerifyError>().unwrap().clone()
}

/// Every coin of a store, written as a snapshot of `metadata`'s block.
fn exported(store: &PageStore, metadata: &SnapshotMetadata) -> Vec<u8> {
    let mut coins = Vec::new();
    let walked = store.for_each_coin_in_key_order(|outpoint, coin| {
        coins.push(SnapshotCoin {
            outpoint: *outpoint,
            coin: coin.clone(),
        });
        Ok(())
    });
    walked.unwrap();
    write_sorted_snapshot(Vec::new(), metadata, &mut coins).unwrap()
}

/// What a block of the test chain does to the coins; it is valid, a node mined it.
fn changes_of(block: &Block, height: u32) -> BlockChanges {
    let mut transactions = Vec::new();
    for (position, transaction) in block.transactions.iter().enumerate() {
        let is_coinbase = position == 0;
        let txid = *transaction.txid().as_hash().as_bytes();
        let mut changes = TransactionChanges::default();
        if !is_coinbase {
            let inputs = transaction.inputs.iter();
            changes.spent = inputs.map(|input| input.previous_output.into()).collect();
        }
        for (output_index, output) in (0_u32..).zip(&transaction.outputs) {
            changes.created.push(CoinCreation {
                outpoint: OutPoint { txid, output_index },
                coin: Coin {
                    height,
                    is_coinbase,
                    amount_sats: u64::try_from(output.value.0).unwrap(),
                    script_pubkey: output.script_pubkey.clone(),
                },
                rule: CreationRule::MustBeNew,
            });
        }
        transactions.push(changes);
    }
    BlockChanges { transactions }
}

/// The blocks between the two snapshots, with the tag of each.
fn blocks() -> Vec<(BlockChanges, BlockTag)> {
    let mut blocks = Vec::new();
    for (height, bytes) in (FIRST.height + 1..).zip(blocks_between_snapshots()) {
        let block = Block::decode_exact(&bytes).unwrap();
        let block_hash = *block.block_hash().as_hash().as_bytes();
        blocks.push((changes_of(&block, height), BlockTag { height, block_hash }));
    }
    assert_eq!(blocks.len(), 5);
    blocks
}

/// A snapshot of `coin_count` coins, one per transaction, each of `amount_sats`.
fn synthetic_snapshot(coin_count: u32, amount_sats: u64) -> Vec<u8> {
    let metadata = SnapshotMetadata {
        network: Network::Regtest,
        base_block_hash: crafted_anchor(wrong_hash()).base_block_hash(),
        coin_count: u64::from(coin_count),
    };
    let mut writer = SnapshotWriter::new(Vec::new(), &metadata).unwrap();
    for number in 0..coin_count {
        let mut txid = [0_u8; 32];
        txid[..4].copy_from_slice(&number.to_be_bytes());
        let outpoint = OutPoint {
            txid,
            output_index: 0,
        };
        let coin = Coin {
            height: 1,
            is_coinbase: false,
            amount_sats,
            script_pubkey: vec![0x51].into(),
        };
        writer.write_coin(&outpoint, &coin).unwrap();
    }
    writer.finish().unwrap()
}

/// The store holds every coin of the file, and hashes to what the node gave.
#[test]
fn passing_a_loaded_store_holds_the_coins_of_the_node() {
    for snapshot in [FIRST, SECOND] {
        let directory = TestDirectory::new("holds");
        let store = loaded(&snapshot, &directory);
        assert_eq!(hash_one_by_one(&store).unwrap(), snapshot.set_hash());
        assert_eq!(store.coin_count() as u64, snapshot.coin_count);
        for coin in read_all(snapshot.bytes().as_slice()).unwrap() {
            assert_eq!(store.coin(&coin.outpoint).unwrap(), Some(coin.coin));
        }
    }
}

/// The five blocks the node mined after the first snapshot bring the store to the second one, byte
/// for byte, and it still is once opened again.
#[test]
fn passing_the_blocks_after_it_bring_the_store_to_the_next_snapshot() {
    let directory = TestDirectory::new("follow");
    let mut store = loaded(&FIRST, &directory);
    for (changes, tag) in blocks() {
        store.apply_block_at(&changes, tag).unwrap();
    }
    store.wait_for_maintenance().unwrap();
    assert!(store.statistics().segments_merged > 0, "merges ran");
    let second = SECOND.bytes();
    let metadata = *SnapshotReader::open(second.as_slice()).unwrap().metadata();
    assert_eq!(hash_one_by_one(&store).unwrap(), SECOND.set_hash());
    assert!(exported(&store, &metadata) == second, "other bytes");
    store.flush().unwrap();
    drop(store);

    let (reopened, _) = PageStore::open(directory.path(), options()).unwrap();
    assert_eq!(hash_one_by_one(&reopened).unwrap(), SECOND.set_hash());
    assert_eq!(reopened.last_commit().tag.height, SECOND.height);
}

#[test]
fn inverse_undoing_the_blocks_gives_the_first_snapshot_back() {
    let directory = TestDirectory::new("undo");
    let mut store = loaded(&FIRST, &directory);
    let mut applied = Vec::new();
    for (changes, tag) in blocks() {
        let before = store.last_commit().tag;
        let spent = store.apply_block_at(&changes, tag).unwrap();
        applied.push((changes, spent, tag, before));
    }
    for (changes, spent, tag, before) in applied.iter().rev() {
        store.undo_block_at(changes, spent, *tag, *before).unwrap();
    }
    assert_eq!(hash_one_by_one(&store).unwrap(), FIRST.set_hash());
}

#[test]
fn inverse_a_loaded_store_is_written_back_to_the_nodes_bytes() {
    let snapshot = FIRST.bytes();
    let directory = TestDirectory::new("export");
    let store = loaded(&FIRST, &directory);
    let metadata = *SnapshotReader::open(snapshot.as_slice())
        .unwrap()
        .metadata();
    assert!(exported(&store, &metadata) == snapshot, "other bytes");
}

#[test]
fn inverse_a_large_load_opens_again_with_every_coin() {
    let snapshot = synthetic_snapshot(MANY_COINS, 1);
    let anchor = crafted_anchor(computed_hash(&snapshot));
    let directory = TestDirectory::new("large");
    drop(load(&snapshot, &anchor, directory.path()).unwrap());
    let (reopened, _) = PageStore::open(directory.path(), options()).unwrap();
    assert!(reopened.layer_counts().segments > 1, "several segments");
    assert_eq!(reopened.coin_count(), MANY_COINS as usize);
}

/// Hashing a store changes nothing in it.
#[test]
fn neutral_reading_a_store_back_leaves_it_as_it_was() {
    let directory = TestDirectory::new("read-back");
    let store = loaded(&FIRST, &directory);
    let before = (
        store.last_commit(),
        store.layer_counts(),
        store.disk_usage(),
    );
    for _ in 0..2 {
        assert_eq!(hash_one_by_one(&store).unwrap(), FIRST.set_hash());
    }
    let after = (
        store.last_commit(),
        store.layer_counts(),
        store.disk_usage(),
    );
    assert_eq!(before, after);
}

#[test]
fn derived_a_loaded_store_opens_again_knowing_its_block() {
    let directory = TestDirectory::new("block");
    drop(loaded(&FIRST, &directory));
    let (reopened, _) = PageStore::open(directory.path(), options()).unwrap();
    let tag = reopened.last_commit().tag;
    assert_eq!(tag.height, FIRST.height);
    let base_block_hash = FIRST.anchor().base_block_hash();
    assert_eq!(tag.block_hash, *base_block_hash.as_hash().as_bytes());
}

/// Whatever its size: the second snapshot takes several segments.
#[test]
fn breaking_a_snapshot_with_the_wrong_hash_leaves_nothing() {
    let large = synthetic_snapshot(MANY_COINS, 1);
    let cases = [
        (
            FIRST.bytes(),
            FIRST.anchor_with_hash(wrong_hash()),
            FIRST.set_hash(),
        ),
        (
            large.clone(),
            crafted_anchor(wrong_hash()),
            computed_hash(&large),
        ),
    ];
    for (snapshot, anchor, computed) in cases {
        let directory = TestDirectory::new("wrong-hash");
        let refused = load(&snapshot, &anchor, directory.path());
        let expected = VerifyError::HashMismatch {
            expected: wrong_hash(),
            computed,
        };
        assert_eq!(verify_error_of(refused), expected);
        assert!(!directory.path().exists());
    }
}

/// The file changes after it was checked: at its last read it gives other coins, already written to
/// the disk by the time the hash is known.
#[test]
fn breaking_a_snapshot_changed_between_its_reads_is_refused_and_its_files_removed() {
    let checked = synthetic_snapshot(MANY_COINS, 1);
    let changed = synthetic_snapshot(MANY_COINS, 2);
    let anchor = crafted_anchor(computed_hash(&checked));
    let directory = TestDirectory::new("changed");
    let read_count = Cell::new(0);
    let open = || {
        read_count.set(read_count.get() + 1);
        let is_last_read = read_count.get() == 4;
        Ok(if is_last_read {
            &changed[..]
        } else {
            &checked[..]
        })
    };
    let refused = load_snapshot(open, &anchor, directory.path(), options());
    let expected = VerifyError::HashMismatch {
        expected: anchor.hash_serialized(),
        computed: computed_hash(&changed),
    };
    assert_eq!(verify_error_of(refused), expected);
    assert_eq!(read_count.get(), 4);
    assert!(!directory.path().exists());
}

/// A load cut by a crash, here dropped before its end, leaves no store to open.
#[test]
fn breaking_a_load_cut_before_its_end_does_not_open() {
    let directory = TestDirectory::new("cut");
    let base = BlockTag {
        height: 1,
        block_hash: [1; 32],
    };
    let mut cut = BulkLoad::create(directory.path(), ScriptTable::new(), base, options()).unwrap();
    for coin in read_all(synthetic_snapshot(MANY_COINS, 1).as_slice()).unwrap() {
        cut.push(coin.outpoint, coin.coin).unwrap();
    }
    drop(cut);
    let refused = PageStore::open(directory.path(), options()).err();
    let expected = EngineError::NoManifest {
        path: directory.path().to_path_buf(),
    };
    assert_eq!(refused, Some(expected));
}

#[test]
fn breaking_a_load_over_a_store_is_refused_and_keeps_it() {
    let directory = TestDirectory::new("over-a-store");
    drop(loaded(&FIRST, &directory));
    let mut damaged = SECOND.bytes();
    let last = damaged.len() - 1;
    damaged[last] ^= 1;
    for snapshot in [SECOND.bytes(), damaged] {
        let refused = load(&snapshot, &SECOND.anchor(), directory.path());
        let text = refused.err().unwrap().to_string();
        assert_eq!(text, format!("{} is not empty", directory.path().display()));
    }
    let (kept, _) = PageStore::open(directory.path(), options()).unwrap();
    assert_eq!(hash_one_by_one(&kept).unwrap(), FIRST.set_hash());
}

/// A file announcing 2^64 coins is read for what it holds, then refused at its end: the count
/// bounds the loop, and is never a size reserved.
#[test]
fn breaking_a_huge_announced_count_is_never_reserved() {
    let bytes = SnapshotBytes::with_coin_count(u64::MAX)
        .group(0xaa, 1)
        .coin(0, &plain_coin(&[0x51]))
        .bytes;
    let end_offset = u64::try_from(bytes.len()).unwrap();
    let directory = TestDirectory::new("huge-count");
    let refused = load(&bytes, &crafted_anchor(wrong_hash()), directory.path());
    let expected = VerifyError::Read(ReadError::UnexpectedEnd {
        offset_bytes: end_offset,
    });
    assert_eq!(verify_error_of(refused), expected);
    assert!(!directory.path().exists());
}

/// A coin changed in the store after its load changes its hash.
#[test]
fn breaking_a_store_that_lost_a_coin_no_longer_has_the_hash() {
    let directory = TestDirectory::new("changed-store");
    let mut store = loaded(&FIRST, &directory);
    let first_coin = read_all(FIRST.bytes().as_slice()).unwrap().swap_remove(0);
    let spending = BlockChanges {
        transactions: vec![TransactionChanges {
            spent: vec![first_coin.outpoint],
            created: Vec::new(),
        }],
    };
    store.apply_block(&spending).unwrap();
    assert_ne!(hash_one_by_one(&store).unwrap(), FIRST.set_hash());
}
