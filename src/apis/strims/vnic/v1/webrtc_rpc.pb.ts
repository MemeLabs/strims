// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { default as strims_rpc_Host, UnaryCallOptions as strims_rpc_UnaryCallOptions } from "@memelabs/protobuf/lib/rpc/host";
import type strims_rpc_Service from "@memelabs/protobuf/lib/rpc/service";
import type { Call as strims_rpc_Call } from "@memelabs/protobuf/lib/apis/strims/rpc/rpc.pb";

import {
  type IGetWebRTCListenRequest as strims_vnic_v1_IGetWebRTCListenRequest,
  GetWebRTCListenRequest as strims_vnic_v1_GetWebRTCListenRequest,
  GetWebRTCListenResponse as strims_vnic_v1_GetWebRTCListenResponse,
  type ISetWebRTCListenRequest as strims_vnic_v1_ISetWebRTCListenRequest,
  SetWebRTCListenRequest as strims_vnic_v1_SetWebRTCListenRequest,
  SetWebRTCListenResponse as strims_vnic_v1_SetWebRTCListenResponse,
} from "./webrtc.pb";

/** The running node's WebRTC interface. */
export interface WebRTCFrontendService {
  getListen(req: strims_vnic_v1_GetWebRTCListenRequest, call: strims_rpc_Call): Promise<strims_vnic_v1_GetWebRTCListenResponse> | strims_vnic_v1_GetWebRTCListenResponse;
  setListen(req: strims_vnic_v1_SetWebRTCListenRequest, call: strims_rpc_Call): Promise<strims_vnic_v1_SetWebRTCListenResponse> | strims_vnic_v1_SetWebRTCListenResponse;
}

export class UnimplementedWebRTCFrontendService implements WebRTCFrontendService {
  // eslint-disable-next-line @typescript-eslint/no-unused-vars
  getListen(req: strims_vnic_v1_GetWebRTCListenRequest, call: strims_rpc_Call): Promise<strims_vnic_v1_GetWebRTCListenResponse> | strims_vnic_v1_GetWebRTCListenResponse { throw new Error("not implemented"); }
  // eslint-disable-next-line @typescript-eslint/no-unused-vars
  setListen(req: strims_vnic_v1_SetWebRTCListenRequest, call: strims_rpc_Call): Promise<strims_vnic_v1_SetWebRTCListenResponse> | strims_vnic_v1_SetWebRTCListenResponse { throw new Error("not implemented"); }
}

export const registerWebRTCFrontendService = (host: strims_rpc_Service, service: WebRTCFrontendService): void => {
  host.registerMethod<strims_vnic_v1_GetWebRTCListenRequest, strims_vnic_v1_GetWebRTCListenResponse>("strims.vnic.v1.WebRTCFrontend.GetListen", (req, call) => service.getListen(req, call), strims_vnic_v1_GetWebRTCListenRequest);
  host.registerMethod<strims_vnic_v1_SetWebRTCListenRequest, strims_vnic_v1_SetWebRTCListenResponse>("strims.vnic.v1.WebRTCFrontend.SetListen", (req, call) => service.setListen(req, call), strims_vnic_v1_SetWebRTCListenRequest);
}

/** The running node's WebRTC interface. */
export class WebRTCFrontendClient {
  constructor(private readonly host: strims_rpc_Host) {}

  public getListen(req?: strims_vnic_v1_IGetWebRTCListenRequest, opts?: strims_rpc_UnaryCallOptions): Promise<strims_vnic_v1_GetWebRTCListenResponse> {
    return this.host.expectOne(this.host.call("strims.vnic.v1.WebRTCFrontend.GetListen", new strims_vnic_v1_GetWebRTCListenRequest(req)), strims_vnic_v1_GetWebRTCListenResponse, opts);
  }

  public setListen(req?: strims_vnic_v1_ISetWebRTCListenRequest, opts?: strims_rpc_UnaryCallOptions): Promise<strims_vnic_v1_SetWebRTCListenResponse> {
    return this.host.expectOne(this.host.call("strims.vnic.v1.WebRTCFrontend.SetListen", new strims_vnic_v1_SetWebRTCListenRequest(req)), strims_vnic_v1_SetWebRTCListenResponse, opts);
  }
}

