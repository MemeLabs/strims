// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The UI's `strims.vnic.v1.WebRTCFrontend` calls: the running node's
//! WebRTC listen addresses ([`Node::set_webrtc_listen`]).

use std::net::SocketAddr;
use std::rc::Rc;

use strims_proto::ErrorCoded;
use strims_proto::service::{Context, Error as RpcError};
use strims_proto::vnic::v1::{
    self, GetWebRtcListenRequest, GetWebRtcListenResponse, SetWebRtcListenRequest,
    SetWebRtcListenResponse, WebRtcFrontendService, register_web_rtc_frontend_service,
};
use strims_rpc::Router;

use crate::{Node, NodeError, OldLinks, WebRtcSocket};

struct WebRtcFrontend(Node);

/// Serves the WebRTC frontend of `node` on `router`.
pub(crate) fn bind_frontend(router: &Router, node: &Node) {
    let mut router = router.clone();
    register_web_rtc_frontend_service(&mut router, Rc::new(WebRtcFrontend(node.clone())));
}

fn rpc_error(e: NodeError) -> RpcError {
    RpcError::new(e.code(), e.to_string())
}

fn sockets(sockets: Vec<WebRtcSocket>) -> Vec<v1::WebRtcSocket> {
    sockets
        .into_iter()
        .map(|s| v1::WebRtcSocket {
            address: s.addr.to_string(),
            draining: s.draining,
        })
        .collect()
}

impl WebRtcFrontendService for WebRtcFrontend {
    async fn get_listen(
        &self,
        _: &Context,
        _: GetWebRtcListenRequest,
    ) -> Result<GetWebRtcListenResponse, RpcError> {
        Ok(GetWebRtcListenResponse {
            sockets: sockets(self.0.webrtc_sockets().await.map_err(rpc_error)?),
        })
    }

    async fn set_listen(
        &self,
        _: &Context,
        req: SetWebRtcListenRequest,
    ) -> Result<SetWebRtcListenResponse, RpcError> {
        let listen = req
            .addresses
            .iter()
            .map(|a| {
                a.parse::<SocketAddr>()
                    .map_err(|_| NodeError::Config(format!("not an ip:port address: {a:?}")))
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(rpc_error)?;
        let old = if req.close_links {
            OldLinks::Close
        } else {
            OldLinks::Drain
        };
        let set = self.0.set_webrtc_listen(listen, old).await;
        Ok(SetWebRtcListenResponse {
            sockets: sockets(set.map_err(rpc_error)?),
        })
    }
}
