// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! One coin of a snapshot, its place in the file, and its stored form.

use std::cmp::Ordering;

use bitcoin2050_compact_encoding::{
    AmountError, compress_amount, encode_var_int, write_node_script,
};
use bitcoin2050_primitives::{Hash256, constants};
use bitcoin2050_utxo_store::{Coin, OutPoint};

/// The largest amount of a coin, in satoshis: 21 million coins.
pub(crate) const MAX_MONEY_SATS: u64 = constants::MAX_MONEY_SATS.cast_unsigned();
/// Bytes of the longest variable-length integer of 32 bits.
pub(crate) const MAX_VAR_INT_32_BYTES: usize = 5;
/// The code of a coin is `height << 1 | coinbase`: the lowest bit says that a coinbase created it,
/// the others are the height.
const COINBASE_FLAG: u32 = 1;
const HEIGHT_SHIFT_BITS: u32 = 1;

/// One unspent output, as a snapshot holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotCoin {
    /// The output.
    pub outpoint: OutPoint,
    /// What it holds.
    pub coin: Coin,
}

impl SnapshotCoin {
    /// A coin with nothing in it, to be filled by a reader: its script buffer is reused
    /// from one coin to the next.
    #[must_use]
    pub fn empty() -> SnapshotCoin {
        SnapshotCoin {
            outpoint: OutPoint {
                txid: [0; 32],
                output_index: 0,
            },
            coin: Coin {
                height: 0,
                is_coinbase: false,
                amount_sats: 0,
                script_pubkey: bitcoin2050_primitives::ScriptBytes::EMPTY,
            },
        }
    }
}

/// The largest height of a coin: its code has 31 bits for it.
pub(crate) const MAX_HEIGHT: u32 = (1 << 31) - 1;

/// The `height << 1 | coinbase` code of `coin`. The writer and the hash refuse a height above
/// [`MAX_HEIGHT`] before they encode it: the code would be that of another coin.
pub(crate) fn height_code_of(coin: &Coin) -> u32 {
    let coinbase_flag = if coin.is_coinbase { COINBASE_FLAG } else { 0 };
    coin.height.wrapping_shl(HEIGHT_SHIFT_BITS) | coinbase_flag
}

/// The height and the coinbase flag of a coin code.
pub(crate) fn split_height_code(height_code: u32) -> (u32, bool) {
    let height = height_code >> HEIGHT_SHIFT_BITS;
    let is_coinbase = height_code & COINBASE_FLAG == COINBASE_FLAG;
    (height, is_coinbase)
}

/// Writes a coin as a node keeps it: its height code, its compressed amount, its script. The output
/// index and the txid are written by the group around it.
pub(crate) fn write_stored_form(coin: &Coin, output: &mut Vec<u8>) -> Result<(), AmountError> {
    let compressed_amount = compress_amount(coin.amount_sats)?;
    let height_code = u64::from(height_code_of(coin));
    output.extend_from_slice(encode_var_int(height_code).as_bytes());
    output.extend_from_slice(encode_var_int(compressed_amount).as_bytes());
    write_node_script(&coin.script_pubkey, output);
    Ok(())
}

/// A txid as explorers show it.
pub(crate) fn describe_txid(txid: &[u8; 32]) -> String {
    Hash256::from_bytes(*txid).to_display_hex()
}

/// The place of an output in the database of a node, whose order a snapshot follows: the bytes of
/// the txid, then the variable-length integer of the output index, compared byte by byte.
///
/// This is not the numeric order of the index: 16,512 (`80 80 00`) sorts before 300 (`81 2c`), as
/// the snapshots of `tests/data` show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct DatabaseKey {
    txid: [u8; 32],
    // No encoding is the start of another (only the last byte has its high bit clear), so padding
    // the shorter ones with zeros never changes how two keys compare.
    output_index_var_int: [u8; MAX_VAR_INT_32_BYTES],
}

impl DatabaseKey {
    /// The key of `outpoint`.
    pub(crate) fn for_outpoint(outpoint: &OutPoint) -> DatabaseKey {
        let encoded = encode_var_int(u64::from(outpoint.output_index));
        let mut output_index_var_int = [0_u8; MAX_VAR_INT_32_BYTES];
        for (target, byte) in output_index_var_int.iter_mut().zip(encoded.as_bytes()) {
            *target = *byte;
        }
        DatabaseKey {
            txid: outpoint.txid,
            output_index_var_int,
        }
    }
}

/// The order of the coins in a snapshot: by txid, then by the bytes of the output index as a node
/// writes it, which is not its numeric order from 16,512 on.
#[must_use]
pub fn compare_in_database_order(first: &OutPoint, second: &OutPoint) -> Ordering {
    // The index is only encoded for two outputs of one transaction: a sort compares each coin many times.
    let by_txid = first.txid.cmp(&second.txid);
    by_txid.then_with(|| DatabaseKey::for_outpoint(first).cmp(&DatabaseKey::for_outpoint(second)))
}

