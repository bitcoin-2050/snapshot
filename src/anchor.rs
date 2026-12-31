// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The snapshots nodes trust: a block, its height, and the hash of the set of coins after it.

use bitcoin2050_consensus::Network;
use bitcoin2050_primitives::{BlockHash, Hash256};

use crate::set_hash::{UtxoSetHash, parse_display_hex};

/// What a snapshot must match: its network, its block, and the hash of its coins.
///
/// It is either one of [`pinned_anchors`], or built by [`SnapshotAnchor::from_trusted_values`],
/// whose name says that you vouch for its values: a file proves nothing about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotAnchor {
    network: Network,
    base_height: u32,
    base_block_hash: BlockHash,
    hash_serialized: UtxoSetHash,
    chain_transaction_count: Option<u64>,
}

impl SnapshotAnchor {
    /// An anchor from values you trust: those your own node gives, for example.
    #[must_use]
    pub const fn from_trusted_values(
        network: Network,
        base_height: u32,
        base_block_hash: BlockHash,
        hash_serialized: UtxoSetHash,
    ) -> SnapshotAnchor {
        SnapshotAnchor {
            network,
            base_height,
            base_block_hash,
            hash_serialized,
            chain_transaction_count: None,
        }
    }

    /// This anchor, with the number of transactions of the chain up to its block, included.
    #[must_use]
    pub const fn with_chain_transaction_count(
        self,
        chain_transaction_count: u64,
    ) -> SnapshotAnchor {
        SnapshotAnchor {
            chain_transaction_count: Some(chain_transaction_count),
            ..self
        }
    }

    /// The number of transactions of the chain up to the base block, included, when known.
    #[must_use]
    pub const fn chain_transaction_count(&self) -> Option<u64> {
        self.chain_transaction_count
    }

    /// The network.
    #[must_use]
    pub const fn network(&self) -> Network {
        self.network
    }

    /// Height of the base block: no coin of the set can be above it.
    #[must_use]
    pub const fn base_height(&self) -> u32 {
        self.base_height
    }

    /// The base block.
    #[must_use]
    pub const fn base_block_hash(&self) -> BlockHash {
        self.base_block_hash
    }

    /// The hash of the set of coins after the base block.
    #[must_use]
    pub const fn hash_serialized(&self) -> UtxoSetHash {
        self.hash_serialized
    }
}

/// A hash written as nodes show it, parsed at compile time: a malformed pinned value,
/// upper case included, fails the build, never a running node.
#[expect(
    clippy::panic,
    reason = "evaluated at compile time only, on the constant table below: a panic is a build error"
)]
const fn pinned_hash(display_hex: &str) -> Hash256 {
    match parse_display_hex(display_hex) {
        Ok(hash) => hash,
        Err(_) => panic!("pinned hash: not 64 lower-case hexadecimal digits"),
    }
}

/// One entry of the tables below: height, hash of the set, transactions of the chain, block.
const fn pinned_entry(
    network: Network,
    base_height: u32,
    hash_serialized: &str,
    chain_transaction_count: u64,
    block_hash: &str,
) -> SnapshotAnchor {
    SnapshotAnchor {
        network,
        base_height,
        base_block_hash: BlockHash::from_hash(pinned_hash(block_hash)),
        hash_serialized: UtxoSetHash::from_hash(pinned_hash(hash_serialized)),
        chain_transaction_count: Some(chain_transaction_count),
    }
}

const fn mainnet_anchor(
    base_height: u32,
    hash_serialized: &str,
    chain_transaction_count: u64,
    block_hash: &str,
) -> SnapshotAnchor {
    pinned_entry(
        Network::Mainnet,
        base_height,
        hash_serialized,
        chain_transaction_count,
        block_hash,
    )
}

const fn testnet3_anchor(
    base_height: u32,
    hash_serialized: &str,
    chain_transaction_count: u64,
    block_hash: &str,
) -> SnapshotAnchor {
    pinned_entry(
        Network::Testnet3,
        base_height,
        hash_serialized,
        chain_transaction_count,
        block_hash,
    )
}

const fn testnet4_anchor(
    base_height: u32,
    hash_serialized: &str,
    chain_transaction_count: u64,
    block_hash: &str,
) -> SnapshotAnchor {
    pinned_entry(
        Network::Testnet4,
        base_height,
        hash_serialized,
        chain_transaction_count,
        block_hash,
    )
}

const fn signet_anchor(
    base_height: u32,
    hash_serialized: &str,
    chain_transaction_count: u64,
    block_hash: &str,
) -> SnapshotAnchor {
    pinned_entry(
        Network::Signet,
        base_height,
        hash_serialized,
        chain_transaction_count,
        block_hash,
    )
}

