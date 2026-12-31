// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A snapshot file read by several threads, each a part of its transactions at a time.

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::mem;
use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use bitcoin2050_utxo_store::{Coin, EngineError, OutPoint, SetInParts, make_in_order};

use crate::anchor::SnapshotAnchor;
use crate::content::ContentChecker;
use crate::metadata::SnapshotMetadata;
use crate::parts::{PartFinder, SnapshotPart};
use crate::reader::{ReadError, ReadProgress, SnapshotReader};
use crate::set_hash::{SetHasher, SetPart};
use crate::snapshot_coin::SnapshotCoin;
use crate::verify::{VerifyError, check_hash, check_metadata};

/// The bytes a thread checks at once: some eighty thousand coins of mainnet.
const CHECKED_PART_BYTES: u64 = 4 << 20;

/// A snapshot file whose coins were found to be those of its anchor, cut in parts that several
/// threads can read at once ([`SetInParts`]).
///
/// The file may change once it is checked: [`check_store`](crate::check_store) reads the coins back
/// from the store you put them in.
#[derive(Debug, Clone)]
pub struct SnapshotFile {
    path: PathBuf,
    metadata: SnapshotMetadata,
    parts: Vec<SnapshotPart>,
}

/// Why a part of a snapshot file was not gone through.
#[derive(Debug)]
pub enum SnapshotFileError {
    /// The file is no longer the one that was checked, or cannot be read.
    Read(ReadError),
    /// The store refused a coin.
    Store(EngineError),
}

impl fmt::Display for SnapshotFileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SnapshotFileError::Read(read_error) => write!(formatter, "{read_error}"),
            SnapshotFileError::Store(engine_error) => write!(formatter, "{engine_error}"),
        }
    }
}

impl std::error::Error for SnapshotFileError {}

impl From<ReadError> for SnapshotFileError {
    fn from(read_error: ReadError) -> SnapshotFileError {
        SnapshotFileError::Read(read_error)
    }
}

impl From<EngineError> for SnapshotFileError {
    fn from(engine_error: EngineError) -> SnapshotFileError {
        SnapshotFileError::Store(engine_error)
    }
}

impl SnapshotFile {
    /// Checks the file at `path` against `anchor` on `thread_count` threads, as
    /// [`verify_snapshot`](crate::verify_snapshot) does on one. Each part of the file is given to a
    /// visitor of its own, made by `new_visitor`: a chance to count something of every coin without
    /// reading them all again. What the visitors saw means nothing if the file is refused.
    ///
    /// # Errors
    ///
    /// The first [`VerifyError`] found, in the order of the file.
    pub fn verify<Visitor: FnMut(&SnapshotCoin)>(
        path: &Path,
        anchor: &SnapshotAnchor,
        thread_count: NonZeroUsize,
        new_visitor: &(dyn Fn() -> Visitor + Sync),
    ) -> Result<SnapshotFile, VerifyError> {
        SnapshotFile::verify_in_parts_of(
            CHECKED_PART_BYTES,
            path,
            anchor,
            thread_count,
            new_visitor,
        )
    }

    fn verify_in_parts_of<Visitor: FnMut(&SnapshotCoin)>(
        part_bytes: u64,
        path: &Path,
        anchor: &SnapshotAnchor,
        thread_count: NonZeroUsize,
        new_visitor: &(dyn Fn() -> Visitor + Sync),
    ) -> Result<SnapshotFile, VerifyError> {
        let reader = SnapshotReader::open(open_at(path, 0)?)?;
        let metadata = *reader.metadata();
        check_metadata(&metadata, anchor)?;
        let mut finder = PartFinder::new(reader);
        let mut file = SnapshotFile {
            path: path.to_path_buf(),
            metadata,
            parts: Vec::new(),
        };
        let mut hasher = SetHasher::new();
        let mut parts = Vec::new();
        let mut added = Ok(());
        let check_part = |part: SnapshotPart| {
            let checked = file.check_part(&part, anchor.base_height(), &mut new_visitor())?;
            Ok::<_, VerifyError>((part, checked))
        };
        // Broken only by a part the hasher refuses, which `added` keeps.
        let _checked = make_in_order(
            thread_count,
            &mut || finder.next_part(part_bytes),
            &check_part,
            &mut |(part, checked)| {
                parts.push(part);
                added = hasher.add_part(&checked);
                if added.is_err() {
                    return ControlFlow::Break(());
                }
                ControlFlow::Continue(())
            },
        )?;
        added?;
        check_hash(hasher, anchor)?;
        file.parts = parts;
        Ok(file)
    }

