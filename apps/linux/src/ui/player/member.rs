// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Being in the listing of what plays, so it stays listed.

use std::cell::{Cell, RefCell};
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

/// The places a player is in, or on its way into or out of. The directory
/// counts a host in a listing once, so a listing has one place here, whose
/// calls take turns: leaving late would end a newer stay.
#[derive(Clone, Default)]
pub struct Members(Rc<RefCell<Vec<Rc<Seat>>>>);

struct Seat {
    ctx: Ctx,
    place: Place,
    wanted: Cell<bool>,
    id: Cell<Option<u64>>,
    /// Told the id, unless it is left first.
    entered: RefCell<Option<Box<dyn FnOnce(u64)>>>,
    /// Its calls are being made.
    busy: Cell<bool>,
}

/// A stay in a listing. Dropping it leaves, also while still entering.
pub struct Member {
    seats: Members,
    seat: Rc<Seat>,
}

impl Members {
    /// Enters `listing`, and calls `entered` with its id unless it was left
    /// first. The last stay in it is over.
    pub fn enter(
        &self,
        ctx: &Ctx,
        network_key: &[u8],
        listing: &Listing,
        entered: impl FnOnce(u64) + 'static,
    ) -> Member {
        let mut seats = self.0.borrow_mut();
        let same =
            |s: &&Rc<Seat>| s.place.network_key == network_key && s.place.listing == *listing;
        let known = seats.iter().find(same).cloned();
        let seat = known.unwrap_or_else(|| {
            let seat = Rc::new(Seat {
                ctx: ctx.clone(),
                place: Place {
                    api: ctx.api.clone(),
                    network_key: network_key.to_vec(),
                    listing: listing.clone(),
                },
                wanted: Cell::default(),
                id: Cell::default(),
                entered: RefCell::default(),
                busy: Cell::default(),
            });
            seats.push(seat.clone());
            seat
        });
        drop(seats);
        seat.wanted.set(true);
        seat.entered.replace(Some(Box::new(entered)));
        self.settle(&seat);
        Member {
            seats: self.clone(),
            seat,
        }
    }

    /// Makes a seat's calls until it is as wanted.
    fn settle(&self, seat: &Rc<Seat>) {
        if seat.busy.replace(true) {
            return;
        }
        let (seats, seat) = (self.clone(), seat.clone());
        glib::spawn_future_local(async move {
            seat.settle().await;
            seat.busy.set(false);
            if seat.id.get().is_none() {
                seats.0.borrow_mut().retain(|s| !Rc::ptr_eq(s, &seat));
            }
        });
    }
}

impl Seat {
    async fn settle(&self) {
        loop {
            match (self.wanted.get(), self.id.get()) {
                (true, Some(id)) => {
                    let entered = self.entered.take();
                    if let Some(entered) = entered {
                        entered(id);
                    }
                    return;
                }
                (true, None) => match self.place.enter().await {
                    Ok(id) => self.id.set(Some(id)),
                    // It plays without the directory counting us in.
                    Err(e) => {
                        tracing::warn!(error = %e, "couldn't enter the listing");
                        if self.place.published() && self.wanted.get() {
                            self.ctx.toast(&format!("The stream isn't listed: {e}"));
                        }
                        return;
                    }
                },
                (false, Some(id)) => {
                    self.id.set(None);
                    self.place.leave(id).await;
                }
                (false, None) => return,
            }
        }
    }
}

impl Drop for Member {
    fn drop(&mut self) {
        self.seat.wanted.set(false);
        self.seat.entered.take();
        self.seats.settle(&self.seat);
    }
}
