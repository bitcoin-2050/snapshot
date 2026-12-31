// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Checks a snapshot of mainnet and puts its coins in a new store:
//!
//! ```sh
//! cargo run --release --example load_snapshot -- utxo.dat coins/
//! ```

mod loading;

use std::error::Error;
use std::fs::File;
use std::path::Path;

use bitcoin2050_snapshot::{Network, SnapshotReader, pinned_anchor};
use bitcoin2050_utxo_store::PageStoreOptions;

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [snapshot, directory] = arguments.as_slice() else {
        return Err("usage: load_snapshot <snapshot> <directory of the new store>".into());
    };
    let metadata = *SnapshotReader::open(File::open(snapshot)?)?.metadata();
    let anchor = pinned_anchor(Network::Mainnet, &metadata.base_block_hash)
        .ok_or("no anchor of mainnet is pinned for the block of this snapshot")?;
    let store = loading::load_snapshot(
        || File::open(snapshot),
        &anchor,
        Path::new(directory),
        PageStoreOptions::default(),
    )?;
    println!(
        "{} coins, as they were after block {}",
        store.coin_count(),
        anchor.base_height()
    );
    Ok(())
}