    /// The metadata of the snapshot.
    #[must_use]
    pub fn metadata(&self) -> &SnapshotMetadata {
        &self.metadata
    }

    /// The same file in larger parts, of `part_bytes` or a little more.
    #[must_use]
    pub fn in_parts_of(self, part_bytes: u64) -> SnapshotFile {
        let mut parts: Vec<SnapshotPart> = Vec::new();
        for part in self.parts {
            match parts.last_mut() {
                Some(larger) if larger.size_bytes < part_bytes => {
                    larger.size_bytes = larger.size_bytes.saturating_add(part.size_bytes);
                    larger.coin_count = larger.coin_count.saturating_add(part.coin_count);
                }
                Some(_) | None => parts.push(part),
            }
        }
        SnapshotFile { parts, ..self }
    }

    fn reader_of(&self, part: &SnapshotPart) -> Result<SnapshotReader<io::Take<File>>, ReadError> {
        let source = open_at(&self.path, part.offset_bytes)?.take(part.size_bytes);
        Ok(SnapshotReader::of_part(part, source, self.metadata))
    }

    /// The coins of `part` judged, given to `visitor`, and made ready for the hash of the set.
    fn check_part(
        &self,
        part: &SnapshotPart,
        base_height: u32,
        visitor: &mut impl FnMut(&SnapshotCoin),
    ) -> Result<SetPart, VerifyError> {
        let mut checker = ContentChecker::going_on_after(part.previous.as_ref(), base_height);
        let mut hashed = SetPart::new();
        let reader = self.reader_of(part)?;
        for_each_coin_by_number::<VerifyError>(
            reader,
            &mut |coin| {
                checker.check(coin)?;
                visitor(coin);
                Ok(())
            },
            &mut |coin| Ok(hashed.add(&coin.outpoint, &coin.coin)?),
        )?;
        Ok(hashed)
    }
}

impl SetInParts for SnapshotFile {
    type Failure = SnapshotFileError;

    fn part_count(&self) -> usize {
        self.parts.len()
    }

    fn read_part(
        &self,
        position: usize,
        visit: &mut dyn FnMut(&OutPoint, &Coin) -> Result<(), EngineError>,
    ) -> Result<(), SnapshotFileError> {
        let Some(part) = self.parts.get(position) else {
            return Ok(());
        };
        for_each_coin_by_number(self.reader_of(part)?, &mut |_coin| Ok(()), &mut |coin| {
            Ok(visit(&coin.outpoint, &coin.coin)?)
        })
    }
}

/// The file at `path`, at `offset_bytes`.
fn open_at(path: &Path, offset_bytes: u64) -> Result<File, ReadError> {
    let opened = File::open(path).and_then(|mut file| {
        file.seek(SeekFrom::Start(offset_bytes))?;
        Ok(file)
    });
    opened.map_err(|error| ReadError::SourceFailed {
        offset_bytes,
        description: error.to_string(),
    })
}

/// Gives every coin of `reader` to `judge` as the file has it, then, once its transaction is whole,
/// to `visit`: the outputs of a transaction by number, the order of a store and of the hash.
fn for_each_coin_by_number<Failure: From<ReadError>>(
    mut reader: SnapshotReader<impl Read>,
    judge: &mut dyn FnMut(&SnapshotCoin) -> Result<(), Failure>,
    visit: &mut dyn FnMut(&SnapshotCoin) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let mut transaction = TransactionCoins::default();
    let mut coin = SnapshotCoin::empty();
    while reader.read_coin(&mut coin)? == ReadProgress::CoinRead {
        judge(&coin)?;
        if transaction.is_another(&coin.outpoint) {
            transaction.give_by_number(visit)?;
        }
        transaction.take(&mut coin);
    }
    transaction.give_by_number(visit)
}

/// The coins of the transaction being read.
#[derive(Default)]
struct TransactionCoins {
    coins: Vec<SnapshotCoin>,
    /// Coins given, whose scripts' buffers serve again.
    spare: Vec<SnapshotCoin>,
}

impl TransactionCoins {
    fn is_another(&self, outpoint: &OutPoint) -> bool {
        let first = self.coins.first();
        first.is_some_and(|coin| coin.outpoint.txid != outpoint.txid)
    }

    /// Keeps `coin`, and leaves a spare one in its place.
    fn take(&mut self, coin: &mut SnapshotCoin) {
        let spare = self.spare.pop().unwrap_or_else(SnapshotCoin::empty);
        self.coins.push(mem::replace(coin, spare));
    }

