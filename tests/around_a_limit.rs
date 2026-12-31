// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Files made to go around a limit: transactions without a coin, a source that fails once, a part of
//! a set that is gone on with, and the anchors of every network against the table of the nodes.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "test helpers: a failing unwrap, index or panic is the test failure, with its location"
)]

mod support;

use std::cell::Cell;
use std::io::{self, Read};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Mutex;

use bitcoin2050_primitives::write_compact_size;
use bitcoin2050_snapshot::{
    Coin, MetadataError, Network, OutPoint, ReadError, ReadProgress, SetHasher, SetPart,
    SnapshotAnchor, SnapshotCoin, SnapshotFile, SnapshotReader, UtxoSetHash, VerifyError,
    pinned_anchors, verify_snapshot,
};
use support::second_reader::read_as_nodes_do;
use support::{
    FIRST, SECOND, SnapshotBytes, TestDirectory, crafted_anchor, independent_hash, plain_coin,
    read_all, wrong_hash,
};

const OP_TRUE: u8 = 0x51;
/// What a thread checks at once.
const CHECKED_PART_BYTES: usize = 4 << 20;
/// A txid and a count of zero.
const EMPTY_GROUP: [u8; 33] = [0; 33];

/// Transactions of one coin each, whose script has `script_bytes` bytes.
struct CraftedCoins {
    coin_count: u32,
    script_bytes: usize,
}

impl CraftedCoins {
    /// The bytes of coin `number`, with its transaction.
    fn encoded(&self, number: u32) -> Vec<u8> {
        let mut bytes = number.to_be_bytes().to_vec();
        bytes.resize(32, 0);
        // One coin, the output 0, height 100, one bitcoin, then the size of the script plus six.
        bytes.extend([1, 0, 0x80, 0x48, 0x09]);
        bytes.extend(var_int(u64::try_from(self.script_bytes + 6).unwrap()));
        bytes.resize(bytes.len() + self.script_bytes, OP_TRUE);
        bytes
    }

    /// The file of these coins, `empty_groups_before` giving how many transactions without a coin come
    /// before each.
    fn file(&self, empty_groups_before: impl Fn(u32) -> u32) -> Vec<u8> {
        let mut file = SnapshotBytes::with_coin_count(u64::from(self.coin_count)).bytes;
        for number in 0..self.coin_count {
            for _ in 0..empty_groups_before(number) {
                file.extend(EMPTY_GROUP);
            }
            file.extend(self.encoded(number));
        }
        file
    }
}

/// The variable-length integer of the files of nodes.
fn var_int(value: u64) -> Vec<u8> {
    let mut groups = vec![u8::try_from(value & 0x7f).unwrap()];
    let mut remaining = value;
    while remaining > 0x7f {
        remaining = (remaining >> 7) - 1;
        groups.push(u8::try_from(remaining & 0x7f).unwrap() | 0x80);
    }
    groups.reverse();
    groups
}

fn held_in(directory: &TestDirectory, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(directory.path()).unwrap();
    let path = directory.path().join("utxo.dat");
    std::fs::write(&path, bytes).unwrap();
    path
}

fn hash_of(bytes: &[u8]) -> UtxoSetHash {
    independent_hash(&read_all(bytes).unwrap())
}

/// One more transaction without a coin than coins, most of them before the first coin, the others before
/// the last: whoever counts them again at each part never sees one too many.
fn one_empty_group_too_many(coins: &CraftedCoins) -> impl Fn(u32) -> u32 {
    let first_ones = coins.coin_count - 10;
    let last_number = coins.coin_count - 1;
    move |number| match number {
        0 => first_ones,
        _ if number == last_number => 11,
        _ => 0,
    }
}

/// Refused by several threads as by one, with the same error.
#[test]
fn breaking_a_transaction_without_a_coin_too_many_is_refused_by_several_threads_too() {
    let coins = CraftedCoins {
        coin_count: 150_000,
        script_bytes: 22,
    };
    let anchor = crafted_anchor(hash_of(&coins.file(|_| 0)));
    let bytes = coins.file(one_empty_group_too_many(&coins));
    let directory = TestDirectory::new("one-too-many");
    let path = held_in(&directory, &bytes);
    let ignore_coins = || |_coin: &SnapshotCoin| {};

    let by_one = verify_snapshot(bytes.as_slice(), &anchor).unwrap_err();
    let by_several =
        SnapshotFile::verify(&path, &anchor, NonZeroUsize::new(3).unwrap(), &ignore_coins);

    assert!(
        matches!(
            by_one,
            VerifyError::Read(ReadError::TooManyEmptyGroups { .. })
        ),
        "{by_one}"
    );
    assert_eq!(by_several.map(|_file| ()).unwrap_err(), by_one);
}

