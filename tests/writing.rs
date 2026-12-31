// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the writer takes, the reader gives back; what no reader takes is not written, and the hash
//! refuses what it could not tell from another coin.

use std::io;

use bitcoin2050_primitives::BlockHash;
use bitcoin2050_snapshot::{
    Coin, ContentError, ExportError, MAX_OUTPUTS_PER_TRANSACTION, Network, OutPoint, ReadProgress,
    SetHashError, SetHasher, SnapshotCoin, SnapshotMetadata, SnapshotReader, SnapshotWriter,
    write_sorted_snapshot,
};

const MAX_MONEY_SATS: u64 = 21_000_000 * 100_000_000;
const MAX_HEIGHT: u32 = (1 << 31) - 1;

fn metadata(coin_count: u64) -> SnapshotMetadata {
    SnapshotMetadata {
        network: Network::Regtest,
        base_block_hash: BlockHash::default(),
        coin_count,
    }
}

fn outpoint(output_index: u32) -> OutPoint {
    OutPoint {
        txid: [7; 32],
        output_index,
    }
}

fn plain_coin() -> Coin {
    Coin {
        height: 1,
        is_coinbase: false,
        amount_sats: 1,
        script_pubkey: vec![0x51].into(),
    }
}

fn coin_at(output_index: u32, coin: Coin) -> SnapshotCoin {
    SnapshotCoin {
        outpoint: outpoint(output_index),
        coin,
    }
}

fn last_possible_output() -> u32 {
    u32::try_from(MAX_OUTPUTS_PER_TRANSACTION - 1).unwrap()
}

/// Every field at its largest: written, then read back the same.
#[test]
fn inverse_the_largest_coin_the_writer_takes_reads_back() {
    let largest = coin_at(
        last_possible_output(),
        Coin {
            height: MAX_HEIGHT,
            is_coinbase: true,
            amount_sats: MAX_MONEY_SATS,
            script_pubkey: vec![0x51; 10_000].into(),
        },
    );
    let file = write_sorted_snapshot(Vec::new(), &metadata(1), &mut [largest.clone()]).unwrap();
    let mut reader = SnapshotReader::open(&file[..]).unwrap();
    let mut read = SnapshotCoin::empty();
    assert_eq!(reader.read_coin(&mut read), Ok(ReadProgress::CoinRead));
    assert_eq!(read, largest);
}

/// Coins that come after the output 1 and that no reader takes, each with the reason.
fn coins_that_no_reader_takes() -> [(OutPoint, Coin, ContentError); 5] {
    let beyond = outpoint(last_possible_output() + 1);
    let next = outpoint(2);
    [
        (
            beyond,
            plain_coin(),
            ContentError::OutputIndexBeyondAnyTransaction { outpoint: beyond },
        ),
        (
            next,
            Coin {
                amount_sats: MAX_MONEY_SATS + 1,
                ..plain_coin()
            },
            ContentError::AmountAboveMaxMoney {
                outpoint: next,
                amount_sats: MAX_MONEY_SATS + 1,
            },
        ),
        (
            next,
            Coin {
                script_pubkey: vec![0x6a].into(),
                ..plain_coin()
            },
            ContentError::UnspendableCoin { outpoint: next },
        ),
        (
            next,
            Coin {
                script_pubkey: vec![0x51; 10_001].into(),
                ..plain_coin()
            },
            ContentError::ScriptTooLong {
                outpoint: next,
                script_bytes: 10_001,
            },
        ),
        (
            outpoint(1),
            plain_coin(),
            ContentError::CoinOutOfDatabaseOrder {
                previous: outpoint(1),
                current: outpoint(1),
            },
        ),
    ]
}

/// Each coin that no reader takes is refused for its reason, and the writer goes on as if it had
/// not been given.
#[test]
fn breaking_what_no_reader_takes_is_not_written() {
    let next = outpoint(2);
    let mut writer = SnapshotWriter::new(Vec::new(), &metadata(2)).unwrap();
    writer.write_coin(&outpoint(1), &plain_coin()).unwrap();
    for (outpoint, coin, reason) in coins_that_no_reader_takes() {
        assert_eq!(
            writer.write_coin(&outpoint, &coin),
            Err(ExportError::CoinRefused(reason))
        );
    }
    let too_high = Coin {
        height: MAX_HEIGHT + 1,
        ..plain_coin()
    };
    assert_eq!(
        writer.write_coin(&next, &too_high),
        Err(ExportError::HeightAboveLimit {
            outpoint: next,
            height: MAX_HEIGHT + 1,
        })
    );
    writer.write_coin(&next, &plain_coin()).unwrap();

    let mut both = [coin_at(1, plain_coin()), coin_at(2, plain_coin())];
    let expected = write_sorted_snapshot(Vec::new(), &metadata(2), &mut both).unwrap();
    assert_eq!(writer.finish().unwrap(), expected);
}

