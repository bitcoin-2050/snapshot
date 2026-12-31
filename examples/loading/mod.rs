// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Puts the coins of a snapshot in a store on disk, checked before, during and after. The tests
//! load with this very code.

use std::error::Error;
use std::io::{self, Read};
use std::path::Path;

use bitcoin2050_snapshot::{
    Coin, ContentChecker, OutPoint, ReadProgress, SetHasher, SnapshotAnchor, SnapshotCoin,
    SnapshotReader, VerifyError, check_store, verify_snapshot,
};
use bitcoin2050_utxo_store::{
    BlockTag, BulkLoad, EngineError, PageStore, PageStoreOptions, ScriptCensus, ScriptTable,
};

/// Loads the snapshot that each call of `open` reads from its start, into a new store in
/// `directory`, absent or empty.
///
/// The file is read four times: to check it, twice to find the scripts that many coins share, and
/// to load it while checking it again, since it may have changed. The coins are then read back
/// from the store and hashed. On any error once the load began, `directory` is removed: nothing
/// unchecked is left behind.
pub(crate) fn load_snapshot<Source: Read>(
    open: impl Fn() -> io::Result<Source>,
    anchor: &SnapshotAnchor,
    directory: &Path,
    options: PageStoreOptions,
) -> Result<PageStore, Box<dyn Error>> {
    refuse_used_directory(directory)?;
    verify_snapshot(open()?, anchor)?;
    let table = shared_scripts(&open)?;
    let loaded = load_checked(open()?, anchor, table, directory, options);
    if loaded.is_err() && directory.exists() {
        std::fs::remove_dir_all(directory)?;
    }
    loaded
}

/// A load never replaces what is there, and may remove only what it wrote itself.
fn refuse_used_directory(directory: &Path) -> Result<(), Box<dyn Error>> {
    let is_used = directory.exists() && std::fs::read_dir(directory)?.next().is_some();
    if is_used {
        return Err(format!("{} is not empty", directory.display()).into());
    }
    Ok(())
}

/// The scripts worth keeping once for many coins: counted, then picked.
fn shared_scripts<Source: Read>(
    open: &impl Fn() -> io::Result<Source>,
) -> Result<ScriptTable, Box<dyn Error>> {
    let mut census = ScriptCensus::default();
    for_each_coin(open()?, |coin| census.add(&coin.coin.script_pubkey))?;
    let mut ranking = census.into_ranking();
    for_each_coin(open()?, |coin| ranking.offer(&coin.coin.script_pubkey))?;
    Ok(ranking.into_table()?)
}

fn for_each_coin(
    source: impl Read,
    mut visit: impl FnMut(&SnapshotCoin),
) -> Result<(), Box<dyn Error>> {
    let mut reader = SnapshotReader::open(source)?;
    let mut coin = SnapshotCoin::empty();
    while reader.read_coin(&mut coin)? == ReadProgress::CoinRead {
        visit(&coin);
    }
    Ok(())
}

fn load_checked(
    source: impl Read,
    anchor: &SnapshotAnchor,
    table: ScriptTable,
    directory: &Path,
    options: PageStoreOptions,
) -> Result<PageStore, Box<dyn Error>> {
    let base = BlockTag {
        height: anchor.base_height(),
        block_hash: *anchor.base_block_hash().as_hash().as_bytes(),
    };
    let mut load = BulkLoad::create(directory, table, base, options)?;
    let mut checker = ContentChecker::new(anchor.base_height());
    let mut hasher = SetHasher::new();
    let mut transaction = Vec::new();
    let mut reader = SnapshotReader::open(source)?;
    let mut coin = SnapshotCoin::empty();
    while reader.read_coin(&mut coin)? == ReadProgress::CoinRead {
        checker.check(&coin)?;
        hasher.add(&coin)?;
        if is_of_another_transaction(&transaction, &coin.outpoint) {
            push_transaction(&mut load, &mut transaction)?;
        }
        transaction.push((coin.outpoint, coin.coin.clone()));
    }
    push_transaction(&mut load, &mut transaction)?;
    // Without `finish`, the directory holds no store: nothing unchecked can ever be opened.
    let (expected, computed) = (anchor.hash_serialized(), hasher.finish()?);
    if computed != expected {
        return Err(VerifyError::HashMismatch { expected, computed }.into());
    }
    let (store, _report) = load.finish()?;
    check_store(&store, anchor, std::thread::available_parallelism()?)?;
    Ok(store)
}

fn is_of_another_transaction(transaction: &[(OutPoint, Coin)], outpoint: &OutPoint) -> bool {
    transaction
        .first()
        .is_some_and(|(first, _)| first.txid != outpoint.txid)
}

/// The store wants the outputs of a transaction by their number, the snapshot has them in another
/// order.
fn push_transaction(
    load: &mut BulkLoad,
    transaction: &mut Vec<(OutPoint, Coin)>,
) -> Result<(), EngineError> {
    transaction.sort_unstable_by_key(|(outpoint, _)| *outpoint);
    for (outpoint, coin) in transaction.drain(..) {
        load.push(outpoint, coin)?;
    }
    Ok(())
}