/// A coin that does not come strictly after the previous one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OutOfDatabaseOrder {
    pub(crate) previous: OutPoint,
    pub(crate) current: OutPoint,
}

/// Whether an admitted coin starts a new transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admission {
    /// The first coin, or the first of another txid.
    NewTransaction,
    /// Another output of the same txid.
    SameTransaction,
}

/// The one rule of the order, shared by the hash and the content checks, which the writer uses too:
/// each coin strictly after the previous one, which also proves them unique.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct DatabaseOrder {
    previous: Option<(OutPoint, DatabaseKey)>,
    /// Whether the transaction of the previous coin is whole: it ended a part, and no other coin of it comes.
    is_transaction_whole: bool,
}

impl DatabaseOrder {
    /// The order once `previous` was admitted.
    pub(crate) fn after(previous: &OutPoint) -> DatabaseOrder {
        DatabaseOrder {
            previous: Some((*previous, DatabaseKey::for_outpoint(previous))),
            is_transaction_whole: false,
        }
    }

    /// Admits `outpoint` if it comes strictly after the previous one, and does not go on with a transaction that is whole.
    pub(crate) fn admit(&mut self, outpoint: &OutPoint) -> Result<Admission, OutOfDatabaseOrder> {
        let key = DatabaseKey::for_outpoint(outpoint);
        let admission = match self.previous {
            Some((previous, previous_key)) if key <= previous_key => {
                return Err(OutOfDatabaseOrder {
                    previous,
                    current: *outpoint,
                });
            }
            Some((previous, _)) if previous.txid == outpoint.txid => {
                if self.is_transaction_whole {
                    return Err(OutOfDatabaseOrder {
                        previous,
                        current: *outpoint,
                    });
                }
                Admission::SameTransaction
            }
            None | Some(_) => Admission::NewTransaction,
        };
        *self = DatabaseOrder {
            previous: Some((*outpoint, key)),
            is_transaction_whole: false,
        };
        Ok(admission)
    }

    /// Admits a part of whole transactions, from `first` to `last`, if its first transaction comes
    /// after the previous coin's.
    pub(crate) fn go_on_after_a_part(
        &mut self,
        first: &OutPoint,
        last: &OutPoint,
    ) -> Result<(), OutOfDatabaseOrder> {
        if let Some((previous, _)) = self.previous
            && previous.txid >= first.txid
        {
            return Err(OutOfDatabaseOrder {
                previous,
                current: *first,
            });
        }
        *self = DatabaseOrder {
            is_transaction_whole: true,
            ..DatabaseOrder::after(last)
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use bitcoin2050_utxo_store::OutPoint;

    use super::{DatabaseKey, compare_in_database_order};

    fn output(output_index: u32) -> OutPoint {
        OutPoint {
            txid: [7; 32],
            output_index,
        }
    }

    #[test]
    fn neutral_indexes_below_16512_keep_their_numeric_order() {
        let indexes = [0, 1, 127, 128, 255, 256, 300, 16_511];
        for pair in indexes.windows(2) {
            let order = compare_in_database_order(&output(pair[0]), &output(pair[1]));
            assert_eq!(order, Ordering::Less, "{pair:?}");
        }
    }

    /// The order that compares the transactions first is that of the whole keys of a node.
    #[test]
    fn inverse_the_order_is_that_of_the_whole_keys() {
        let mut outputs = Vec::new();
        for first_byte in [0, 1, 255] {
            for output_index in [0, 255, 300, 16_511, 16_512, u32::MAX] {
                let mut txid = [7; 32];
                txid[0] = first_byte;
                outputs.push(OutPoint { txid, output_index });
            }
        }
        for first in &outputs {
            for second in &outputs {
                let of_the_keys =
                    DatabaseKey::for_outpoint(first).cmp(&DatabaseKey::for_outpoint(second));
                assert_eq!(compare_in_database_order(first, second), of_the_keys);
            }
        }
    }

    #[test]
    fn derived_three_byte_indexes_interleave_with_two_byte_ones() {
        assert_eq!(
            compare_in_database_order(&output(16_512), &output(256)),
            Ordering::Less
        );
        assert_eq!(
            compare_in_database_order(&output(255), &output(16_512)),
            Ordering::Less
        );
        let other_transaction = OutPoint {
            txid: [8; 32],
            output_index: 0,
        };
        assert_eq!(
            compare_in_database_order(&output(u32::MAX), &other_transaction),
            Ordering::Less
        );
    }
}