/// The count is written first, before the coins: a file that holds fewer or more could not be read.
#[test]
fn breaking_a_snapshot_with_another_count_than_announced_is_not_finished() {
    for announced in [0, 1, 3] {
        let mut coins = [coin_at(1, plain_coin()), coin_at(2, plain_coin())];
        assert_eq!(
            write_sorted_snapshot(Vec::new(), &metadata(announced), &mut coins),
            Err(ExportError::CoinCountMismatch {
                announced,
                written: 2
            })
        );
    }
}

/// An output with room for `room_bytes`, then full.
#[derive(Debug, PartialEq)]
struct FullAfter {
    room_bytes: usize,
}

impl io::Write for FullAfter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let taken_bytes = buffer.len().min(self.room_bytes);
        self.room_bytes -= taken_bytes;
        Ok(taken_bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.room_bytes == 0 {
            return Err(io::Error::from(io::ErrorKind::StorageFull));
        }
        Ok(())
    }
}

/// A disk that fills at any byte, or when it is told to keep what it took, leaves no snapshot that
/// passes for whole.
#[test]
fn breaking_an_output_that_fills_up_is_reported_wherever_it_does() {
    let written = |room_bytes| {
        let mut coins = [coin_at(1, plain_coin()), coin_at(2, plain_coin())];
        write_sorted_snapshot(FullAfter { room_bytes }, &metadata(2), &mut coins)
    };
    let mut coins = [coin_at(1, plain_coin()), coin_at(2, plain_coin())];
    let whole_bytes = write_sorted_snapshot(Vec::new(), &metadata(2), &mut coins)
        .unwrap()
        .len();

    for room_bytes in 0..=whole_bytes {
        assert!(
            matches!(written(room_bytes), Err(ExportError::OutputFailed { .. })),
            "room for {room_bytes} bytes"
        );
    }
    assert_eq!(written(whole_bytes + 1), Ok(FullAfter { room_bytes: 1 }));
}

/// The scripts of one transaction fit in a block: the coin that passes it is refused, and one that
/// still fits is taken.
#[test]
fn breaking_a_transaction_with_more_scripts_than_a_block_holds_is_not_written() {
    let largest = Coin {
        script_pubkey: vec![0x51; 10_000].into(),
        ..plain_coin()
    };
    let mut writer = SnapshotWriter::new(Vec::new(), &metadata(101)).unwrap();
    for output_index in 0..100 {
        writer
            .write_coin(&outpoint(output_index), &largest)
            .unwrap();
    }
    assert_eq!(
        writer.write_coin(&outpoint(100), &largest),
        Err(ExportError::CoinRefused(
            ContentError::TransactionScriptsAboveBlockSize { txid: [7; 32] }
        ))
    );
    let empty_script = Coin {
        script_pubkey: Vec::new().into(),
        ..plain_coin()
    };
    writer.write_coin(&outpoint(100), &empty_script).unwrap();
    writer.finish().unwrap();
}

#[test]
fn passing_the_highest_height_is_hashed() {
    let highest = coin_at(
        0,
        Coin {
            height: MAX_HEIGHT,
            ..plain_coin()
        },
    );
    let mut hasher = SetHasher::new();
    assert_eq!(hasher.add(&highest), Ok(()));
}

/// Heights have 31 bits in the code of a coin: one bit more is lost, and two sets would share their
/// hash.
#[test]
fn breaking_a_height_of_32_bits_is_not_hashed() {
    let hash_at = |height: u32| {
        let coin = Coin {
            height,
            ..plain_coin()
        };
        let mut hasher = SetHasher::new();
        hasher.add(&coin_at(0, coin))?;
        hasher.finish()
    };
    let height = 5 + (1 << 31);
    assert_eq!(
        hash_at(height),
        Err(SetHashError::HeightAboveLimit {
            outpoint: outpoint(0),
            height,
        })
    );
    assert_ne!(hash_at(5), hash_at(MAX_HEIGHT));
}

/// An output that counts how many times it is written to, as a file would be.
#[derive(Default)]
struct CountedWrites {
    writes: usize,
    bytes: Vec<u8>,
}

impl io::Write for CountedWrites {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.writes += 1;
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Fifty thousand transactions of one coin each, a write or two of each to a file would take a minute.
#[test]
fn derived_many_small_transactions_are_written_in_few_pieces() {
    const COINS: u32 = 50_000;
    let mut coins: Vec<SnapshotCoin> = (0..COINS)
        .map(|number| {
            let mut txid = [0; 32];
            txid[..4].copy_from_slice(&number.to_be_bytes());
            SnapshotCoin {
                outpoint: OutPoint {
                    txid,
                    output_index: 0,
                },
                coin: plain_coin(),
            }
        })
        .collect();
    let metadata = metadata(u64::from(COINS));

    let counted = write_sorted_snapshot(CountedWrites::default(), &metadata, &mut coins).unwrap();
    let at_once = write_sorted_snapshot(Vec::new(), &metadata, &mut coins).unwrap();

    assert!(counted.writes <= 4, "{} writes", counted.writes);
    assert_eq!(counted.bytes, at_once);
}
