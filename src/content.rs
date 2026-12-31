// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the coins of a snapshot may contain, judged coin by coin while it is read.
//!
//! Every node refuses a coin created above the base height, or an amount above 21 million coins.
//! The other checks are ours. Each refuses only files that no set of coins can produce, so none can
//! turn away a snapshot whose hash is right:
//!
//! - **order**, strictly increasing: a node writes its coins in the order of its database, so a
//!   duplicate or a coin out of place is in no file a node wrote. Hashing while reading, without a
//!   database, needs it; it also proves that no coin comes twice;
//! - **output index** below the most outputs a transaction can have;
//! - **spendable** script: no node keeps an unspendable output;
//! - **scripts of one transaction** within a block's base size, which bounds what the hash holds in
//!   memory for one transaction.

use std::fmt;

use bitcoin2050_primitives::constants::{
    MAX_BLOCK_BASE_SIZE_BYTES, MAX_SCRIPT_SIZE_BYTES, MIN_OUTPUT_SIZE_BYTES,
};
use bitcoin2050_utxo_store::{Coin, OutPoint, is_unspendable};

use crate::snapshot_coin::{Admission, DatabaseOrder, MAX_MONEY_SATS, SnapshotCoin, describe_txid};

/// The most outputs one transaction can have: its outputs fit in a block's base size (BIP141), at
/// nine bytes at least each (an amount and an empty script). Every output index is below it.
pub const MAX_OUTPUTS_PER_TRANSACTION: usize = MAX_BLOCK_BASE_SIZE_BYTES / MIN_OUTPUT_SIZE_BYTES;

/// Why a decoded coin cannot belong to the set the snapshot claims.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentError {
    /// A coin created after the base block.
    CoinAboveBaseHeight {
        /// The coin.
        outpoint: OutPoint,
        /// Its height.
        height: u32,
        /// The height of the base block.
        base_height: u32,
    },
    /// An amount above 21 million coins.
    AmountAboveMaxMoney {
        /// The coin.
        outpoint: OutPoint,
        /// Its decoded amount.
        amount_sats: u64,
    },
    /// An output index no transaction can reach.
    OutputIndexBeyondAnyTransaction {
        /// The coin.
        outpoint: OutPoint,
    },
    /// A script that can never be spent, which no UTXO set holds. In a file, one that is too long is read as
    /// `OP_RETURN` alone, as nodes read it, and is refused here.
    UnspendableCoin {
        /// The coin.
        outpoint: OutPoint,
    },
    /// A script longer than a snapshot holds, in a coin to write or to hash.
    ScriptTooLong {
        /// The coin.
        outpoint: OutPoint,
        /// The length of its script.
        script_bytes: usize,
    },
    /// A coin that does not come strictly after the previous one in the order of a snapshot: a
    /// duplicate, or a file no node wrote.
    CoinOutOfDatabaseOrder {
        /// The coin before it.
        previous: OutPoint,
        /// The coin.
        current: OutPoint,
    },
    /// The scripts of one transaction's outputs exceed a block's base size.
    TransactionScriptsAboveBlockSize {
        /// The transaction.
        txid: [u8; 32],
    },
}

impl fmt::Display for ContentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ContentError::CoinAboveBaseHeight {
                outpoint,
                height,
                base_height,
            } => write!(
                formatter,
                "coin {outpoint} created at height {height}, above the base height {base_height}"
            ),
            ContentError::AmountAboveMaxMoney {
                outpoint,
                amount_sats,
            } => write!(
                formatter,
                "coin {outpoint} holds {amount_sats} satoshis, above 21 million coins"
            ),
            ContentError::OutputIndexBeyondAnyTransaction { outpoint } => write!(
                formatter,
                "coin {outpoint} has an output index no transaction can reach"
            ),
            ContentError::UnspendableCoin { outpoint } => {
                write!(
                    formatter,
                    "coin {outpoint} can never be spent: its script starts with OP_RETURN, 0x6a or `j`, or is longer than {MAX_SCRIPT_SIZE_BYTES} bytes"
                )
            }
            ContentError::ScriptTooLong {
                outpoint,
                script_bytes,
            } => write!(
                formatter,
                "coin {outpoint} has a script of {script_bytes} bytes, above the {MAX_SCRIPT_SIZE_BYTES} that a snapshot holds"
            ),
            ContentError::CoinOutOfDatabaseOrder { previous, current } if previous == current => {
                write!(formatter, "coin {current} is there twice")
            }
            ContentError::CoinOutOfDatabaseOrder { previous, current } => write!(
                formatter,
                "coin {current} does not come after {previous} in the order of a snapshot"
            ),
            ContentError::TransactionScriptsAboveBlockSize { txid } => write!(
                formatter,
                "outputs of transaction {} exceed a block's base size",
                describe_txid(txid)
            ),
        }
    }
}

