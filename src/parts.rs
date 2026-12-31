// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Where a snapshot can be cut for several threads: between two transactions.

use std::io::Read;

use bitcoin2050_utxo_store::OutPoint;

use crate::reader::{ReadError, SnapshotReader};

/// The bytes of whole transactions that follow each other in a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SnapshotPart {
    /// Where the first one starts in the file.
    pub(crate) offset_bytes: u64,
    /// Their size; [`SnapshotPart::TO_THE_END`] for all the bytes left.
    pub(crate) size_bytes: u64,
    /// Their coins.
    pub(crate) coin_count: u64,
    /// The coin before the first one, for the order of the coins to be checked across the cut.
    pub(crate) previous: Option<OutPoint>,
    /// How many transactions without a coin the file may still have from there on: they are counted in the whole of it.
    pub(crate) empty_groups_left: u64,
}

impl SnapshotPart {
    const TO_THE_END: u64 = u64::MAX;
}

/// Goes through a snapshot to cut it in parts, without rebuilding its coins.
pub(crate) struct PartFinder<Source> {
    reader: SnapshotReader<Source>,
    /// The end of the last coin passed: the next part starts there.
    part_start: u64,
    /// That coin.
    last_passed: Option<OutPoint>,
    /// How many transactions without a coin could follow it.
    empty_groups_left: u64,
    is_over: bool,
}

impl<Source: Read> PartFinder<Source> {
    /// The parts of the snapshot of `reader`, which has read no coin yet.
    pub(crate) fn new(reader: SnapshotReader<Source>) -> PartFinder<Source> {
        PartFinder {
            part_start: reader.position_bytes(),
            empty_groups_left: reader.empty_groups_left(),
            reader,
            last_passed: None,
            is_over: false,
        }
    }

    /// The next part, of `wanted_bytes` or a little more; `None` after the last.
    ///
    /// Bytes that cannot be gone through end the parts: the last one holds all that is left, for
    /// whoever reads its coins to find what is wrong, after the coins before it.
    pub(crate) fn next_part(&mut self, wanted_bytes: u64) -> Option<SnapshotPart> {
        if self.is_over {
            return None;
        }
        let all_that_is_left = SnapshotPart {
            offset_bytes: self.part_start,
            size_bytes: SnapshotPart::TO_THE_END,
            coin_count: self.reader.coins_left(),
            previous: self.last_passed,
            empty_groups_left: self.empty_groups_left,
        };
        if self.pass_transactions(wanted_bytes).is_err() {
            self.is_over = true;
            return Some(all_that_is_left);
        }
        let coins_left = self.reader.coins_left();
        let part = SnapshotPart {
            size_bytes: self
                .part_start
                .saturating_sub(all_that_is_left.offset_bytes),
            coin_count: all_that_is_left.coin_count.saturating_sub(coins_left),
            ..all_that_is_left
        };
        (part.coin_count > 0).then_some(part)
    }

    fn pass_transactions(&mut self, wanted_bytes: u64) -> Result<(), ReadError> {
        let wanted_end = self.part_start.saturating_add(wanted_bytes);
        while let Some(txid) = self.reader.next_txid()? {
            let is_new_transaction = self.last_passed.is_none_or(|passed| passed.txid != txid);
            if is_new_transaction && self.part_start >= wanted_end {
                return Ok(());
            }
            self.last_passed = Some(self.reader.skip_coin()?);
            self.part_start = self.reader.position_bytes();
            self.empty_groups_left = self.reader.empty_groups_left();
        }
        self.is_over = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use bitcoin2050_consensus::Network;
    use bitcoin2050_primitives::BlockHash;

    use super::*;
    use crate::metadata::{SnapshotMetadata, encode_metadata};

    /// No thread is given work for a snapshot of an empty set.
    #[test]
    fn neutral_a_snapshot_without_coins_has_no_part() {
        let metadata = SnapshotMetadata {
            network: Network::Regtest,
            base_block_hash: BlockHash::default(),
            coin_count: 0,
        };
        let bytes = encode_metadata(&metadata).unwrap();
        let mut finder = PartFinder::new(SnapshotReader::open(bytes.as_slice()).unwrap());

        assert_eq!(finder.next_part(400), None);
        assert_eq!(finder.next_part(400), None);
    }
}