/// Adds the bytes of the coins that one part gave to those of the others, once it is over.
struct BytesOfOnePart<'all> {
    bytes: usize,
    of_every_part: &'all Mutex<Vec<usize>>,
}

impl BytesOfOnePart<'_> {
    fn count(&mut self, coin: &SnapshotCoin) {
        self.bytes += coin.coin.script_pubkey.len();
    }
}

impl Drop for BytesOfOnePart<'_> {
    fn drop(&mut self) {
        self.of_every_part.lock().unwrap().push(self.bytes);
    }
}

/// The memory used does not depend on the size of the file: a thread holds the coins of one part, and a part is four
/// megabytes or a little more.
#[test]
fn breaking_no_part_of_a_hostile_file_holds_all_that_is_left_of_it() {
    let coins = CraftedCoins {
        coin_count: 6_000,
        script_bytes: 10_000,
    };
    // One too many in the second part, and nearly all of them before: the parts end there.
    let first_ones = coins.coin_count - 10;
    let bytes = coins.file(|number| match number {
        0 => first_ones,
        500 => 11,
        _ => 0,
    });
    let directory = TestDirectory::new("one-large-part");
    let path = held_in(&directory, &bytes);
    let of_every_part = Mutex::new(Vec::new());
    let count_bytes = || {
        let mut part = BytesOfOnePart {
            bytes: 0,
            of_every_part: &of_every_part,
        };
        move |coin: &SnapshotCoin| part.count(coin)
    };

    let refused = SnapshotFile::verify(
        &path,
        &crafted_anchor(wrong_hash()),
        NonZeroUsize::new(2).unwrap(),
        &count_bytes,
    );

    let refusal = refused.map(|_file| ()).unwrap_err();
    assert!(
        matches!(
            refusal,
            VerifyError::Read(ReadError::TooManyEmptyGroups { .. })
        ),
        "{refusal}"
    );
    let largest = of_every_part.into_inner().unwrap().into_iter().max();
    let largest = largest.unwrap();
    assert!(
        largest < 2 * CHECKED_PART_BYTES,
        "one part held {largest} bytes of the {} of the file",
        bytes.len()
    );
}

/// Counts what is asked of an endless source.
struct CountedZeros<'count> {
    header: &'count [u8],
    given: &'count Cell<usize>,
    most_bytes: usize,
}

impl Read for CountedZeros<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.given.get() >= self.most_bytes {
            return Ok(0);
        }
        let from_header = self.header.read(buffer)?;
        if from_header > 0 {
            return Ok(from_header);
        }
        buffer.fill(0);
        self.given.set(self.given.get() + buffer.len());
        Ok(buffer.len())
    }
}

/// The limit on the transactions without a coin is the number of coins announced, which comes from the
/// file: one that announces as many as 64 bits hold is read for ever again.
#[test]
fn breaking_zeros_without_an_end_are_refused_at_once_whatever_the_file_announces() {
    const MOST_BYTES: usize = 256 << 20;
    let header = SnapshotBytes::with_coin_count(u64::MAX).bytes;
    let given = Cell::new(0);
    let zeros = CountedZeros {
        header: &header,
        given: &given,
        most_bytes: MOST_BYTES,
    };

    let refused = read_all(zeros).unwrap_err();

    assert!(
        given.get() < MOST_BYTES / 4,
        "{} bytes of zeros read before: {refused}",
        given.get()
    );
}

/// What nodes read and this reader refuses: an amount above 21 million coins, and more transactions without a coin than coins. The documentation
/// says both, and nothing else.
#[test]
fn derived_a_file_that_nodes_read_is_refused_for_two_reasons_that_are_told() {
    let one_too_many = SnapshotBytes::with_coin_count(1)
        .group(0x98, 0)
        .group(0x99, 0)
        .group(0xaa, 1)
        .coin(0, &plain_coin(&[OP_TRUE]))
        .bytes;
    assert!(read_as_nodes_do(&one_too_many).is_some());

    let refused = read_all(one_too_many.as_slice()).unwrap_err();

    let expected = ReadError::TooManyEmptyGroups {
        offset_bytes: 84,
        coin_count: 1,
    };
    assert_eq!(refused, expected);
    let readme = include_str!("../README.md");
    assert!(readme.contains("an amount above 21 million coins, however it is written, and an endless line of transactions without a coin"));
}

