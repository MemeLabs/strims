// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The worker's entry point.
//!
//! The worker script runs `await init(); start(options, frontend, signal,
//! psi, feeds, lines)` with the ports the window transferred to it. Ports buffer their
//! messages until a handler is attached, so nothing sent before `start` is
//! lost. A `start` that throws is reported to the window as `fatal` by the
//! worker script.
//!
//! `start` opens the profiles in IndexedDB ([`IdbKv`], with no table
//! prefix) through a [`Manager`] on a [`WasmFactory`], and serves the UI's
//! frontend RPC connection on `frontend` ([`frontend::serve`]). A panic
//! posts `{type: "fatal", message}` on `signal`.
//!
//! The PSI worker's script runs `await init(); start_psi(options, port)`
//! instead ([`crate::psi::start_psi`]), and the testbed's lines worker
//! `await init(); start_lines(options, port, out)` ([`start_lines`]).

use std::rc::Rc;

use js_sys::{Object, Reflect};
use rand_core::SeedableRng;
use strims_base::rng::DetRng;
use strims_dao::store::STORE_VERSION;
use strims_session::Manager;
use wasm_bindgen::prelude::*;
use web_sys::MessagePort;

use crate::clock::WasmClock;
use crate::factory::WasmFactory;
use crate::kv::IdbKv;
use crate::options::Options;
use crate::{frontend, runtime};

/// Starts the testbed's lines worker: the line of each of its node's
/// lines' parts that arrive on `port`, posted on `out` (the `e2e` module's
/// docs). `options` are the window's; only `logLevel` applies. A build
/// without the `e2e` feature refuses.
#[wasm_bindgen]
pub fn start_lines(options: JsValue, port: MessagePort, out: MessagePort) -> Result<(), JsValue> {
    let (parsed, _) = Options::parse(&options);
    crate::log::init(parsed.log_level);
    #[cfg(feature = "e2e")]
    {
        crate::e2e::start_lines(port, out);
        Ok(())
    }
    #[cfg(not(feature = "e2e"))]
    {
        drop((port, out));
        Err(js_sys::Error::new("a lines worker needs the e2e build").into())
    }
}

/// The operating system a browser's device record reports: the UI's
/// device list shows it.
pub const DEVICE_OS: &str = "web";

/// The worker's profiles and their sessions.
pub type WasmManager = Manager<IdbKv, WasmFactory, WasmClock>;

/// Starts the worker. `options` are the window's (see
/// [`crate::options`]); `frontend` carries the UI's RPC connection and
/// `signal` the WebRTC signalling with the window. `psi` is the port to
/// the PSI worker, where the profiles' PSI sessions compute
/// ([`crate::psi`]); without one (`undefined` or `null`) they compute in
/// this worker. `feeds` is the port players' feeds open on
/// ([`crate::feed`]), served while a profile runs; without one, players
/// read streams over the frontend RPC. With the `e2e` feature,
/// `options.e2e: true` hands `frontend`, `signal`, `feeds` and `lines`
/// (the port to the testbed's lines worker, [`start_lines`]) to the
/// browser link tests' and the testbed's bare node instead; other nodes
/// take no `lines`.
#[wasm_bindgen]
pub fn start(
    options: JsValue,
    frontend: MessagePort,
    signal: MessagePort,
    psi: Option<MessagePort>,
    feeds: Option<MessagePort>,
    lines: Option<MessagePort>,
) -> Result<(), JsValue> {
    let (parsed, ignored) = Options::parse(&options);
    crate::log::init(parsed.log_level);
    // The `e2e` feature's bare node takes its ports here, before anything
    // opens.
    #[cfg(feature = "e2e")]
    if crate::e2e::requested(&options) {
        crate::e2e::start(frontend, signal, feeds, lines);
        return Ok(());
    }
    drop(lines);
    for line in &ignored {
        tracing::warn!("ignoring an option: {line}");
    }
    set_fatal_hook(&signal);
    let kv = IdbKv::new("", STORE_VERSION);
    set_outdated_hook(&kv, &signal);
    let seed = crate::entropy::seed()
        .map_err(|e| js_sys::Error::new(&format!("drawing a seed from entropy: {e}")))?;
    let manager = Rc::new(WasmManager::new(
        kv,
        WasmFactory::new(&parsed, signal, psi, feeds),
        WasmClock,
        DEVICE_OS,
        DetRng::from_seed(seed),
    ));
    // Detached: the connection lives as long as the window's port.
    drop(runtime::spawn(async move {
        let res = frontend::serve(manager, frontend).await;
        tracing::info!(?res, "frontend disconnected");
    }));
    tracing::info!("strims-wasm worker started");
    Ok(())
}

/// Makes a panic post `{type: "fatal", message}` on `signal`.
fn set_fatal_hook(signal: &MessagePort) {
    let signal = signal.clone();
    crate::log::set_fatal_hook(move |message| {
        let msg = Object::new();
        let _ = Reflect::set(&msg, &"type".into(), &"fatal".into());
        let _ = Reflect::set(&msg, &"message".into(), &message.into());
        let _ = signal.post_message(&msg);
    });
}

/// Makes the store post `{type: "outdated"}` on `signal` once a newer
/// version of the program has opened it.
fn set_outdated_hook(kv: &IdbKv, signal: &MessagePort) {
    let signal = signal.clone();
    kv.on_outdated(move || {
        let msg = Object::new();
        let _ = Reflect::set(&msg, &"type".into(), &"outdated".into());
        let _ = signal.post_message(&msg);
    });
}
