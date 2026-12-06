// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The PPSPP wire format: protocol version 2, plus HAVE_PACE (message type
//! 19), the pace the sender asks of the receiver's HAVEs to it, PUSH_READ
//! (20), how the sender read the latest units the receiver pushed to it,
//! and ANNOUNCE (21), a report on the sender's parents and its own first
//! copies, or a request for the receiver's.
//!
//! A frame is a sequence of channel payloads, each behind a
//! [`ChannelHeader`]. A channel payload is a sequence of messages, each a
//! type byte followed by its body, optionally ended by
//! [`MessageType::End`].
//!
//! Contracts:
//!
//! - Encodings must stay byte-identical to the encoding pinned by
//!   `golden/vectors.txt`: v2's, with a [`SignedIntegrity`] that carries
//!   its unit's count of chunks with data. Quirks included: non-minimal
//!   varints decode, timestamps wrap, a [`Data`] payload may be shorter
//!   than its bin, and an option list may lack its end marker.
//! - Decoding never panics and allocates nothing: [`Reader`] is an iterator
//!   of [`Message`] views whose byte strings (data, hashes, signatures,
//!   swarm ids, handshake options, ANNOUNCE entries and items) borrow from
//!   the input, and re-encoding a decoded message reproduces its input
//!   bytes.
//! - Encoders write into caller buffers. A message that doesn't fit fails
//!   with [`Error::NotEnoughSpace`] and writes nothing, so a frame filler
//!   can stop at the first message that doesn't fit.

mod messages;
mod reader;
mod wire;
mod writer;

#[cfg(test)]
mod messages_test;

use core::fmt;

pub use messages::{
    Ack, Announce, AnnounceEntry, AnnounceIter, AnnounceStream, AnnounceStreams, Cancel,
    ChannelHeader, Data, Delays, EpochOption, Handshake, HandshakeOptions, Have, HavePace,
    Integrity, MAX_ANNOUNCE_ENTRIES, MAX_ANNOUNCE_STREAMS, MAX_DATA_LEN, MAX_PEER_ID,
    MAX_PUSH_READ_UNITS, Message, Ping, Pong, ProtocolOption, ProtocolOptions, ProtocolOptionsIter,
    PushRead, PushReadUnit, Request, SignedIntegrity, Stream, StreamCancel, StreamClose,
    StreamOpen, StreamRequest,
};
pub use reader::{FrameReader, Reader, ReaderConfig};
pub use wire::{uvarint_len, varint_len};
pub use writer::{ChannelWriter, MESSAGE_TYPE_LEN, MessageWriter, Writer};

/// Codec errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// A message type byte with no encoding.
    #[error("unsupported message type")]
    UnsupportedMessageType(u8),
    /// A handshake option type byte with no encoding.
    #[error("unsupported protocol option")]
    UnsupportedProtocolOption(u8),
    /// The message doesn't fit the buffer; nothing was written. The
    /// scheduler relies on this to stop filling a frame.
    #[error("write buffer has insufficient space for message")]
    NotEnoughSpace,
    /// The input ends inside a message or channel payload.
    #[error("message truncated")]
    Truncated,
    /// A varint longer than 64 bits.
    #[error("varint overflows 64 bits")]
    VarintOverflow,
    /// A swarm identifier longer than its 16 bit length prefix allows.
    #[error("swarm identifier too long")]
    SwarmIdentifierTooLong,
    /// An ANNOUNCE past its bounds: too many entries or stream items, a
    /// stream past 16 bits, a parent id of the wrong length, or items out of
    /// increasing stream order.
    #[error("invalid announce")]
    InvalidAnnounce,
    /// A DATA whose bin holds more than
    /// [`MAX_DATA_LEN`](messages::MAX_DATA_LEN) bytes, or fewer than the
    /// zeros it leaves out.
    #[error("invalid data length")]
    InvalidDataLength,
    /// A HAVE_PACE whose pace byte names no [`HavePace`].
    #[error("invalid have pace")]
    InvalidHavePace,
    /// A PUSH_READ whose count is 0 or more than [`MAX_PUSH_READ_UNITS`].
    #[error("invalid push read")]
    InvalidPushRead,
    /// A message the writer doesn't take: a writer of control messages
    /// takes no DATA, INTEGRITY or SIGNED_INTEGRITY. Nothing was written.
    #[error("message refused by the writer")]
    Refused,
}

macro_rules! wire_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident { $( $(#[$vmeta:meta])* $variant:ident = $value:literal => $label:literal, )* }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(u8)]
        pub enum $name {
            $( $(#[$vmeta])* $variant = $value, )*
        }

        impl $name {
            /// The wire value.
            pub const fn as_u8(self) -> u8 {
                self as u8
            }

            /// The variant for a wire value, if it is defined.
            pub const fn from_u8(v: u8) -> Option<$name> {
                match v {
                    $( $value => Some($name::$variant), )*
                    _ => None,
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(match self {
                    $( $name::$variant => $label, )*
                })
            }
        }
    };
}

wire_enum! {
    /// Message type byte. `Display` gives the message name.
    pub enum MessageType {
        Handshake = 1 => "Handshake",
        Restart = 2 => "Restart",
        Data = 3 => "Data",
        Ack = 4 => "Ack",
        Have = 5 => "Have",
        Integrity = 6 => "Integrity",
        SignedIntegrity = 7 => "SignedIntegrity",
        Request = 8 => "Request",
        Cancel = 9 => "Cancel",
        Choke = 10 => "Choke",
        Unchoke = 11 => "Unchoke",
        Ping = 12 => "Ping",
        Pong = 13 => "Pong",
        StreamRequest = 14 => "StreamRequest",
        StreamCancel = 15 => "StreamCancel",
        StreamOpen = 16 => "StreamOpen",
        StreamClose = 17 => "StreamClose",
        // 18 must stay unassigned: it was an ANNOUNCE whose entries
        // didn't name their oldest miss, which a reader can't tell apart.
        HavePace = 19 => "HavePace",
        PushRead = 20 => "PushRead",
        Announce = 21 => "Announce",
        /// Ends a channel payload early. The reader stops at it.
        End = 255 => "End",
    }
}

wire_enum! {
    /// Handshake option type byte.
    ///
    /// `ChunkAddressingMethod` and `SupportedMessages` are defined but have
    /// no encoding; the decoder rejects them with
    /// [`Error::UnsupportedProtocolOption`].
    pub enum ProtocolOptionType {
        Version = 0 => "Version",
        MinimumVersion = 1 => "MinimumVersion",
        SwarmIdentifier = 2 => "SwarmIdentifier",
        ContentIntegrityProtectionMethod = 3 => "ContentIntegrityProtectionMethod",
        MerkleHashTreeFunction = 4 => "MerkleHashTreeFunction",
        LiveSignatureAlgorithm = 5 => "LiveSignatureAlgorithm",
        ChunkAddressingMethod = 6 => "ChunkAddressingMethod",
        LiveWindow = 7 => "LiveWindow",
        SupportedMessages = 8 => "SupportedMessages",
        ChunkSize = 9 => "ChunkSize",
        ChunksPerSignature = 10 => "ChunksPerSignature",
        StreamCount = 11 => "StreamCount",
        Epoch = 12 => "Epoch",
        /// Ends the option list.
        End = 255 => "EndOption",
    }
}