/// As many transactions without a coin as coins, and no more than the most: each is gone past.
#[test]
fn inverse_as_many_transactions_without_a_coin_as_coins_are_gone_past() {
    let file = SnapshotBytes::with_coin_count(1)
        .group(0x99, 0)
        .group(0xaa, 1)
        .coin(0, &plain_coin(&[OP_TRUE]))
        .bytes;

    assert_eq!(read_all(file.as_slice()).ok(), read_as_nodes_do(&file));
}

/// A reader that failed says so again, and gives no other coin.
#[test]
fn neutral_a_reader_that_failed_gives_the_same_error_again() {
    let mut file = SnapshotBytes::with_coin_count(2)
        .group(0xaa, 1)
        .coin(0, &plain_coin(&[OP_TRUE]))
        .bytes;
    file.extend([0xbb; 10]);
    let mut reader = SnapshotReader::open(file.as_slice()).unwrap();
    let mut coin = SnapshotCoin::empty();
    assert_eq!(reader.read_coin(&mut coin), Ok(ReadProgress::CoinRead));

    let first = reader.read_coin(&mut coin);

    assert!(matches!(first, Err(ReadError::UnexpectedEnd { .. })));
    assert_eq!(reader.read_coin(&mut coin), first);
}

/// Gives its bytes, but fails once before the byte at `fails_at`.
struct FailsOnce<'bytes> {
    bytes: &'bytes [u8],
    position: usize,
    fails_at: usize,
    has_failed: bool,
}

impl Read for FailsOnce<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.position == self.fails_at && !self.has_failed {
            self.has_failed = true;
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        let end = if self.has_failed {
            self.bytes.len()
        } else {
            self.fails_at
        };
        let given = (&self.bytes[self.position..end]).read(buffer)?;
        self.position += given;
        Ok(given)
    }
}

/// A source that fails in the middle of a script, on a slow disk for instance, and whose program tries
/// again: the coin is given whole, or never. What follows is not read as if it began a coin.
#[test]
fn breaking_a_coin_cut_by_a_failure_of_the_source_is_never_given_as_another() {
    // The end of the script reads as a coin of its own: output 5, height 100, one bitcoin, one byte.
    let false_coin = [5, 0x80, 0x48, 0x09, 7, OP_TRUE];
    let mut script = vec![OP_TRUE; 60];
    let script_size = u8::try_from(script.len() + 6).unwrap();
    script[..false_coin.len()].copy_from_slice(&false_coin);
    let mut stored = vec![0x80, 0x48, 0x09, script_size];
    stored.extend(&script);
    let file = SnapshotBytes::with_coin_count(1)
        .group(0xaa, 1)
        .coin(0, &stored)
        .bytes;
    let true_coins = read_all(file.as_slice()).unwrap();
    let source = FailsOnce {
        bytes: &file,
        position: 0,
        fails_at: file.len() - 30,
        has_failed: false,
    };
    let mut reader = SnapshotReader::open(source).unwrap();
    let mut coin = SnapshotCoin::empty();

    let first_try = reader.read_coin(&mut coin);
    let second_try = reader.read_coin(&mut coin);

    assert!(matches!(first_try, Err(ReadError::SourceFailed { .. })));
    if second_try == Ok(ReadProgress::CoinRead) {
        assert_eq!(coin, true_coins[0]);
    }
}

fn coin_at(txid_byte: u8, output_index: u32) -> SnapshotCoin {
    SnapshotCoin {
        outpoint: OutPoint {
            txid: [txid_byte; 32],
            output_index,
        },
        coin: Coin {
            height: 1,
            is_coinbase: false,
            amount_sats: u64::from(output_index),
            script_pubkey: vec![OP_TRUE].into(),
        },
    }
}

/// A part holds whole transactions. The hasher refuses a second part that goes on with the last one of
/// the first; a coin added by itself must be refused too, or put in its place: never hashed wrongly.
#[test]
fn breaking_a_coin_that_goes_on_with_the_transaction_of_a_part_gives_no_wrong_hash() {
    let coins = [coin_at(7, 16_512), coin_at(7, 300)];
    let mut part = SetPart::new();
    part.add(&coins[0].outpoint, &coins[0].coin).unwrap();
    let mut hasher = SetHasher::new();
    hasher.add_part(&part).unwrap();

    if hasher.add(&coins[1]).is_ok() {
        assert_eq!(hasher.finish().unwrap(), independent_hash(&coins));
    }
}

