// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Being in the listing of what plays, so it stays listed.

use std::cell::Cell;
use std::rc::Rc;

use gtk::glib;
use strims_proto::network::v1::directory::directory_frontend_methods::{
    Join, Part, Publish, Unpublish,
};
use strims_proto::network::v1::directory::{
    FrontendJoinRequest, FrontendPartRequest, FrontendPublishRequest, FrontendUnpublishRequest,
    Listing, ListingQuery, listing, listing_query,
};

use super::Ctx;
use crate::api::{Api, ApiError};

#[derive(Clone, Copy)]
enum State {
    Entering,
    In(u64),
    Left,
}

#[derive(Clone)]
struct Place {
    api: Api,
    network_key: Vec<u8>,
    listing: Listing,
}

impl Place {
    /// A site's stream is listed by its viewers: each publishes it.
    fn published(&self) -> bool {
        matches!(self.listing.content, Some(listing::Content::Embed(_)))
    }

    async fn enter(&self) -> Result<u64, ApiError> {
        let network_key = self.network_key.clone();
        let listing = self.listing.clone();
        if self.published() {
            let req = FrontendPublishRequest {
                network_key,
                listing: Some(listing),
            };
            return Ok(self.api.call::<Publish>(req).await?.id);
        }
        let query = Some(ListingQuery {
            query: Some(listing_query::Query::Listing(listing)),
        });
        let req = FrontendJoinRequest { network_key, query };
        Ok(self.api.call::<Join>(req).await?.id)
    }

    /// It fails if the listing ended first, which leaves it too.
    async fn leave(&self, id: u64) {
        let network_key = self.network_key.clone();
        if self.published() {
            let req = FrontendUnpublishRequest { network_key, id };
            let _ = self.api.call::<Unpublish>(req).await;
        } else {
            let req = FrontendPartRequest { network_key, id };
            let _ = self.api.call::<Part>(req).await;
        }
    }
}

/// A place in a listing. Dropping it leaves, also while still entering.
pub struct Member {
    state: Rc<Cell<State>>,
    place: Place,
}

impl Member {
    /// Enters `listing`, and calls `entered` with its id unless it was left
    /// first.
    pub fn enter(
        ctx: &Ctx,
        network_key: &[u8],
        listing: &Listing,
        entered: impl FnOnce(u64) + 'static,
    ) -> Member {
        let place = Place {
            api: ctx.api.clone(),
            network_key: network_key.to_vec(),
            listing: listing.clone(),
        };
        let state = Rc::new(Cell::new(State::Entering));
        glib::spawn_future_local({
            let (ctx, state, place) = (ctx.clone(), state.clone(), place.clone());
            async move {
                let id = match place.enter().await {
                    Ok(id) => id,
                    // It plays without the directory counting us in.
                    Err(e) => {
                        tracing::warn!(error = %e, "couldn't enter the listing");
                        if place.published() && !matches!(state.get(), State::Left) {
                            ctx.toast(&format!("The stream isn't listed: {e}"));
                        }
                        return;
                    }
                };
                if matches!(state.get(), State::Left) {
                    place.leave(id).await;
                } else {
                    state.set(State::In(id));
                    entered(id);
                }
            }
        });
        Member { state, place }
    }
}

impl Drop for Member {
    fn drop(&mut self) {
        if let State::In(id) = self.state.replace(State::Left) {
            let place = self.place.clone();
            glib::spawn_future_local(async move { place.leave(id).await });
        }
    }
}
