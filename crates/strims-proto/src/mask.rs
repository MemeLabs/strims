// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Field masks: the fields of a message an answer holds.
//!
//! A mask is a list of paths, each of field names joined by dots
//! (`node.driver`, `node.runner.peers.channels.metrics`): a field of the
//! message, then a field of that field's message, and so on. A path
//! through a repeated field names the field in each element. A path names
//! its field whole, so it selects the whole field when another path
//! extends it, and no path at all selects the whole message.
//!
//! [`Masked`] is generated for every message the build script's mask roots
//! reach (`build/mask.rs`): today `strims.metrics.v1.Metrics`'s.

use std::collections::BTreeMap;
use std::fmt;

/// A mask's paths as a tree of field names; see the [module docs](self).
/// A mask that names no field names the whole message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FieldMask {
    fields: BTreeMap<String, FieldMask>,
}

static WHOLE: FieldMask = FieldMask {
    fields: BTreeMap::new(),
};

impl FieldMask {
    /// The mask of `paths`. Refuses a path with an empty name.
    pub fn parse<S: AsRef<str>>(paths: &[S]) -> Result<FieldMask, MaskError> {
        let mut mask = FieldMask::default();
        for path in paths {
            let path = path.as_ref();
            let names: Vec<&str> = path.split('.').collect();
            if names.iter().any(|n| n.is_empty()) {
                return Err(MaskError::new(path));
            }
            insert(&mut mask.fields, &names);
        }
        Ok(mask)
    }

    /// Whether the mask names its message whole.
    pub fn is_whole(&self) -> bool {
        self.fields.is_empty()
    }

    /// The mask of field `name`, or `None` where the mask leaves it out.
    pub fn field(&self, name: &str) -> Option<&FieldMask> {
        if self.is_whole() {
            Some(&WHOLE)
        } else {
            self.fields.get(name)
        }
    }

    /// The fields the mask names, with each one's mask, in name order:
    /// none where it names the message whole.
    pub fn fields(&self) -> impl Iterator<Item = (&str, &FieldMask)> {
        self.fields.iter().map(|(n, m)| (n.as_str(), m))
    }
}

/// Adds the path `names` to `fields`, a mask's names below one field.
fn insert(fields: &mut BTreeMap<String, FieldMask>, names: &[&str]) {
    let Some((&name, rest)) = names.split_first() else {
        return;
    };
    match fields.get_mut(name) {
        Some(m) if m.is_whole() => {}
        Some(m) if rest.is_empty() => m.fields.clear(),
        Some(m) => insert(&mut m.fields, rest),
        None => {
            let mut m = FieldMask::default();
            insert(&mut m.fields, rest);
            fields.insert(name.to_owned(), m);
        }
    }
}

/// A mask's path that names no field of its message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaskError {
    path: String,
}

impl MaskError {
    fn new(path: &str) -> MaskError {
        MaskError {
            path: path.to_owned(),
        }
    }

    /// The path, from the message the mask was checked against.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The error with field `name`'s path before its own.
    fn within(self, name: &str) -> MaskError {
        MaskError {
            path: format!("{name}.{}", self.path),
        }
    }
}

impl fmt::Display for MaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} names no field", self.path)
    }
}

impl std::error::Error for MaskError {}

/// A message a [`FieldMask`] applies to.
pub trait Masked {
    /// Refuses `mask` where a path names no field of the message: a name
    /// it lacks, or one under a field that isn't a message.
    fn check(mask: &FieldMask) -> Result<(), MaskError>;

    /// Resets the fields `mask` leaves out to their defaults, and applies
    /// a named message field's mask to its message, or to each element of
    /// a repeated one. Fields under a path that names no field are left
    /// as they are: [`Masked::check`] refuses those.
    fn retain(&mut self, mask: &FieldMask);
}

fn check_leaf(name: &str, mask: &FieldMask) -> Result<(), MaskError> {
    match mask.fields().next() {
        None => Ok(()),
        Some((sub, _)) => Err(MaskError::new(sub).within(name)),
    }
}

fn check_message<M: Masked>(name: &str, mask: &FieldMask) -> Result<(), MaskError> {
    M::check(mask).map_err(|e| e.within(name))
}

fn retain_leaf<T: Default>(field: &mut T, mask: Option<&FieldMask>) {
    if mask.is_none() {
        *field = T::default();
    }
}

fn retain_message<M: Masked>(field: &mut Option<M>, mask: Option<&FieldMask>) {
    match (mask, field.as_mut()) {
        (None, _) => *field = None,
        (Some(m), Some(v)) => v.retain(m),
        (Some(_), None) => {}
    }
}

fn retain_repeated<M: Masked>(field: &mut Vec<M>, mask: Option<&FieldMask>) {
    match mask {
        None => field.clear(),
        Some(m) => {
            for v in field {
                v.retain(m);
            }
        }
    }
}

include!(concat!(env!("OUT_DIR"), "/masks.rs"));
