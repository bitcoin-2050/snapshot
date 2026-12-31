// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The time to read a snapshot of a million coins, by this crate and by `txoutset`, on one thread,
//! the file in memory: `cargo run --release --manifest-path comparison/Cargo.toml`, a few seconds.

#![expect(
    clippy::unwrap_used,
    reason = "a benchmark whose own snapshot does not read must stop, not measure nothing"
)]

mod alternated;

use std::hint::black_box;

use alternated::{compare, measure, print_table_header};
use bitcoin2050_snapshot::{SetHasher, UtxoSetHash};
use bitcoin2050_snapshot_comparison::{read_with_ours, read_with_txoutset, snapshot_of};

const COIN_COUNT: u32 = 1_000_000;

fn main() {
    let snapshot = snapshot_of(COIN_COUNT).unwrap();
    print_table_header();
    compare(
        "Read 1,000,000 coins",
        || read_with_ours(black_box(&snapshot), look_at).unwrap(),
        "txoutset",
        || read_with_txoutset(black_box(&snapshot), look_at).unwrap(),
    );
    measure("Read them and compute their hash", || {
        read_and_hash(black_box(&snapshot))
    });
}

/// The least a caller does with a coin.
fn look_at<Coin>(coin: &Coin) {
    black_box(coin);
}

fn read_and_hash(snapshot: &[u8]) -> UtxoSetHash {
    let mut hasher = SetHasher::new();
    read_with_ours(snapshot, |coin| hasher.add(coin).unwrap()).unwrap();
    hasher.finish().unwrap()
}
