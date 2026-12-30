// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

import Reader from "@memelabs/protobuf/lib/pb/reader";
import Writer from "@memelabs/protobuf/lib/pb/writer";


/** A UDP socket the running node takes WebRTC links on. */
export type IWebRTCSocket = {
  /** ip:port, as bound. */
  address?: string;
  /** It takes no new links, and closes when its last ends. */
  draining?: boolean;
}

/** A UDP socket the running node takes WebRTC links on. */
export class WebRTCSocket {
  /** ip:port, as bound. */
  address: string;
  /** It takes no new links, and closes when its last ends. */
  draining: boolean;

  constructor(v?: IWebRTCSocket) {
    this.address = v?.address || "";
    this.draining = v?.draining || false;
  }

  static encode(m: WebRTCSocket, w?: Writer): Writer {
    if (!w) w = new Writer();
    if (m.address.length) w.uint32(10).string(m.address);
    if (m.draining) w.uint32(16).bool(m.draining);
    return w;
  }

  static decode(r: Reader | Uint8Array, length?: number): WebRTCSocket {
    r = r instanceof Reader ? r : new Reader(r);
    const parentEnd = r.enter(length);
    const end = r.end;
    const m = new WebRTCSocket();
    while (r.pos < end) {
      const tag = r.uint32();
      switch (tag >> 3) {
        case 1:
        m.address = r.string();
        break;
        case 2:
        m.draining = r.bool();
        break;
        default:
        r.skipType(tag & 7, tag >>> 3);
        break;
      }
    }
    r.leave(parentEnd);
    return m;
  }
}

export type IGetWebRTCListenRequest = object;

export class GetWebRTCListenRequest {

  constructor(v?: IGetWebRTCListenRequest) {
    void v; // an empty message has no fields to set
  }

  static encode(m: GetWebRTCListenRequest, w?: Writer): Writer {
    if (!w) w = new Writer();
    return w;
  }

  static decode(r: Reader | Uint8Array, length?: number): GetWebRTCListenRequest {
    if (r instanceof Reader && length) r.skip(length);
    return new GetWebRTCListenRequest();
  }
}

export type IGetWebRTCListenResponse = {
  sockets?: IWebRTCSocket[];
}

export class GetWebRTCListenResponse {
  sockets: WebRTCSocket[];

  constructor(v?: IGetWebRTCListenResponse) {
    this.sockets = v?.sockets ? v.sockets.map(v => new WebRTCSocket(v)) : [];
  }

  static encode(m: GetWebRTCListenResponse, w?: Writer): Writer {
    if (!w) w = new Writer();
    for (const v of m.sockets) WebRTCSocket.encode(v, w.uint32(10).fork()).ldelim();
    return w;
  }

  static decode(r: Reader | Uint8Array, length?: number): GetWebRTCListenResponse {
    r = r instanceof Reader ? r : new Reader(r);
    const parentEnd = r.enter(length);
    const end = r.end;
    const m = new GetWebRTCListenResponse();
    while (r.pos < end) {
      const tag = r.uint32();
      switch (tag >> 3) {
        case 1:
        m.sockets.push(WebRTCSocket.decode(r, r.uint32()));
        break;
        default:
        r.skipType(tag & 7, tag >>> 3);
        break;
      }
    }
    r.leave(parentEnd);
    return m;
  }
}

/**
 * Replaces the addresses the running node takes WebRTC links on. They
 * aren't stored: a restarted node is back on those it is configured with.
 * If one can't be bound, nothing changes.
 */
export type ISetWebRTCListenRequest = {
  /** The whole set, each ip:port; port 0 picks one. */
  addresses?: string[];
  /**
   * Close the links on the sockets that go. Unset, they run on, and each
   * socket stays open until its last link ends.
   */
  closeLinks?: boolean;
}

/**
 * Replaces the addresses the running node takes WebRTC links on. They
 * aren't stored: a restarted node is back on those it is configured with.
 * If one can't be bound, nothing changes.
 */
export class SetWebRTCListenRequest {
  /** The whole set, each ip:port; port 0 picks one. */
  addresses: string[];
  /**
   * Close the links on the sockets that go. Unset, they run on, and each
   * socket stays open until its last link ends.
   */
  closeLinks: boolean;

  constructor(v?: ISetWebRTCListenRequest) {
    this.addresses = v?.addresses ? v.addresses : [];
    this.closeLinks = v?.closeLinks || false;
  }

  static encode(m: SetWebRTCListenRequest, w?: Writer): Writer {
    if (!w) w = new Writer();
    for (const v of m.addresses) w.uint32(10).string(v);
    if (m.closeLinks) w.uint32(16).bool(m.closeLinks);
    return w;
  }

  static decode(r: Reader | Uint8Array, length?: number): SetWebRTCListenRequest {
    r = r instanceof Reader ? r : new Reader(r);
    const parentEnd = r.enter(length);
    const end = r.end;
    const m = new SetWebRTCListenRequest();
    while (r.pos < end) {
      const tag = r.uint32();
      switch (tag >> 3) {
        case 1:
        m.addresses.push(r.string())
        break;
        case 2:
        m.closeLinks = r.bool();
        break;
        default:
        r.skipType(tag & 7, tag >>> 3);
        break;
      }
    }
    r.leave(parentEnd);
    return m;
  }
}

export type ISetWebRTCListenResponse = {
  sockets?: IWebRTCSocket[];
}

export class SetWebRTCListenResponse {
  sockets: WebRTCSocket[];

  constructor(v?: ISetWebRTCListenResponse) {
    this.sockets = v?.sockets ? v.sockets.map(v => new WebRTCSocket(v)) : [];
  }

  static encode(m: SetWebRTCListenResponse, w?: Writer): Writer {
    if (!w) w = new Writer();
    for (const v of m.sockets) WebRTCSocket.encode(v, w.uint32(10).fork()).ldelim();
    return w;
  }

  static decode(r: Reader | Uint8Array, length?: number): SetWebRTCListenResponse {
    r = r instanceof Reader ? r : new Reader(r);
    const parentEnd = r.enter(length);
    const end = r.end;
    const m = new SetWebRTCListenResponse();
    while (r.pos < end) {
      const tag = r.uint32();
      switch (tag >> 3) {
        case 1:
        m.sockets.push(WebRTCSocket.decode(r, r.uint32()));
        break;
        default:
        r.skipType(tag & 7, tag >>> 3);
        break;
      }
    }
    r.leave(parentEnd);
    return m;
  }
}