/// Nodes look at the first five bytes first: a file of another kind, however short, is said to be none.
#[test]
fn breaking_a_short_file_of_another_kind_is_no_snapshot() {
    let refused = SnapshotReader::open(&b"PK\x03\x04\x14\x00\x00\x00"[..]).map(|_reader| ());

    let expected = MetadataError::BadMagic {
        found: *b"PK\x03\x04\x14",
    };
    assert_eq!(refused, Err(ReadError::Metadata(expected)));
}

/// The table of the nodes, version 32.1: height, hash of the set, transactions, block.
type PinnedRow = (u32, &'static str, u64, &'static str);

const OF_MAINNET: [PinnedRow; 5] = [
    (
        840_000,
        "a2a5521b1b5ab65f67818e5e8eccabb7171a517f9e2382208f77687310768f96",
        991_032_194,
        "0000000000000000000320283a032748cef8227873ff4872689bf23f1cda83a5",
    ),
    (
        880_000,
        "dbd190983eaf433ef7c15f78a278ae42c00ef52e0fd2a54953782175fbadcea9",
        1_145_604_538,
        "000000000000000000010b17283c3c400507969a9c2afd1dcf2082ec5cca2880",
    ),
    (
        910_000,
        "4daf8a17b4902498c5787966a2b51c613acdab5df5db73f196fa59a4da2f1568",
        1_226_586_151,
        "0000000000000000000108970acb9522ffd516eae17acddcb1bd16469194a821",
    ),
    (
        935_000,
        "e4b90ef9eae834f56c4b64d2d50143cee10ad87994c614d7d04125e2a6025050",
        1_305_397_408,
        "0000000000000000000147034958af1652b2b91bba607beacc5e72a56f0fb5ee",
    ),
    (
        965_000,
        "4a8d794337118c0c615b574f817c7306c687584a537184b8d233df42bf477ec2",
        1_429_611_231,
        "00000000000000000001595977e6000ce56129f5c9b4073e31ccc30b90b97da9",
    ),
];

const OF_TESTNET4: [PinnedRow; 3] = [
    (
        90_000,
        "784fb5e98241de66fdd429f4392155c9e7db5c017148e66e8fdbc95746f8b9b5",
        11_347_043,
        "0000000002ebe8bcda020e0dd6ccfbdfac531d2f6a81457191b99fc2df2dbe3b",
    ),
    (
        120_000,
        "10b05d05ad468d0971162e1b222a4aa66caca89da2bb2a93f8f37fb29c4794b0",
        14_141_057,
        "000000000bd2317e51b3c5794981c35ba894ce27d3e772d5c39ecd9cbce01dc8",
    ),
    (
        150_000,
        "ca068cae50679d7c947454bbe4f0e6aeec1fbe2c6c2735a08bb988623649f950",
        14_810_011,
        "0000000000d9877342754dea8ec1eb24631517d38e3443c370465ee53a8b7434",
    ),
];

const OF_REGTEST: [PinnedRow; 3] = [
    (
        110,
        "86e9a1205b418b16dde3a18a78c730e30137e28466bda5dbf6b33ab8fc05447c",
        111,
        "135eec25a6fb277884e5824e7aa7d052c4868161c99a5122170b5266f86c273d",
    ),
    (
        200,
        "17dcc016d188d16068907cdeb38b75691a118d43053b8cd6a25969419381d13a",
        201,
        "385901ccbd69dff6bbd00065d01fb8a9e464dede7cfe0372443884f9b1dcf6b9",
    ),
    (
        299,
        "106b2c56233e378a824cf0d5ff2be42ed32c72f1605c9be288d00942908a40ac",
        334,
        "0c552ced4721c249a389eb9b08cb8da261cd46f0e7b5f9d064d48f3113406853",
    ),
];

/// The signet that everybody shares has three snapshots in the table of the nodes.
const OF_SIGNET: [PinnedRow; 3] = [
    (
        160_000,
        "fe0a44309b74d6b5883d246cb419c6221bcccf0b308c9b59b7d70783dbdf928a",
        2_289_496,
        "0000003ca3c99aff040f2563c2ad8f8ec88bd0fd6b8f0895cfaf1ef90353a62c",
    ),
    (
        290_000,
        "97267e000b4b876800167e71b9123f1529d13b14308abec2888bbd2160d14545",
        28_547_497,
        "0000000577f2741bb30cd9d39d6d71b023afbeb9764f6260786a97969d5c9ac0",
    ),
    (
        320_000,
        "1aaf72ecb376cc16957fbb8d5d406bfd6e3165510e2fc83879b6d14cd20b4462",
        32_079_110,
        "0000000740ae66b284da84387dcfa14d7b1385b0bad482005ba4e770ea6c4b95",
    ),
];

type ShownRow = (u32, String, Option<u64>, String);