const fn regtest_anchor(
    base_height: u32,
    hash_serialized: &str,
    chain_transaction_count: u64,
    block_hash: &str,
) -> SnapshotAnchor {
    pinned_entry(
        Network::Regtest,
        base_height,
        hash_serialized,
        chain_transaction_count,
        block_hash,
    )
}

/// The snapshots of mainnet that nodes accept. Check one yourself on a node that has the whole
/// chain: `dumptxoutset <file> rollback` goes back to the last of these blocks, and answers with
/// the hash (`txoutset_hash`).
const MAINNET_ANCHORS: [SnapshotAnchor; 5] = [
    mainnet_anchor(
        840_000,
        "a2a5521b1b5ab65f67818e5e8eccabb7171a517f9e2382208f77687310768f96",
        991_032_194,
        "0000000000000000000320283a032748cef8227873ff4872689bf23f1cda83a5",
    ),
    mainnet_anchor(
        880_000,
        "dbd190983eaf433ef7c15f78a278ae42c00ef52e0fd2a54953782175fbadcea9",
        1_145_604_538,
        "000000000000000000010b17283c3c400507969a9c2afd1dcf2082ec5cca2880",
    ),
    mainnet_anchor(
        910_000,
        "4daf8a17b4902498c5787966a2b51c613acdab5df5db73f196fa59a4da2f1568",
        1_226_586_151,
        "0000000000000000000108970acb9522ffd516eae17acddcb1bd16469194a821",
    ),
    mainnet_anchor(
        935_000,
        "e4b90ef9eae834f56c4b64d2d50143cee10ad87994c614d7d04125e2a6025050",
        1_305_397_408,
        "0000000000000000000147034958af1652b2b91bba607beacc5e72a56f0fb5ee",
    ),
    mainnet_anchor(
        965_000,
        "4a8d794337118c0c615b574f817c7306c687584a537184b8d233df42bf477ec2",
        1_429_611_231,
        "00000000000000000001595977e6000ce56129f5c9b4073e31ccc30b90b97da9",
    ),
];

/// The snapshots of testnet3 that nodes accept.
const TESTNET3_ANCHORS: [SnapshotAnchor; 3] = [
    testnet3_anchor(
        2_500_000,
        "f841584909f68e47897952345234e37fcd9128cd818f41ee6c3ca68db8071be7",
        66_484_552,
        "0000000000000093bcb68c03a9a168ae252572d348a2eaeba2cdf9231d73206f",
    ),
    testnet3_anchor(
        4_840_000,
        "ce6bb677bb2ee9789c4a1c9d73e6683c53fc20e8fdbedbdaaf468982a0c8db2a",
        536_078_574,
        "00000000000000f4971a7fb37fbdff89315b69a2e1920c467654a382f0d64786",
    ),
    testnet3_anchor(
        5_125_000,
        "d05430f34c9b7dd7eb98c0718cdf03782bcce8273847557d68ac2efc1365d4b8",
        536_708_663,
        "00000000000009ad1946e21cb4f1a6323ee99c89017b59d5166472672b868133",
    ),
];

/// The snapshots of testnet4 that nodes accept.
const TESTNET4_ANCHORS: [SnapshotAnchor; 3] = [
    testnet4_anchor(
        90_000,
        "784fb5e98241de66fdd429f4392155c9e7db5c017148e66e8fdbc95746f8b9b5",
        11_347_043,
        "0000000002ebe8bcda020e0dd6ccfbdfac531d2f6a81457191b99fc2df2dbe3b",
    ),
    testnet4_anchor(
        120_000,
        "10b05d05ad468d0971162e1b222a4aa66caca89da2bb2a93f8f37fb29c4794b0",
        14_141_057,
        "000000000bd2317e51b3c5794981c35ba894ce27d3e772d5c39ecd9cbce01dc8",
    ),
    testnet4_anchor(
        150_000,
        "ca068cae50679d7c947454bbe4f0e6aeec1fbe2c6c2735a08bb988623649f950",
        14_810_011,
        "0000000000d9877342754dea8ec1eb24631517d38e3443c370465ee53a8b7434",
    ),
];

/// The snapshots of signet, the one that everybody shares, that nodes accept.
const SIGNET_ANCHORS: [SnapshotAnchor; 3] = [
    signet_anchor(
        160_000,
        "fe0a44309b74d6b5883d246cb419c6221bcccf0b308c9b59b7d70783dbdf928a",
        2_289_496,
        "0000003ca3c99aff040f2563c2ad8f8ec88bd0fd6b8f0895cfaf1ef90353a62c",
    ),
    signet_anchor(
        290_000,
        "97267e000b4b876800167e71b9123f1529d13b14308abec2888bbd2160d14545",
        28_547_497,
        "0000000577f2741bb30cd9d39d6d71b023afbeb9764f6260786a97969d5c9ac0",
    ),
    signet_anchor(
        320_000,
        "1aaf72ecb376cc16957fbb8d5d406bfd6e3165510e2fc83879b6d14cd20b4462",
        32_079_110,
        "0000000740ae66b284da84387dcfa14d7b1385b0bad482005ba4e770ea6c4b95",
    ),
];

