// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The swarm controllers by name.

use super::Control;

/// The default controller's name.
pub(crate) const LEGACY: &str = "legacy";

/// The closed-loop controller's name, every real node's.
pub(crate) const FLOW: &str = "flow";

/// A new controller of one runner.
type Make = fn() -> Control;

/// Each controller's name and how it is made.
const CONTROLLERS: &[(&str, Make)] = &[
    (LEGACY, || Control::Legacy(Box::default())),
    ("pull", || {
        Control::Other(Box::new(super::pull::Controller::new()))
    }),
    (FLOW, || {
        Control::Other(Box::new(super::flow::Controller::new()))
    }),
];

/// The registered name equal to `name`, if there is one.
pub(crate) fn name(name: &str) -> Option<&'static str> {
    CONTROLLERS.iter().map(|(n, _)| *n).find(|n| *n == name)
}

/// The registered names.
pub fn names() -> impl Iterator<Item = &'static str> {
    CONTROLLERS.iter().map(|(n, _)| *n)
}

/// A new controller by `name`, if there is one of it.
pub(crate) fn make(name: &str) -> Option<Control> {
    CONTROLLERS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, make)| make())
}
