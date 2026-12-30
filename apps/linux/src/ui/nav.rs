// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The rail of the user's networks, put in order by dragging, by Alt and
//! the arrows, or by Space, the arrows and Space.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use strims_proto::network::v1::UpdateDisplayOrderRequest;
use strims_proto::network::v1::network_frontend_methods::UpdateDisplayOrder;
use strims_proto::r#type::Image;

use super::{Ctx, Go, add_network, icon_button, images, invite, line};
use crate::networks::Item;
use crate::store::Store;

/// The most peers a badge counts.
const MAX_PEERS: u32 = 500;

struct Rail {
    ctx: Ctx,
    items: gtk::Box,
    rows: RefCell<Vec<Row>>,
    lifted: RefCell<Option<Lifted>>,
}

/// The row being moved by the arrows.
struct Lifted {
    id: u64,
    /// The order that shows, unless another device set one since.
    shown: Vec<u64>,
    /// The order to go back to.
    back: Vec<u64>,
}

struct Row {
    id: u64,
    key: Rc<RefCell<Vec<u8>>>,
    button: gtk::Button,
    gem: gtk::Overlay,
    /// The gem's icon, or the letter in place of one.
    drawn: RefCell<Option<(Option<Image>, String)>>,
    badge: gtk::Label,
    name: gtk::Label,
}

/// The rail; `current` is the key of the network whose directory shows.
pub fn build(ctx: &Ctx, current: &Store<Option<Vec<u8>>>) -> gtk::Widget {
    let items = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let expand = icon_button("sidebar-show-symbolic", "Show network names");
    expand.connect_clicked({
        let ctx = ctx.clone();
        move |_| ctx.set_prefs(|p| p.wide_nav = !p.wide_nav)
    });
    let all = icon_button("view-grid-symbolic", "All networks");
    all.connect_clicked({
        let ctx = ctx.clone();
        move |_| ctx.go(Go::Directory(None))
    });
    let menu = gio::Menu::new();
    menu.append(Some("Create Network"), Some("rail.create"));
    menu.append(Some("Join with Invite"), Some("rail.join"));
    let add = gtk::MenuButton::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add a network")
        .menu_model(&menu)
        .direction(gtk::ArrowType::Right)
        .css_classes(["flat"])
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
    content.append(&expand);
    content.append(&all);
    content.append(&items);
    content.append(&add);
    let root = gtk::ScrolledWindow::builder()
        .child(&content)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::External)
        .css_classes(["network-nav"])
        .build();
    let actions = gio::SimpleActionGroup::new();
    let open: [(&str, fn(&Ctx)); 2] = [
        ("create", add_network::show),
        ("join", |ctx| invite::show(ctx, "")),
    ];
    for (name, open) in open {
        let action = gio::SimpleAction::new(name, None);
        let ctx = ctx.clone();
        action.connect_activate(move |_, _| open(&ctx));
        actions.add_action(&action);
    }
    root.insert_action_group("rail", Some(&actions));

    let rail = Rc::new(Rail {
        ctx: ctx.clone(),
        items,
        rows: RefCell::default(),
        lifted: RefCell::default(),
    });
    let draw: Rc<dyn Fn()> = Rc::new({
        let (ctx, current) = (ctx.clone(), current.clone());
        let root = root.downgrade();
        move || {
            if let Some(root) = root.upgrade() {
                let wide = ctx.prefs.get().wide_nav;
                root.set_width_request(if wide { 200 } else { 60 });
                let tip = if wide {
                    "Hide network names"
                } else {
                    "Show network names"
                };
                expand.set_tooltip_text(Some(tip));
                expand.update_property(&[gtk::accessible::Property::Label(tip)]);
                let current = current.get();
                rail.draw(wide, current.as_deref());
                mark(&all, "current", current.is_none());
            }
        }
    });
    ctx.networks.watch(&root, {
        let draw = draw.clone();
        move |_| draw()
    });
    current.watch(&root, {
        let draw = draw.clone();
        move |_| draw()
    });
    let wide = Cell::new(ctx.prefs.get().wide_nav);
    ctx.prefs.watch(&root, move |p| {
        if wide.replace(p.wide_nav) != p.wide_nav {
            draw();
        }
    });
    root.upcast()
}

