// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Upgrades of stores at older format versions, which
//! [`ProfileStore::open`](crate::store::ProfileStore::open) runs in one
//! transaction as the profile's device, so the records they change
//! replicate.

use strims_kv::Kv;

use crate::error::Error;
use crate::schema::network::Networks;
use crate::store::{STORE_VERSION, WriteTx};
use crate::table::Table;

/// The oldest store format version this build upgrades.
pub const OLDEST_STORE_VERSION: u32 = 8;

/// Whether this build opens a store at format version `version`.
pub fn readable(version: u32) -> bool {
    (OLDEST_STORE_VERSION..=STORE_VERSION).contains(&version)
}

/// Upgrades the store `tx` writes from format version `from` to the next.
pub(crate) async fn step<K: Kv>(tx: &mut WriteTx<K>, from: u32) -> Result<(), Error> {
    match from {
        // The networks whose server config the store holds are owned.
        8 => {
            for mut n in Networks::get_all(tx).await? {
                if n.server_config.is_some() && !n.owned {
                    n.owned = true;
                    Networks::update(tx, n).await?;
                }
            }
            Ok(())
        }
        // Chat settings without `animate_emotes` follow the system.
        9 => Ok(()),
        _ => Err(Error::UnsupportedStoreVersion { have: from }),
    }
}