fn shown(anchors: &[SnapshotAnchor]) -> Vec<ShownRow> {
    let rows = anchors.iter().map(|anchor| {
        (
            anchor.base_height(),
            anchor.hash_serialized().to_string(),
            anchor.chain_transaction_count(),
            anchor.base_block_hash().to_string(),
        )
    });
    rows.collect()
}

fn expected(rows: &[PinnedRow]) -> Vec<ShownRow> {
    let rows = rows.iter().map(|(height, set_hash, count, block_hash)| {
        (
            *height,
            (*set_hash).to_owned(),
            Some(*count),
            (*block_hash).to_owned(),
        )
    });
    rows.collect()
}

/// Every line of the tables, and not only the last of each: a wrong digit refuses a true snapshot.
#[test]
fn passing_every_pinned_anchor_is_the_one_of_the_nodes() {
    for (network, rows) in [
        (Network::Mainnet, OF_MAINNET.as_slice()),
        (Network::Testnet4, OF_TESTNET4.as_slice()),
        (Network::Regtest, OF_REGTEST.as_slice()),
    ] {
        assert_eq!(
            shown(pinned_anchors(network)),
            expected(rows),
            "{network:?}"
        );
    }
}

/// The anchors that nodes accept are in `pinned_anchors`, those of signet too.
#[test]
fn passing_the_anchors_of_signet_are_known_too() {
    assert_eq!(shown(pinned_anchors(Network::Signet)), expected(&OF_SIGNET));
}

/// The compact sizes of the crafted files are those of the format.
#[test]
fn derived_the_crafted_files_are_read_whole() {
    let coins = CraftedCoins {
        coin_count: 3,
        script_bytes: 300,
    };
    let read = read_all(coins.file(|number| number % 2).as_slice()).unwrap();
    let mut count = Vec::new();
    write_compact_size(&mut count, 1);
    assert_eq!(count, [1]);
    assert_eq!(read.len(), 3);
    assert!(read.iter().all(|coin| coin.coin.script_pubkey.len() == 300));
}

/// What several threads answer of `bytes`, against `anchor`.
fn verdict_of_several(bytes: &[u8], anchor: &SnapshotAnchor) -> Result<(), VerifyError> {
    let directory = TestDirectory::new("several");
    let path = held_in(&directory, bytes);
    let ignore_coins = || |_coin: &SnapshotCoin| {};
    SnapshotFile::verify(&path, anchor, NonZeroUsize::new(3).unwrap(), &ignore_coins)
        .map(|_file| ())
}

/// A file of another network, of another block, or with a coin after its block: each is refused by several
/// threads as by one, before the hash is looked at.
#[test]
fn breaking_several_threads_refuse_what_the_anchor_does_not_name() {
    let true_file = FIRST.bytes();
    let first = FIRST.anchor();
    let of_another_network = SnapshotAnchor::from_trusted_values(
        Network::Testnet4,
        first.base_height(),
        first.base_block_hash(),
        first.hash_serialized(),
    );
    let of_another_block = SnapshotAnchor::from_trusted_values(
        Network::Regtest,
        first.base_height(),
        SECOND.anchor().base_block_hash(),
        first.hash_serialized(),
    );
    let one_block_lower = SnapshotAnchor::from_trusted_values(
        Network::Regtest,
        first.base_height() - 1,
        first.base_block_hash(),
        first.hash_serialized(),
    );
    assert_eq!(verdict_of_several(&true_file, &first), Ok(()));
    for anchor in [of_another_network, of_another_block, one_block_lower] {
        let by_one = verify_snapshot(true_file.as_slice(), &anchor).map(|_verified| ());
        assert!(!matches!(
            by_one,
            Ok(()) | Err(VerifyError::HashMismatch { .. })
        ));
        assert_eq!(verdict_of_several(&true_file, &anchor), by_one);
    }
}

/// A transaction whose outputs are not in the same order in the file and in the hash, then a part: the outputs are
/// put back by number before the part is hashed.
#[test]
fn inverse_a_part_after_outputs_out_of_their_numbers_gives_the_hash_of_the_set() {
    let coins = [coin_at(7, 16_512), coin_at(7, 300), coin_at(8, 0)];
    let mut part = SetPart::new();
    part.add(&coins[2].outpoint, &coins[2].coin).unwrap();
    let mut hasher = SetHasher::new();
    hasher.add(&coins[0]).unwrap();
    hasher.add(&coins[1]).unwrap();
    hasher.add_part(&part).unwrap();
    assert_eq!(hasher.finish().unwrap(), independent_hash(&coins));
}