fn mark(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

fn count(peers: u32) -> String {
    if peers > MAX_PEERS {
        format!("{MAX_PEERS}+")
    } else {
        peers.to_string()
    }
}

impl Rail {
    /// Brings the rows up to the networks. A network keeps its row, and so
    /// the focus or the drag it has.
    fn draw(self: &Rc<Self>, wide: bool, current: Option<&[u8]>) {
        let networks = self.ctx.networks.get();
        let ordered = networks.ordered();
        let mut rows = self.rows.borrow_mut();
        rows.retain(|row| {
            let kept = ordered.iter().any(|n| n.network.id == row.id);
            if !kept {
                self.items.remove(&row.button);
            }
            kept
        });
        let mut before: Option<gtk::Widget> = None;
        for n in ordered {
            let id = n.network.id;
            if !rows.iter().any(|r| r.id == id) {
                let row = self.row(id);
                self.items.append(&row.button);
                rows.push(row);
            }
            let Some(row) = rows.iter().find(|r| r.id == id) else {
                continue;
            };
            row.update(n, networks.icons.get(&id));
            row.name.set_visible(wide);
            mark(&row.button, "current", Some(n.key.as_slice()) == current);
            if row.button.prev_sibling() != before {
                self.items.reorder_child_after(&row.button, before.as_ref());
            }
            before = Some(row.button.clone().upcast());
        }
    }

    fn row(self: &Rc<Self>, id: u64) -> Row {
        let badge = gtk::Label::builder()
            .css_classes(["badge"])
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .build();
        let gem = gtk::Overlay::new();
        gem.add_overlay(&badge);
        let name = line("", &[]);
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        content.append(&gem);
        content.append(&name);
        let button = gtk::Button::builder()
            .child(&content)
            .css_classes(["flat"])
            .build();
        button.update_property(&[
            gtk::accessible::Property::KeyShortcuts("Space Alt+ArrowUp Alt+ArrowDown"),
            gtk::accessible::Property::Description("Press Space to move it"),
        ]);
        let key = Rc::new(RefCell::new(Vec::new()));
        button.connect_clicked({
            let (ctx, key) = (self.ctx.clone(), key.clone());
            move |_| {
                let key = key.borrow().clone();
                ctx.go(Go::Directory(Some(key)));
            }
        });
        self.connect_keys(&button, id);
        self.connect_drag(&button, id);
        Row {
            id,
            key,
            button,
            gem,
            drawn: RefCell::default(),
            badge,
            name,
        }
    }

    fn connect_drag(self: &Rc<Self>, button: &gtk::Button, id: u64) {
        let drag = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .content(&gdk::ContentProvider::for_value(&id.to_value()))
            .build();
        drag.connect_drag_begin(|source, _| {
            if let Some(w) = source.widget() {
                source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&w))), 20, 20);
                w.add_css_class("dragged");
            }
        });
        drag.connect_drag_end(|source, _, _| {
            if let Some(w) = source.widget() {
                w.remove_css_class("dragged");
            }
        });
        button.add_controller(drag);

        let drop = gtk::DropTarget::new(glib::Type::U64, gdk::DragAction::MOVE);
        drop.set_preload(true);
        // The half of the row the pointer is on is the side it drops to.
        let after = |target: &gtk::DropTarget, y: f64| {
            target
                .widget()
                .is_some_and(|w| y > f64::from(w.height()) / 2.0)
        };
        let show = |target: &gtk::DropTarget, side: Option<bool>| {
            if let Some(w) = target.widget() {
                mark(&w, "drop-before", side == Some(false));
                mark(&w, "drop-after", side == Some(true));
            }
        };
        drop.connect_motion(move |target, _, y| {
            show(target, Some(after(target, y)));
            gdk::DragAction::MOVE
        });
        drop.connect_leave(move |target| show(target, None));
        let weak = Rc::downgrade(self);
        drop.connect_drop(move |target, value, _, y| {
            show(target, None);
            let (Some(rail), Ok(from)) = (weak.upgrade(), value.get::<u64>()) else {
                return false;
            };
            let order = rail.ctx.networks.get().placed(from, id, after(target, y));
            rail.save_moved(order);
            true
        });
        button.add_controller(drop);
    }

    fn connect_keys(self: &Rc<Self>, button: &gtk::Button, id: u64) {
        // Before the button's own Space.
        let keys = gtk::EventControllerKey::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            let handled = weak
                .upgrade()
                .is_some_and(|rail| rail.key(id, key, state.contains(gdk::ModifierType::ALT_MASK)));
            handled.into()
        });
        button.add_controller(keys);
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(self);
        focus.connect_leave(move |_| {
            let weak = weak.clone();
            // Its row may be going, in the middle of a draw.
            glib::idle_add_local_once(move || {
                if let Some(rail) = weak.upgrade() {
                    rail.put_back();
                }
            });
        });
        button.add_controller(focus);
    }

    fn key(&self, id: u64, key: gdk::Key, alt: bool) -> bool {
        let lifted = self.lifted.borrow().as_ref().is_some_and(|l| l.id == id);
        match key {
            gdk::Key::Up | gdk::Key::Down | gdk::Key::KP_Up | gdk::Key::KP_Down
                if lifted || alt =>
            {
                let down = matches!(key, gdk::Key::Down | gdk::Key::KP_Down);
                let order = self.ctx.networks.get().shifted(id, down);
                if lifted {
                    self.preview(order);
                } else {
                    self.save_moved(order);
                }
                self.reveal(id);
                self.say(&format!("{} is {}", self.name(id), self.place(id)));
            }
            gdk::Key::space | gdk::Key::KP_Space if !lifted && !alt => {
                let order = self.ctx.networks.get().order().to_vec();
                self.lifted.replace(Some(Lifted {
                    id,
                    shown: order.clone(),
                    back: order,
                }));
                self.mark_lifted(id, true);
                self.say(&format!(
                    "Moving {}, {}. The arrows move it, Space drops it and Escape puts it back.",
                    self.name(id),
                    self.place(id)
                ));
            }
            gdk::Key::space | gdk::Key::KP_Space | gdk::Key::Return | gdk::Key::KP_Enter
                if lifted =>
            {
                self.lifted.take();
                self.mark_lifted(id, false);
                let order = self.ctx.networks.get().ids();
                self.save(order);
                self.say(&format!("Dropped {}, {}", self.name(id), self.place(id)));
            }
            gdk::Key::Escape if lifted => {
                self.put_back();
                self.reveal(id);
            }
            // It stays in hand until it's dropped.
            gdk::Key::Tab | gdk::Key::ISO_Left_Tab if lifted => {}
            _ => return false,
        }
        true
    }

    /// Shows the order that dropping the row in hand would save.
    fn preview(&self, order: Vec<u64>) {
        if let Some(lifted) = self.lifted.borrow_mut().as_mut() {
            let now = self.ctx.networks.get().order().to_vec();
            if now != lifted.shown {
                lifted.back = now;
            }
            lifted.shown.clone_from(&order);
        }
        self.ctx.networks.update(|n| n.set_order(order));
    }

    fn put_back(&self) {
        let lifted = self.lifted.take();
        if let Some(Lifted { id, shown, back }) = lifted {
            self.mark_lifted(id, false);
            let ours = self.ctx.networks.get().order() == shown;
            if ours {
                self.ctx.networks.update(|n| n.set_order(back));
            }
            self.say(&format!("Put {} back, {}", self.name(id), self.place(id)));
        }
    }

    fn mark_lifted(&self, id: u64, on: bool) {
        if let Some(row) = self.rows.borrow().iter().find(|r| r.id == id) {
            mark(&row.button, "lifted", on);
        }
    }

    /// Scrolls to the row once it's in its new place.
    fn reveal(&self, id: u64) {
        let rows = self.rows.borrow();
        let button = rows.iter().find(|r| r.id == id).map(|r| r.button.clone());
        glib::idle_add_local_once(move || {
            let port = button
                .as_ref()
                .and_then(|b| b.ancestor(gtk::Viewport::static_type()));
            if let (Some(button), Some(port)) = (button, port.and_downcast::<gtk::Viewport>()) {
                port.scroll_to(&button, None);
            }
        });
    }

    /// Saves the order unless it's the one that shows.
    fn save_moved(&self, order: Vec<u64>) {
        if order != self.ctx.networks.get().ids() {
            self.save(order);
        }
    }

    fn save(&self, network_ids: Vec<u64>) {
        self.ctx
            .networks
            .update(|n| n.set_order(network_ids.clone()));
        self.ctx.send::<UpdateDisplayOrder>(
            UpdateDisplayOrderRequest { network_ids },
            "Couldn't save the order",
        );
    }

    fn name(&self, id: u64) -> String {
        let rows = self.rows.borrow();
        let row = rows.iter().find(|r| r.id == id);
        row.map(|r| r.name.label().into()).unwrap_or_default()
    }

    fn place(&self, id: u64) -> String {
        let ids = self.ctx.networks.get().ids();
        let at = ids.iter().position(|&i| i == id).map_or(0, |at| at + 1);
        format!("number {at} of {}", ids.len())
    }

    fn say(&self, text: &str) {
        self.items
            .announce(text, gtk::AccessibleAnnouncementPriority::High);
    }
}

