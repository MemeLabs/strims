// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The profiles this device signed in to, and the key that seals their
//! session tokens. Both are files only their owner can read: with the two,
//! a token signs in without the password.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use prost::Message;
use strims_proto::auth::v1::LinkedProfile;

#[derive(Clone, PartialEq, prost::Message)]
struct Profiles {
    #[prost(message, repeated, tag = "1")]
    profiles: Vec<LinkedProfile>,
}

/// The linked profiles of a data directory.
pub struct Logins {
    dir: PathBuf,
    profiles: Vec<LinkedProfile>,
}

impl Logins {
    /// Opens `dir`, made if it doesn't exist.
    pub fn open(dir: &Path) -> io::Result<Logins> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let profiles = match fs::read(dir.join("logins")) {
            Ok(bytes) => {
                Profiles::decode(bytes.as_slice())
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
                    .profiles
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        Ok(Logins {
            dir: dir.to_owned(),
            profiles,
        })
    }

    pub fn profiles(&self) -> &[LinkedProfile] {
        &self.profiles
    }

    /// The key that seals session tokens, drawn the first time.
    pub fn session_key(&self) -> io::Result<[u8; 32]> {
        let path = self.dir.join("session_key");
        match fs::read(&path) {
            Ok(bytes) => bytes.try_into().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "the session key isn't 32 bytes")
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let mut key = [0; 32];
                getrandom::fill(&mut key).map_err(io::Error::other)?;
                write_private(&path, &key)?;
                Ok(key)
            }
            Err(e) => Err(e),
        }
    }

    /// Stores a sign-in at `address`. A sign-in that returned no
    /// credentials leaves those stored for the profile.
    pub fn put(&mut self, mut profile: LinkedProfile, address: &str) -> io::Result<()> {
        profile.server_address = address.to_owned();
        let same = |p: &&mut LinkedProfile| p.name == profile.name && p.server_address == address;
        match self.profiles.iter_mut().find(same) {
            Some(_) if profile.credentials.is_none() => return Ok(()),
            Some(prev) => {
                profile.id = prev.id;
                *prev = profile;
            }
            None => {
                profile.id = self.profiles.iter().map(|p| p.id).max().unwrap_or(0) + 1;
                self.profiles.push(profile);
            }
        }
        self.write()
    }

    /// Forgets the profile `id` on this device. Its store is kept.
    pub fn remove(&mut self, id: u64) -> io::Result<()> {
        self.profiles.retain(|p| p.id != id);
        self.write()
    }

    fn write(&self) -> io::Result<()> {
        let profiles = Profiles {
            profiles: self.profiles.clone(),
        };
        write_private(&self.dir.join("logins"), &profiles.encode_to_vec())
    }
}

/// Replaces the file at `path` whole, readable by its owner alone.
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::os::unix::fs::PermissionsExt;

    use strims_proto::auth::v1::linked_profile::{Credentials, Token};

    use super::*;

    fn profile(name: &str, token: Option<u8>) -> LinkedProfile {
        LinkedProfile {
            name: name.into(),
            credentials: token.map(|t| {
                Credentials::Token(Token {
                    token: vec![t],
                    ..Default::default()
                })
            }),
            ..Default::default()
        }
    }

    #[test]
    fn logins_persist_and_only_their_owner_reads_them() {
        let dir = std::env::temp_dir().join(format!("strims-logins-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut logins = Logins::open(&dir).unwrap();
        let key = logins.session_key().unwrap();
        logins.put(profile("alice", Some(1)), "").unwrap();
        logins.put(profile("alice", Some(2)), "wss://a").unwrap();
        logins.put(profile("alice", Some(3)), "").unwrap();
        logins.put(profile("alice", None), "").unwrap();

        let mut logins = Logins::open(&dir).unwrap();
        assert_eq!(logins.session_key().unwrap(), key);
        let stored: Vec<_> = logins
            .profiles()
            .iter()
            .map(|p| (p.id, p.server_address.as_str(), p.credentials.clone()))
            .collect();
        assert_eq!(
            stored,
            [
                (1, "", profile("", Some(3)).credentials),
                (2, "wss://a", profile("", Some(2)).credentials),
            ]
        );
        for file in ["logins", "session_key"] {
            let mode = fs::metadata(dir.join(file)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{file}");
        }
        logins.remove(1).unwrap();
        assert_eq!(Logins::open(&dir).unwrap().profiles().len(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
