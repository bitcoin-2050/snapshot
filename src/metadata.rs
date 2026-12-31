// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The start of a snapshot: magic bytes, format version, network, base block and the number of
//! coins that follow.

use std::fmt;

use bitcoin2050_consensus::{ChainParameters, MESSAGE_START_SIZE_BYTES, Network};
use bitcoin2050_primitives::{BlockHash, ByteReader, Hash256};

/// `'u' 't' 'x' 'o' 0xff`.
pub(crate) const SNAPSHOT_MAGIC_BYTES: [u8; 5] = [b'u', b't', b'x', b'o', 0xff];
/// The only version nodes write and read.
pub(crate) const SNAPSHOT_FORMAT_VERSION: u16 = 2;

const MAGIC_SIZE_BYTES: usize = SNAPSHOT_MAGIC_BYTES.len();
const VERSION_SIZE_BYTES: usize = 2;
const BLOCK_HASH_SIZE_BYTES: usize = 32;
const COIN_COUNT_SIZE_BYTES: usize = 8;

/// Size of the metadata at the start of every snapshot.
pub(crate) const METADATA_SIZE_BYTES: usize = MAGIC_SIZE_BYTES
    + VERSION_SIZE_BYTES
    + MESSAGE_START_SIZE_BYTES
    + BLOCK_HASH_SIZE_BYTES
    + COIN_COUNT_SIZE_BYTES;

/// The networks and the four bytes that name each in a snapshot, those that start its messages.
const MESSAGE_STARTS: [(Network, [u8; MESSAGE_START_SIZE_BYTES]); 5] = [
    (Network::Mainnet, ChainParameters::MAINNET.message_start()),
    (Network::Testnet3, ChainParameters::TESTNET3.message_start()),
    (Network::Testnet4, ChainParameters::TESTNET4.message_start()),
    (Network::Signet, ChainParameters::SIGNET.message_start()),
    (Network::Regtest, ChainParameters::REGTEST.message_start()),
];

fn network_of(message_start: [u8; MESSAGE_START_SIZE_BYTES]) -> Option<Network> {
    let mut known = MESSAGE_STARTS.iter();
    let (network, _) = known.find(|(_, start)| *start == message_start)?;
    Some(*network)
}

fn message_start_of(network: Network) -> Option<[u8; MESSAGE_START_SIZE_BYTES]> {
    let mut known = MESSAGE_STARTS.iter();
    let (_, message_start) = known.find(|(candidate, _)| *candidate == network)?;
    Some(*message_start)
}

/// The metadata of a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotMetadata {
    /// The network the snapshot was written on.
    pub network: Network,
    /// The block whose UTXO set the snapshot holds.
    pub base_block_hash: BlockHash,
    /// Number of coins announced. It comes from the file: a bound for a loop, never a size to
    /// reserve.
    pub coin_count: u64,
}

/// Why the start of a snapshot is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetadataError {
    /// The input ends inside the metadata.
    Truncated {
        /// Bytes available, fewer than the 51 of the metadata.
        available_bytes: usize,
    },
    /// Not a snapshot: it starts with other bytes.
    BadMagic {
        /// The first five bytes found.
        found: [u8; MAGIC_SIZE_BYTES],
    },
    /// Another version of the format.
    UnsupportedVersion {
        /// The version found.
        found: u16,
    },
    /// The four bytes of no known network.
    UnknownNetwork {
        /// The four bytes found.
        message_start: [u8; MESSAGE_START_SIZE_BYTES],
    },
}

impl fmt::Display for MetadataError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MetadataError::Truncated { available_bytes } => write!(
                formatter,
                "snapshot metadata truncated: {available_bytes} of {METADATA_SIZE_BYTES} bytes"
            ),
            MetadataError::BadMagic { found } => {
                write!(formatter, "not a UTXO snapshot: starts with {found:02x?}")
            }
            MetadataError::UnsupportedVersion { found } => {
                write!(
                    formatter,
                    "snapshot format version {found} is not supported"
                )
            }
            MetadataError::UnknownNetwork { message_start } => write!(
                formatter,
                "snapshot written for an unknown network {message_start:02x?}"
            ),
        }
    }
}

impl std::error::Error for MetadataError {}

/// Reads the metadata at the start of `bytes`, refusing what nodes refuse, in the same order.
///
/// # Errors
/// Fewer than [`METADATA_SIZE_BYTES`] bytes, wrong magic bytes, an unsupported version, or
/// an unknown network.
pub(crate) fn decode_metadata(bytes: &[u8]) -> Result<SnapshotMetadata, MetadataError> {
    let truncated = MetadataError::Truncated {
        available_bytes: bytes.len(),
    };
    let mut reader = ByteReader::new(bytes);
    let magic: [u8; MAGIC_SIZE_BYTES] = reader.read_array().map_err(|_| truncated)?;
    if magic != SNAPSHOT_MAGIC_BYTES {
        return Err(MetadataError::BadMagic { found: magic });
    }
    let version = reader.read_u16_le().map_err(|_| truncated)?;
    if version != SNAPSHOT_FORMAT_VERSION {
        return Err(MetadataError::UnsupportedVersion { found: version });
    }
    let message_start: [u8; MESSAGE_START_SIZE_BYTES] =
        reader.read_array().map_err(|_| truncated)?;
    let Some(network) = network_of(message_start) else {
        return Err(MetadataError::UnknownNetwork { message_start });
    };
    let base_block_hash: [u8; BLOCK_HASH_SIZE_BYTES] =
        reader.read_array().map_err(|_| truncated)?;
    let coin_count = reader.read_u64_le().map_err(|_| truncated)?;
    Ok(SnapshotMetadata {
        network,
        base_block_hash: BlockHash::from_hash(Hash256::from_bytes(base_block_hash)),
        coin_count,
    })
}

/// The bytes a node writes for `metadata`; `None` for a network no snapshot names.
pub(crate) fn encode_metadata(metadata: &SnapshotMetadata) -> Option<[u8; METADATA_SIZE_BYTES]> {
    let message_start = message_start_of(metadata.network)?;
    let mut encoded = Vec::with_capacity(METADATA_SIZE_BYTES);
    encoded.extend_from_slice(&SNAPSHOT_MAGIC_BYTES);
    encoded.extend_from_slice(&SNAPSHOT_FORMAT_VERSION.to_le_bytes());
    encoded.extend_from_slice(&message_start);
    encoded.extend_from_slice(metadata.base_block_hash.as_hash().as_bytes());
    encoded.extend_from_slice(&metadata.coin_count.to_le_bytes());
    let mut bytes = [0_u8; METADATA_SIZE_BYTES];
    for (target, source) in bytes.iter_mut().zip(encoded) {
        *target = source;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(network: Network) -> SnapshotMetadata {
        SnapshotMetadata {
            network,
            base_block_hash: BlockHash::from_hash(Hash256::from_bytes([0x42; 32])),
            coin_count: 7,
        }
    }

    #[test]
    fn inverse_the_metadata_of_every_network_reads_back() {
        for (network, _) in MESSAGE_STARTS {
            let written = encode_metadata(&metadata(network)).unwrap();
            assert_eq!(decode_metadata(&written), Ok(metadata(network)));
        }
    }

    #[test]
    fn breaking_metadata_cut_short_is_refused_with_its_length() {
        let written = encode_metadata(&metadata(Network::Mainnet)).unwrap();
        for available_bytes in 0..METADATA_SIZE_BYTES {
            assert_eq!(
                decode_metadata(&written[..available_bytes]),
                Err(MetadataError::Truncated { available_bytes })
            );
        }
    }
}