impl Row {
    fn update(&self, n: &Item, icon: Option<&Image>) {
        self.key.replace(n.key.clone());
        self.name.set_label(&n.name);
        self.name.set_tooltip_text(Some(&n.name));
        self.badge.set_label(&count(n.peer_count));
        mark(&self.button, "no-peers", n.peer_count == 0);
        let peers = if n.peer_count == 1 { "peer" } else { "peers" };
        let tip = format!("{} ({} {peers})", n.name, n.peer_count);
        self.button.set_tooltip_text(Some(&tip));
        self.button
            .update_property(&[gtk::accessible::Property::Label(&tip)]);
        let letter: String = n.name.chars().take(1).collect::<String>().to_uppercase();
        let same = matches!(&*self.drawn.borrow(),
            Some((i, l)) if i.as_ref() == icon && *l == letter);
        if same {
            return;
        }
        let gem: gtk::Widget = match icon.and_then(images::image) {
            Some(icon) => gtk::Image::builder()
                .paintable(&icon)
                .pixel_size(40)
                .overflow(gtk::Overflow::Hidden)
                .css_classes(["gem"])
                .build()
                .upcast(),
            None => gtk::Label::builder()
                .label(&letter)
                .css_classes(["gem", "letter"])
                .build()
                .upcast(),
        };
        self.gem.set_child(Some(&gem));
        self.drawn.replace(Some((icon.cloned(), letter)));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_badge_stops_at_500() {
        let shown = [0, 500, 501, u32::MAX].map(super::count);
        assert_eq!(shown, ["0", "500", "500+", "500+"]);
    }
}
