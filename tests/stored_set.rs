// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The coins of a store, read back: those of the snapshot, or refused.

#![allow(
    clippy::unwrap_used,
    reason = "a failing unwrap is the test failure, with its location"
)]

mod support;

use std::num::NonZeroUsize;
use std::path::Path;

use bitcoin2050_snapshot::{
    Coin, OutPoint, SetHashError, SnapshotAnchor, SnapshotCoin, SnapshotFile, StoredSet,
    StoredSetError, check_store, hash_of_store, hash_of_walk,
};
use bitcoin2050_utxo_store::{
    BlockTag, BulkLoad, EngineError, PageStore, PageStoreOptions, ScriptTable, SharedCensus,
};
use support::{FIRST, NodeSnapshot, SECOND, TestDirectory, hash_one_by_one, wrong_hash};

const THREAD_COUNTS: [usize; 3] = [1, 2, 8];

fn threads(count: usize) -> NonZeroUsize {
    NonZeroUsize::new(count).unwrap()
}

/// The snapshot written in `directory`, and checked there.
fn checked_file(snapshot: &NodeSnapshot, directory: &Path) -> SnapshotFile {
    std::fs::create_dir_all(directory).unwrap();
    let path = directory.join("utxo.dat");
    std::fs::write(&path, snapshot.bytes()).unwrap();
    let ignore_coins = || |_coin: &SnapshotCoin| {};
    SnapshotFile::verify(&path, &snapshot.anchor(), threads(2), &ignore_coins).unwrap()
}

/// The coins of `file` as it is now, in a new store of `directory`.
fn loaded(file: SnapshotFile, anchor: &SnapshotAnchor, directory: &Path) -> PageStore {
    let options = PageStoreOptions {
        segment_target_bytes: 64 * 1024,
        ..PageStoreOptions::default()
    };
    let base = BlockTag {
        height: anchor.base_height(),
        block_hash: *anchor.base_block_hash().as_hash().as_bytes(),
    };
    let parts = file.in_parts_of(options.segment_target_bytes);
    let store = directory.join("coins");
    let mut load = BulkLoad::create(&store, ScriptTable::default(), base, options).unwrap();
    load.push_in_parts(&parts, threads(2)).unwrap();
    load.finish().unwrap().0
}

fn store_of(snapshot: &NodeSnapshot, directory: &TestDirectory) -> PageStore {
    let file = checked_file(snapshot, directory.path());
    loaded(file, &snapshot.anchor(), directory.path())
}

#[test]
fn passing_a_store_with_the_coins_of_its_snapshot_is_accepted() {
    for snapshot in [FIRST, SECOND] {
        let directory = TestDirectory::new("stored-set");
        let store = store_of(&snapshot, &directory);
        let expected = StoredSet {
            hash_serialized: snapshot.set_hash(),
            coin_count: snapshot.coin_count,
        };
        for thread_count in THREAD_COUNTS {
            let checked = check_store(&store, &snapshot.anchor(), threads(thread_count));
            assert_eq!(checked.unwrap(), expected, "{thread_count} threads");
        }
    }
}

/// The file is replaced once it was checked: the last byte of its last script is another.
#[test]
fn breaking_a_file_changed_between_its_check_and_its_load_is_seen_in_the_store() {
    let directory = TestDirectory::new("changed-file");
    let file = checked_file(&FIRST, directory.path());
    let mut changed = FIRST.bytes();
    *changed.last_mut().unwrap() ^= 1;
    std::fs::write(directory.path().join("utxo.dat"), changed).unwrap();
    let store = loaded(file, &FIRST.anchor(), directory.path());

    let refusal = check_store(&store, &FIRST.anchor(), threads(2)).unwrap_err();

    let stored = hash_one_by_one(&store).unwrap();
    let StoredSetError::HashMismatch { expected, computed } = refusal else {
        panic!("{refusal:?}");
    };
    assert_eq!((expected, computed), (FIRST.set_hash(), stored));
    assert_ne!(expected, computed);
}

#[test]
fn breaking_the_coins_of_another_anchor_are_refused() {
    let directory = TestDirectory::new("another-anchor");
    let store = store_of(&FIRST, &directory);

    let refusal = check_store(&store, &FIRST.anchor_with_hash(wrong_hash()), threads(2));

    let message = refusal.unwrap_err().to_string();
    let expected = format!(
        "the coins in the store hash to {}, not to {}",
        FIRST.set_hash(),
        wrong_hash()
    );
    assert_eq!(message, expected);
}

/// Whoever stops gets nothing, and not the hash of the coins read so far.
#[test]
fn neutral_a_walk_stopped_gives_no_hash() {
    let directory = TestDirectory::new("stopped-walk");
    let store = store_of(&FIRST, &directory);
    let walk = store.coin_walk_snapshot().unwrap();

    assert_eq!(hash_of_walk(&walk, threads(2), &|| true).unwrap(), None);

    let whole = hash_of_walk(&walk, threads(2), &|| false).unwrap();
    assert_eq!(whole, Some(hash_of_store(&store, threads(2)).unwrap()));
}