    fn give_by_number<Failure>(
        &mut self,
        visit: &mut dyn FnMut(&SnapshotCoin) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        self.coins.sort_by_key(|coin| coin.outpoint.output_index);
        for coin in &self.coins {
            visit(coin)?;
        }
        self.spare.append(&mut self.coins);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::indexing_slicing,
        reason = "helpers of the tests: a failure is the test failure, with its location"
    )]

    use std::fs;
    use std::num::NonZeroUsize;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    use bitcoin2050_consensus::Network;
    use bitcoin2050_primitives::BlockHash;
    use bitcoin2050_utxo_store::SetInParts;

    use super::{SnapshotFile, SnapshotFileError};
    use crate::anchor::SnapshotAnchor;
    use crate::reader::ReadError;
    use crate::set_hash::{SetHasher, SetPart, UtxoSetHash};
    use crate::snapshot_coin::SnapshotCoin;
    use crate::verify::{VerifyError, verify_snapshot};

    /// Parts of a few coins: a snapshot of 150 KB makes hundreds.
    const PART_BYTES: u64 = 400;
    const SEVERAL_THREADS: NonZeroUsize = NonZeroUsize::new(4).unwrap();
    /// One byte in this many is changed, in turn.
    const CHANGED_BYTE_STEP: usize = 2_003;

    /// The snapshot a node wrote, in a file of its own that a test may change.
    struct SnapshotCopy(PathBuf);

    impl SnapshotCopy {
        fn new() -> SnapshotCopy {
            static NEXT_NUMBER: AtomicUsize = AtomicUsize::new(0);
            let number = NEXT_NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("snapshot-file-{}-{number}", std::process::id());
            let copy = SnapshotCopy(crate::test_folders::own_folder().join(name));
            copy.hold(&original());
            copy
        }

        fn hold(&self, bytes: &[u8]) {
            fs::write(&self.0, bytes).unwrap();
        }
    }

    impl Drop for SnapshotCopy {
        fn drop(&mut self) {
            let _was_removed = fs::remove_file(&self.0).is_ok();
        }
    }

    fn original() -> Vec<u8> {
        fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/regtest-114.dat")).unwrap()
    }

    fn anchor() -> SnapshotAnchor {
        let base_hash = "552b2a9fbb00b5ddd353bda64b905adaff60ae37ccbf5587cf9a6e19a0607e82";
        let set_hash = "8745328347f9286e0ae0267cd38503a34115d2c325d5754bd111a6d3453a84ed";
        SnapshotAnchor::from_trusted_values(
            Network::Regtest,
            114,
            base_hash.parse::<BlockHash>().unwrap(),
            UtxoSetHash::from_display_hex(set_hash).unwrap(),
        )
    }

    fn verified_in_small_parts(path: &Path) -> Result<SnapshotFile, VerifyError> {
        let ignore = || |_coin: &SnapshotCoin| {};
        SnapshotFile::verify_in_parts_of(PART_BYTES, path, &anchor(), SEVERAL_THREADS, &ignore)
    }

    #[test]
    fn passing_every_coin_of_a_file_is_checked_and_visited_once() {
        let copy = SnapshotCopy::new();
        let visited = AtomicU64::new(0);
        let count_coin = || {
            |_coin: &SnapshotCoin| {
                visited.fetch_add(1, Ordering::Relaxed);
            }
        };
        let file = SnapshotFile::verify_in_parts_of(
            PART_BYTES,
            &copy.0,
            &anchor(),
            SEVERAL_THREADS,
            &count_coin,
        )
        .unwrap();
        assert!(file.parts.len() > 2, "{} parts", file.parts.len());
        assert_eq!(visited.into_inner(), file.metadata().coin_count);
    }

    /// Whatever is wrong in a file, and wherever, the threads find what one alone finds first.
    #[test]
    fn breaking_a_changed_file_is_refused_as_on_one_thread() {
        let copy = SnapshotCopy::new();
        let bytes = original();
        let mut changed_files = vec![[bytes.as_slice(), &[0]].concat()];
        for position in (0..bytes.len()).step_by(CHANGED_BYTE_STEP) {
            let mut changed = bytes.clone();
            changed[position] ^= 0x81;
            changed_files.push(changed);
            changed_files.push(bytes[..position].to_vec());
        }
        for changed in changed_files {
            copy.hold(&changed);
            let on_one_thread = verify_snapshot(changed.as_slice(), &anchor()).unwrap_err();
            let in_parts = verified_in_small_parts(&copy.0).unwrap_err();
            assert_eq!(in_parts, on_one_thread);
        }
    }

    /// The same transactions moved: the order is checked across the cuts as within a part.
    #[test]
    fn breaking_transactions_out_of_order_are_refused_as_on_one_thread() {
        let copy = SnapshotCopy::new();
        let bytes = original();
        let file = verified_in_small_parts(&copy.0).unwrap();
        let start = |position: usize| usize::try_from(file.parts[position].offset_bytes).unwrap();
        let swapped = [
            &bytes[..start(1)],
            &bytes[start(2)..start(3)],
            &bytes[start(1)..start(2)],
            &bytes[start(3)..],
        ]
        .concat();
        copy.hold(&swapped);
        let on_one_thread = verify_snapshot(swapped.as_slice(), &anchor()).unwrap_err();
        assert!(matches!(on_one_thread, VerifyError::Content(_)));
        assert_eq!(verified_in_small_parts(&copy.0).unwrap_err(), on_one_thread);
    }

    #[test]
    fn breaking_a_file_that_is_not_there_says_so() {
        let refusal = verified_in_small_parts(Path::new("no-such-snapshot")).unwrap_err();
        assert!(matches!(
            refusal,
            VerifyError::Read(ReadError::SourceFailed {
                offset_bytes: 0,
                ..
            })
        ));
    }

    #[test]
    fn breaking_a_file_cut_after_its_check_is_no_longer_read() {
        let copy = SnapshotCopy::new();
        let file = verified_in_small_parts(&copy.0).unwrap();
        let bytes = original();
        copy.hold(&bytes[..bytes.len() - 1]);
        let last_part = file.part_count() - 1;
        let refusal = file.read_part(last_part, &mut |_outpoint, _coin| Ok(()));
        assert!(matches!(
            refusal,
            Err(SnapshotFileError::Read(ReadError::UnexpectedEnd { .. }))
        ));
    }

    /// The coins of every part, in order.
    fn coins_of(file: &SnapshotFile) -> Vec<SnapshotCoin> {
        let mut coins = Vec::new();
        for position in 0..file.part_count() {
            file.read_part(position, &mut |outpoint, coin| {
                coins.push(SnapshotCoin {
                    outpoint: *outpoint,
                    coin: coin.clone(),
                });
                Ok(())
            })
            .unwrap();
        }
        coins
    }

    #[test]
    fn neutral_the_size_of_the_parts_changes_no_coin() {
        let copy = SnapshotCopy::new();
        let small = verified_in_small_parts(&copy.0).unwrap();
        let larger = small.clone().in_parts_of(10 * PART_BYTES);
        let whole = small.clone().in_parts_of(u64::MAX);
        assert!(small.part_count() > 5 * larger.part_count());
        assert_eq!(whole.part_count(), 1);
        let coins = coins_of(&small);
        assert_eq!(coins_of(&larger), coins);
        assert_eq!(coins_of(&whole), coins);
    }

    /// A part grows until it has the size asked for, and no further: larger ones would leave threads
    /// without work, and take more memory.
    #[test]
    fn neutral_a_part_that_has_the_size_asked_for_grows_no_more() {
        let copy = SnapshotCopy::new();
        let small = verified_in_small_parts(&copy.0).unwrap();
        let first = small.parts[0];
        let largest_bytes = small.parts.iter().map(|part| part.size_bytes).max();

        let same_first = small.clone().in_parts_of(first.size_bytes);
        let larger = small.in_parts_of(10 * PART_BYTES);

        assert_eq!(same_first.parts[0], first);
        let (_, whole_parts) = larger.parts.split_last().unwrap();
        assert!(whole_parts.len() > 1);
        for part in whole_parts {
            assert!(part.size_bytes >= 10 * PART_BYTES);
            assert!(part.size_bytes < 10 * PART_BYTES + largest_bytes.unwrap());
        }
    }

    #[test]
    fn inverse_the_coins_read_back_have_the_hash_of_the_file() {
        let copy = SnapshotCopy::new();
        let mut read_back = SetPart::new();
        for coin in coins_of(&verified_in_small_parts(&copy.0).unwrap()) {
            read_back.add(&coin.outpoint, &coin.coin).unwrap();
        }
        let mut hasher = SetHasher::new();
        hasher.add_part(&read_back).unwrap();
        assert_eq!(hasher.finish().unwrap(), anchor().hash_serialized());
    }

    #[test]
    fn derived_no_part_cuts_a_transaction() {
        let copy = SnapshotCopy::new();
        let file = verified_in_small_parts(&copy.0).unwrap();
        let mut last_txid = None;
        for position in 0..file.part_count() {
            let mut txids = Vec::new();
            file.read_part(position, &mut |outpoint, _coin| {
                txids.push(outpoint.txid);
                Ok(())
            })
            .unwrap();
            assert_ne!(txids.first().copied(), last_txid);
            last_txid = txids.last().copied();
        }
    }
}
