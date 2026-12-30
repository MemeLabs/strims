// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Writes the apps' side of the binding; hack/android/node.sh runs it.

fn main() {
    uniffi::uniffi_bindgen_main()
}