/// The snapshots of regtest that nodes accept: those of a chain their tests always make the same.
const REGTEST_ANCHORS: [SnapshotAnchor; 3] = [
    regtest_anchor(
        110,
        "86e9a1205b418b16dde3a18a78c730e30137e28466bda5dbf6b33ab8fc05447c",
        111,
        "135eec25a6fb277884e5824e7aa7d052c4868161c99a5122170b5266f86c273d",
    ),
    regtest_anchor(
        200,
        "17dcc016d188d16068907cdeb38b75691a118d43053b8cd6a25969419381d13a",
        201,
        "385901ccbd69dff6bbd00065d01fb8a9e464dede7cfe0372443884f9b1dcf6b9",
    ),
    regtest_anchor(
        299,
        "106b2c56233e378a824cf0d5ff2be42ed32c72f1605c9be288d00942908a40ac",
        334,
        "0c552ced4721c249a389eb9b08cb8da261cd46f0e7b5f9d064d48f3113406853",
    ),
];

/// The snapshots of `network` that nodes accept, the lowest first; none for a chain of one's
/// own.
#[must_use]
pub fn pinned_anchors(network: Network) -> &'static [SnapshotAnchor] {
    match network {
        Network::Mainnet => &MAINNET_ANCHORS,
        Network::Testnet3 => &TESTNET3_ANCHORS,
        Network::Testnet4 => &TESTNET4_ANCHORS,
        Network::Regtest => &REGTEST_ANCHORS,
        Network::Signet => &SIGNET_ANCHORS,
        Network::Own(_) => &[],
    }
}

/// The one of [`pinned_anchors`] whose base block is `base_block_hash`: the metadata of a snapshot
/// gives it.
#[must_use]
pub fn pinned_anchor(network: Network, base_block_hash: &BlockHash) -> Option<SnapshotAnchor> {
    let pinned = pinned_anchors(network);
    pinned
        .iter()
        .find(|anchor| anchor.base_block_hash == *base_block_hash)
        .copied()
}

#[cfg(test)]
mod tests {
    use bitcoin2050_consensus::Network;

    use super::{
        MAINNET_ANCHORS, REGTEST_ANCHORS, SnapshotAnchor, TESTNET4_ANCHORS, pinned_anchor,
        pinned_anchors, pinned_hash,
    };