impl std::error::Error for ContentError {}

/// Judges each coin of a snapshot, in file order.
pub struct ContentChecker {
    base_height: u32,
    order: DatabaseOrder,
    transaction_script_bytes: usize,
}

impl fmt::Debug for ContentChecker {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContentChecker")
            .field("base_height", &self.base_height)
            .finish_non_exhaustive()
    }
}

impl ContentChecker {
    /// A checker for a snapshot whose base block is at `base_height`.
    #[must_use]
    pub fn new(base_height: u32) -> ContentChecker {
        ContentChecker {
            base_height,
            order: DatabaseOrder::default(),
            transaction_script_bytes: 0,
        }
    }

    /// A checker for the coins of the same snapshot that come after `previous`, the last one of its
    /// transaction; `None` for the first coins.
    pub(crate) fn going_on_after(previous: Option<&OutPoint>, base_height: u32) -> ContentChecker {
        ContentChecker {
            order: previous.map_or_else(DatabaseOrder::default, DatabaseOrder::after),
            ..ContentChecker::new(base_height)
        }
    }

    /// Judges the next coin. A refused coin leaves the checker as it was.
    ///
    /// # Errors
    /// The first [`ContentError`] the coin shows, those of every node first.
    pub fn check(&mut self, snapshot_coin: &SnapshotCoin) -> Result<(), ContentError> {
        self.check_coin(snapshot_coin.outpoint, &snapshot_coin.coin)
    }

    pub(crate) fn check_coin(
        &mut self,
        outpoint: OutPoint,
        coin: &Coin,
    ) -> Result<(), ContentError> {
        if coin.height > self.base_height {
            return Err(ContentError::CoinAboveBaseHeight {
                outpoint,
                height: coin.height,
                base_height: self.base_height,
            });
        }
        if coin.amount_sats > MAX_MONEY_SATS {
            return Err(ContentError::AmountAboveMaxMoney {
                outpoint,
                amount_sats: coin.amount_sats,
            });
        }
        check_output_index(&outpoint)?;
        let script_bytes = coin.script_pubkey.len();
        if script_bytes > MAX_SCRIPT_SIZE_BYTES {
            return Err(ContentError::ScriptTooLong {
                outpoint,
                script_bytes,
            });
        }
        if is_unspendable(&coin.script_pubkey) {
            return Err(ContentError::UnspendableCoin { outpoint });
        }
        self.follow_transaction(outpoint, coin.script_pubkey.len())
    }

    /// The order, then what the scripts of one transaction weigh together.
    fn follow_transaction(
        &mut self,
        outpoint: OutPoint,
        script_size_bytes: usize,
    ) -> Result<(), ContentError> {
        let mut order = self.order;
        let admission = order.admit(&outpoint).map_err(|out_of_order| {
            ContentError::CoinOutOfDatabaseOrder {
                previous: out_of_order.previous,
                current: out_of_order.current,
            }
        })?;
        let earlier_script_bytes = match admission {
            Admission::NewTransaction => 0,
            Admission::SameTransaction => self.transaction_script_bytes,
        };
        let transaction_script_bytes = earlier_script_bytes.saturating_add(script_size_bytes);
        if transaction_script_bytes > MAX_BLOCK_BASE_SIZE_BYTES {
            return Err(ContentError::TransactionScriptsAboveBlockSize {
                txid: outpoint.txid,
            });
        }
        self.order = order;
        self.transaction_script_bytes = transaction_script_bytes;
        Ok(())
    }
}

fn check_output_index(outpoint: &OutPoint) -> Result<(), ContentError> {
    let is_reachable = usize::try_from(outpoint.output_index)
        .is_ok_and(|output_index| output_index < MAX_OUTPUTS_PER_TRANSACTION);
    if !is_reachable {
        return Err(ContentError::OutputIndexBeyondAnyTransaction {
            outpoint: *outpoint,
        });
    }
    Ok(())
}
