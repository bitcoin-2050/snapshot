// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Two snapshots a node wrote with `dumptxoutset`, read, hashed and written back: the same hash as
//! the node, the same bytes.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "test helpers: a failing unwrap or index is the test failure, with its location"
)]

mod support;

use bitcoin2050_snapshot::{SnapshotReader, verify_snapshot, write_sorted_snapshot};
use support::second_reader::read_as_nodes_do;
use support::{FIRST, SECOND, hash_in_this_order, independent_hash, read_all};

/// The hash computed while reading is the one the node gave, for both snapshots, the first
/// holding a transaction whose outputs are not in the same order in the file and in the hash.
#[test]
fn passing_node_snapshots_hash_to_what_the_node_gave() {
    for snapshot in [FIRST, SECOND] {
        let verified = verify_snapshot(snapshot.bytes().as_slice(), &snapshot.anchor()).unwrap();
        assert_eq!(verified.hash_serialized(), snapshot.set_hash());
        assert_eq!(verified.metadata().coin_count, snapshot.coin_count);
    }
}

#[test]
fn derived_a_second_reader_finds_the_same_coins() {
    for snapshot in [FIRST, SECOND] {
        let bytes = snapshot.bytes();
        let coins = read_all(bytes.as_slice()).unwrap();
        assert!(read_as_nodes_do(&bytes) == Some(coins), "other coins");
    }
}

/// The file follows the order of a database, not the numbers of the outputs: the hash is right only
/// because the outputs of each transaction are put back by number.
#[test]
fn derived_the_order_of_the_file_is_not_the_one_of_the_hash() {
    let coins = read_all(FIRST.bytes().as_slice()).unwrap();
    let position_of = |output_index: u32| {
        coins
            .iter()
            .position(|coin| coin.outpoint.output_index == output_index)
            .unwrap()
    };
    assert_eq!(position_of(16_512), position_of(255) + 1);
    assert!(position_of(16_599) < position_of(256));
    assert_ne!(hash_in_this_order(&coins), FIRST.set_hash());
    assert_eq!(independent_hash(&coins), FIRST.set_hash());
}

/// Decoded, shuffled, then written in sorted order, the coins give the file of the node again.
#[test]
fn inverse_shuffled_coins_written_in_order_give_the_nodes_bytes() {
    let snapshot = FIRST.bytes();
    let metadata = *SnapshotReader::open(snapshot.as_slice())
        .unwrap()
        .metadata();
    let mut coins = read_all(snapshot.as_slice()).unwrap();
    coins.reverse();
    let one_third = coins.len() / 3;
    coins.rotate_left(one_third);
    let written = write_sorted_snapshot(Vec::new(), &metadata, &mut coins).unwrap();
    assert!(written == snapshot, "the file written is not the node's");
}