#[test]
fn inverse_the_coins_hashed_one_by_one_give_the_same() {
    let directory = TestDirectory::new("one-by-one");
    let store = store_of(&SECOND, &directory);

    let stored = hash_of_store(&store, threads(8)).unwrap();

    assert_eq!(stored.hash_serialized, hash_one_by_one(&store).unwrap());
}

#[test]
fn derived_a_store_that_cannot_be_read_says_why() {
    let stopped = EngineError::WalkStopped {
        reason: "the disk is gone".to_owned(),
    };
    let text = stopped.to_string();

    assert_eq!(StoredSetError::from(stopped).to_string(), text);
}

/// The program of the README, whose count of the scripts fits in memory or goes to the disk.
fn load_as_in_the_readme(
    snapshot: &Path,
    anchor: &SnapshotAnchor,
    directory: &Path,
    scripts_counted: &Path,
    chunk_keys: usize,
) -> Result<PageStore, Box<dyn std::error::Error>> {
    let threads = threads(3);
    let census = SharedCensus::spilling_into(scripts_counted, chunk_keys);
    let count_scripts = || {
        let mut counted = census.borrow();
        move |coin: &SnapshotCoin| counted.add(&coin.coin.script_pubkey)
    };
    let file = SnapshotFile::verify(snapshot, anchor, threads, &count_scripts)?;
    let mut ranking = census.into_ranking(threads)?;
    ranking.offer_in_parts(&file, threads)?;

    let base = BlockTag {
        height: anchor.base_height(),
        block_hash: *anchor.base_block_hash().as_hash().as_bytes(),
    };
    let options = PageStoreOptions::default();
    let parts = file.in_parts_of(options.segment_target_bytes);
    let mut load = BulkLoad::create(directory, ranking.into_table()?, base, options)?;
    load.push_in_parts(&parts, threads)?;
    let (store, _) = load.finish()?;
    check_store(&store, anchor, threads)?;
    Ok(store)
}

/// Whoever copies the README has their coins, and nothing is left beside, however few keys the memory may hold.
#[test]
fn passing_the_program_of_the_readme_loads_and_leaves_nothing_beside() {
    for snapshot in [FIRST, SECOND] {
        for chunk_keys in [7, 1 << 20] {
            let directory = TestDirectory::new("readme");
            std::fs::create_dir_all(directory.path()).unwrap();
            let path = directory.path().join("utxo.dat");
            std::fs::write(&path, snapshot.bytes()).unwrap();
            let store = directory.path().join("coins");
            let counted = directory.path().join("scripts-counted");

            let loaded =
                load_as_in_the_readme(&path, &snapshot.anchor(), &store, &counted, chunk_keys);

            let coin_count = u64::try_from(loaded.unwrap().coin_count()).unwrap();
            assert_eq!(coin_count, snapshot.coin_count);
            assert!(!counted.exists());
        }
    }
}

/// A height that does not fit in 31 bits, where the hash keeps the height.
const HEIGHT_OF_32_BITS: u32 = 1 << 31;

/// A store that holds a coin no set may have, at a height of 32 bits, between two that it may: the
/// store has no hash, and the coin is named. Left out and the others hashed, the answer would be
/// the hash of another set.
#[test]
fn breaking_a_store_with_a_coin_that_no_set_may_have_has_no_hash() {
    let directory = TestDirectory::new("coin-of-no-set");
    let base = BlockTag {
        height: 1,
        block_hash: [1; 32],
    };
    let coin_at = |height: u32| Coin {
        height,
        is_coinbase: false,
        amount_sats: 1_000,
        script_pubkey: vec![0x51].into(),
    };
    let outpoint_of = |txid_byte: u8| OutPoint {
        txid: [txid_byte; 32],
        output_index: 0,
    };
    let store_directory = directory.path().join("coins");
    let options = PageStoreOptions::default();
    let mut load =
        BulkLoad::create(&store_directory, ScriptTable::default(), base, options).unwrap();
    load.push(outpoint_of(1), coin_at(1)).unwrap();
    load.push(outpoint_of(2), coin_at(HEIGHT_OF_32_BITS))
        .unwrap();
    load.push(outpoint_of(3), coin_at(1)).unwrap();
    let store = load.finish().unwrap().0;

    for thread_count in THREAD_COUNTS {
        let refusal = hash_of_store(&store, threads(thread_count)).unwrap_err();

        let StoredSetError::Coin(SetHashError::HeightAboveLimit { outpoint, height }) = refusal
        else {
            panic!("{thread_count} threads: {refusal:?}");
        };
        assert_eq!((outpoint, height), (outpoint_of(2), HEIGHT_OF_32_BITS));
    }
}
