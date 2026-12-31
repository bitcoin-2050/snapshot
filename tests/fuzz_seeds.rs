// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Writes a starting corpus for the fuzz target, from the snapshots of `tests/data`: small files
//! that reach every form of script.
//!
//! `cargo test --test fuzz_seeds -- --ignored` fills `fuzz/corpus/`, which Git ignores.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "helpers of this test file: a failure is the test failure, with its location"
)]

mod support;

use std::path::Path;

use bitcoin2050_snapshot::{Network, SnapshotCoin, SnapshotMetadata, write_sorted_snapshot};
use support::{FIRST, SECOND, crafted_anchor, read_all, wrong_hash};

/// The first byte of an input that is a whole file, and of one whose header the target writes.
const WHOLE_FILE: u8 = 0;
const BODY_ONLY: u8 = 1;
const METADATA_SIZE_BYTES: usize = 51;

fn small_snapshot(coins: &mut [SnapshotCoin]) -> Vec<u8> {
    let metadata = SnapshotMetadata {
        network: Network::Regtest,
        base_block_hash: crafted_anchor(wrong_hash()).base_block_hash(),
        coin_count: u64::try_from(coins.len()).unwrap(),
    };
    write_sorted_snapshot(Vec::new(), &metadata, coins).unwrap()
}

#[test]
#[ignore = "writes into the repository; run on purpose"]
fn derived_seeds_of_every_form_of_script() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz/corpus/read_snapshot");
    std::fs::create_dir_all(&directory).unwrap();
    for snapshot in [FIRST, SECOND] {
        let mut coins = read_all(snapshot.bytes().as_slice()).unwrap();
        // The transaction of 16,600 outputs pays the same script again and again: a few are enough.
        coins.dedup_by(|next, kept| {
            next.outpoint.txid == kept.outpoint.txid
                && next.coin.script_pubkey == kept.coin.script_pubkey
        });
        for (position, group) in coins.chunks_mut(4).enumerate() {
            let file = small_snapshot(group);
            let count = u16::try_from(group.len()).unwrap().to_le_bytes();
            let whole = [&[WHOLE_FILE][..], &file].concat();
            let body = [&[BODY_ONLY][..], &count, &file[METADATA_SIZE_BYTES..]].concat();
            let name = format!("{}-{position}", snapshot.height);
            std::fs::write(directory.join(format!("whole-{name}")), whole).unwrap();
            std::fs::write(directory.join(format!("body-{name}")), body).unwrap();
        }
    }
}
