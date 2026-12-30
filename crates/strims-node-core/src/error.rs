// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Errors returned by the node API.

use strims_proto::ErrorCoded;
use strims_proto::node::errors::ErrorCode;

/// Errors from [`crate::Node`] calls.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NodeError {
    /// The node task has stopped.
    #[error("node stopped")]
    Stopped,
    #[error("io: {0}")]
    Io(String),
    /// The dial failed before or during the vnic handshake.
    #[error("dial failed: {0}")]
    Dial(String),
    /// The dialed link reached this node.
    #[error("dial failed: the peer is this node")]
    OwnHost,
    #[error("invalid uri: {0}")]
    InvalidUri(String),
    /// No connected peer with this host id.
    #[error("unknown peer")]
    UnknownPeer,
    #[error("unknown swarm")]
    UnknownSwarm,
    /// The swarm writer or reader was closed (or its swarm removed), or the
    /// peer RPC pair was closed.
    #[error("closed")]
    Closed,
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
    /// The peer's RPC channels were already taken.
    #[error("peer rpc already taken")]
    RpcTaken,
    /// A peer RPC channel received more than its buffer holds, so the pair
    /// was closed.
    #[error("peer rpc input overflowed")]
    RpcOverflow,
    /// A change of the same kind is in progress.
    #[error("busy: {0}")]
    Busy(&'static str),
    #[error("config: {0}")]
    Config(String),
    #[error("vnic: {0}")]
    Vnic(#[from] strims_vnic::Error),
    #[error("vpn: {0}")]
    Vpn(#[from] strims_vpn::Error),
    /// A certificate the call was given doesn't decode.
    #[error("certificate: {0}")]
    Certificate(#[from] strims_crypto::Error),
    #[error("ppspp: {0}")]
    Runner(#[from] strims_ppspp::RunnerError),
    #[error("swarm: {0}")]
    Swarm(#[from] strims_ppspp::SwarmError),
}

impl From<std::io::Error> for NodeError {
    fn from(e: std::io::Error) -> NodeError {
        NodeError::Io(e.to_string())
    }
}

/// Errors from [`crate::SwarmReader`] reads and rewinds. Only `Closed` and
/// `Stopped` end the reader; after the others the next read continues.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// The live window moved past unread data; the reader skipped
    /// `skipped` bytes to the window's tail.
    #[error("buffer underrun: skipped {skipped} bytes")]
    Underrun { skipped: u64 },
    /// The publisher reset the stream (a new epoch); reading restarts with
    /// the new stream.
    #[error("stream reset")]
    Reset,
    /// The swarm was removed or closed.
    #[error("closed")]
    Closed,
    /// The node task has stopped.
    #[error("node stopped")]
    Stopped,
    #[error("store: {0}")]
    Store(String),
    /// A rewind left the reader where it was
    /// ([`crate::SwarmReader::rewind`]); reads never return it.
    #[error("rewind refused: {0}")]
    Refused(strims_ppspp::RewindError),
}

impl ErrorCoded for NodeError {
    fn code(&self) -> i32 {
        let code = match self {
            NodeError::Stopped => ErrorCode::Stopped,
            NodeError::Io(_) => ErrorCode::Io,
            NodeError::Dial(_) => ErrorCode::Dial,
            NodeError::OwnHost => ErrorCode::OwnHost,
            NodeError::InvalidUri(_) => ErrorCode::InvalidUri,
            NodeError::UnknownPeer => ErrorCode::UnknownPeer,
            NodeError::UnknownSwarm => ErrorCode::UnknownSwarm,
            NodeError::Closed => ErrorCode::Closed,
            NodeError::Unsupported(_) => ErrorCode::Unsupported,
            NodeError::RpcTaken => ErrorCode::RpcTaken,
            NodeError::RpcOverflow => ErrorCode::RpcOverflow,
            NodeError::Busy(_) => ErrorCode::Busy,
            NodeError::Config(_) => ErrorCode::Config,
            NodeError::Vnic(_) => ErrorCode::Vnic,
            NodeError::Vpn(_) => ErrorCode::Vpn,
            NodeError::Certificate(_) => ErrorCode::Certificate,
            NodeError::Runner(_) => ErrorCode::Runner,
            NodeError::Swarm(_) => ErrorCode::Swarm,
        };
        code.into()
    }
}

impl ErrorCoded for ReadError {
    fn code(&self) -> i32 {
        let code = match self {
            ReadError::Underrun { .. } => ErrorCode::Underrun,
            ReadError::Reset => ErrorCode::Reset,
            ReadError::Closed => ErrorCode::Closed,
            ReadError::Stopped => ErrorCode::Stopped,
            ReadError::Store(_) => ErrorCode::ReadStore,
            ReadError::Refused(_) => ErrorCode::RewindRefused,
        };
        code.into()
    }
}