    /// The pinned anchors carry the transactions of their chain, each above the one before; an
    /// anchor built from trusted values has none until it is given one.
    #[test]
    fn derived_pinned_anchors_carry_their_chain_transaction_counts() {
        let counts: Vec<Option<u64>> = MAINNET_ANCHORS
            .iter()
            .map(SnapshotAnchor::chain_transaction_count)
            .collect();
        let trusted = SnapshotAnchor::from_trusted_values(
            Network::Regtest,
            110,
            MAINNET_ANCHORS[0].base_block_hash(),
            MAINNET_ANCHORS[0].hash_serialized(),
        );

        assert_eq!(counts.first(), Some(&Some(991_032_194)));
        assert_eq!(counts.last(), Some(&Some(1_429_611_231)));
        assert!(counts.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(trusted.chain_transaction_count(), None);
        assert_eq!(
            trusted
                .with_chain_transaction_count(7)
                .chain_transaction_count(),
            Some(7)
        );
    }

    /// The testnet4 and regtest anchors, as nodes show them, each found by its base block on its
    /// own network.
    #[test]
    fn passing_testnet4_and_regtest_anchors_are_those_of_nodes() {
        let testnet4_base = TESTNET4_ANCHORS[2].base_block_hash();
        let regtest_base = REGTEST_ANCHORS[2].base_block_hash();

        assert_eq!(TESTNET4_ANCHORS[2].base_height(), 150_000);
        assert_eq!(
            TESTNET4_ANCHORS[2].hash_serialized().to_display_hex(),
            "ca068cae50679d7c947454bbe4f0e6aeec1fbe2c6c2735a08bb988623649f950"
        );
        assert_eq!(
            testnet4_base.to_string(),
            "0000000000d9877342754dea8ec1eb24631517d38e3443c370465ee53a8b7434"
        );
        assert_eq!(REGTEST_ANCHORS[2].base_height(), 299);
        assert_eq!(
            REGTEST_ANCHORS[2].hash_serialized().to_display_hex(),
            "106b2c56233e378a824cf0d5ff2be42ed32c72f1605c9be288d00942908a40ac"
        );
        assert_eq!(REGTEST_ANCHORS[2].chain_transaction_count(), Some(334));
        assert_eq!(
            pinned_anchor(Network::Testnet4, &testnet4_base),
            Some(TESTNET4_ANCHORS[2])
        );
        assert_eq!(
            pinned_anchor(Network::Regtest, &regtest_base),
            Some(REGTEST_ANCHORS[2])
        );
    }

    /// A base block pinned on one network is no anchor on another.
    #[test]
    fn breaking_an_anchor_of_another_network_is_not_found() {
        let testnet4_base = TESTNET4_ANCHORS[0].base_block_hash();
        let regtest_base = REGTEST_ANCHORS[0].base_block_hash();

        assert_eq!(pinned_anchor(Network::Mainnet, &testnet4_base), None);
        assert_eq!(pinned_anchor(Network::Regtest, &testnet4_base), None);
        assert_eq!(pinned_anchor(Network::Testnet4, &regtest_base), None);
        assert_eq!(pinned_anchor(Network::Testnet3, &regtest_base), None);
    }

    /// Adding the testnet4 and regtest tables leaves the mainnet's as it was.
    #[test]
    fn neutral_the_mainnet_table_is_unchanged_by_the_other_networks() {
        assert_eq!(pinned_anchors(Network::Mainnet), &MAINNET_ANCHORS);
        assert_eq!(MAINNET_ANCHORS.len(), 5);
    }

    /// Each table, read back through its base blocks, gives itself: every entry is found,
    /// on its own network.
    #[test]
    fn inverse_every_pinned_anchor_is_found_by_its_base_block() {
        for network in [Network::Mainnet, Network::Testnet4, Network::Regtest] {
            for anchor in pinned_anchors(network) {
                assert_eq!(anchor.network(), network);
                assert_eq!(
                    pinned_anchor(network, &anchor.base_block_hash()),
                    Some(*anchor)
                );
            }
        }
    }

    /// The snapshots of testnet3, as nodes show them: three, each found by its base block on its own network alone.
    #[test]
    fn passing_the_testnet3_anchors_are_those_of_nodes() {
        let expected = [
            (
                2_500_000,
                "f841584909f68e47897952345234e37fcd9128cd818f41ee6c3ca68db8071be7",
                66_484_552,
                "0000000000000093bcb68c03a9a168ae252572d348a2eaeba2cdf9231d73206f",
            ),
            (
                4_840_000,
                "ce6bb677bb2ee9789c4a1c9d73e6683c53fc20e8fdbedbdaaf468982a0c8db2a",
                536_078_574,
                "00000000000000f4971a7fb37fbdff89315b69a2e1920c467654a382f0d64786",
            ),
            (
                5_125_000,
                "d05430f34c9b7dd7eb98c0718cdf03782bcce8273847557d68ac2efc1365d4b8",
                536_708_663,
                "00000000000009ad1946e21cb4f1a6323ee99c89017b59d5166472672b868133",
            ),
        ];

        let anchors = pinned_anchors(Network::Testnet3);

        assert_eq!(anchors.len(), expected.len());
        for (anchor, published) in anchors.iter().zip(expected) {
            let (height, coins_hash, transaction_count, block_hash) = published;
            assert_eq!(anchor.base_height(), height);
            assert_eq!(anchor.hash_serialized().to_display_hex(), coins_hash);
            assert_eq!(anchor.chain_transaction_count(), Some(transaction_count));
            let base = anchor.base_block_hash();
            assert_eq!(base.to_string(), block_hash);
            assert_eq!(pinned_anchor(Network::Testnet3, &base), Some(*anchor));
            assert_eq!(pinned_anchor(Network::Testnet4, &base), None);
        }
    }

    /// Within each table, heights and chain transaction counts grow.
    #[test]
    fn derived_each_table_grows_in_height_and_transactions() {
        for network in [Network::Mainnet, Network::Testnet4, Network::Regtest] {
            let table = pinned_anchors(network);
            for pair in table.windows(2) {
                assert!(pair[0].base_height() < pair[1].base_height());
                assert!(pair[0].chain_transaction_count() < pair[1].chain_transaction_count());
            }
        }
    }

    /// An upper-case digit must fail, never read as zero.
    #[test]
    #[should_panic(expected = "pinned hash")]
    fn breaking_upper_case_digit_in_a_pinned_hash_is_refused() {
        let upper_case = "E4B90EF9EAE834F56C4B64D2D50143CEE10AD87994C614D7D04125E2A6025050";
        let read = pinned_hash(upper_case);
        panic!("upper case read as {read} instead of failing");
    }
}
