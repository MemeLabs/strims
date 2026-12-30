// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A message's fields as a tree. A new message changes the values in place,
//! so what is open stays open.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::metrics::Node;

struct Item {
    name: String,
    node: RefCell<Rc<Node>>,
    /// Once the item was opened.
    children: OnceCell<gio::ListStore>,
}

type Entries = [(String, Rc<Node>)];

/// The tree's view.
pub struct Tree {
    view: gtk::ListView,
    root: gio::ListStore,
    /// The rows on screen.
    bound: Rc<RefCell<Vec<gtk::ListItem>>>,
}

fn store() -> gio::ListStore {
    gio::ListStore::new::<glib::BoxedAnyObject>()
}

fn with_item<R>(object: Option<glib::Object>, f: impl FnOnce(&Item) -> R) -> Option<R> {
    let object = object.and_downcast::<glib::BoxedAnyObject>()?;
    let item = object.try_borrow::<Item>().ok()?;
    Some(f(&item))
}

/// Makes `list` hold `entries`, keeping the items of the same name and kind.
fn sync(list: &gio::ListStore, entries: &Entries) {
    let mut at = 0;
    for (name, node) in entries {
        let kept = with_item(list.item(at), |item| {
            let open = !item.node.borrow().entries().is_empty();
            if item.name != *name || open == node.entries().is_empty() {
                return false;
            }
            item.node.replace(node.clone());
            if let Some(children) = item.children.get() {
                sync(children, node.entries());
            }
            true
        });
        if kept != Some(true) {
            let item = glib::BoxedAnyObject::new(Item {
                name: name.clone(),
                node: RefCell::new(node.clone()),
                children: OnceCell::new(),
            });
            let replaced = u32::from(at < list.n_items());
            list.splice(at, replaced, &[item]);
        }
        at += 1;
    }
    let rest = list.n_items().saturating_sub(at);
    if rest > 0 {
        list.splice(at, rest, &[] as &[glib::Object]);
    }
}

/// Writes a row's name and value.
fn fill(item: &gtk::ListItem) {
    let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else {
        return;
    };
    let row = item.item().and_downcast::<gtk::TreeListRow>();
    let content = expander.child();
    let name = content.as_ref().and_then(gtk::Widget::first_child);
    let value = content.as_ref().and_then(gtk::Widget::last_child);
    with_item(row.and_then(|r| r.item()), |entry| {
        let text = entry.node.borrow().text();
        for (label, text) in [(name, entry.name.as_str()), (value, text.as_str())] {
            if let Some(label) = label.and_downcast::<gtk::Label>()
                && label.label() != text
            {
                label.set_label(text);
            }
        }
        item.set_accessible_label(&format!("{}: {text}", entry.name));
    });
}

impl Tree {
    pub fn new() -> Tree {
        let root = store();
        let model = gtk::TreeListModel::new(root.clone(), false, false, |object| {
            with_item(Some(object.clone()), |item| {
                let node = item.node.borrow().clone();
                (!node.entries().is_empty()).then(|| {
                    let children = item.children.get_or_init(store);
                    sync(children, node.entries());
                    children.clone().upcast()
                })
            })
            .flatten()
        });
        let bound = Rc::<RefCell<Vec<gtk::ListItem>>>::default();
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            content.append(&gtk::Label::builder().css_classes(["muted"]).build());
            content.append(
                &gtk::Label::builder()
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build(),
            );
            item.set_child(Some(&gtk::TreeExpander::builder().child(&content).build()));
        });
        factory.connect_bind({
            let bound = bound.clone();
            move |_, item| {
                let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                if let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() {
                    expander.set_list_row(item.item().and_downcast_ref::<gtk::TreeListRow>());
                }
                fill(item);
                bound.borrow_mut().push(item.clone());
            }
        });
        factory.connect_unbind({
            let bound = bound.clone();
            move |_, item| {
                let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                if let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() {
                    expander.set_list_row(None);
                }
                bound.borrow_mut().retain(|b| b != item);
            }
        });
        let view = gtk::ListView::builder()
            .model(&gtk::NoSelection::new(Some(model)))
            .factory(&factory)
            .single_click_activate(true)
            .css_classes(["metrics-tree", "monospace"])
            .build();
        view.update_property(&[gtk::accessible::Property::Label("Snapshot")]);
        view.connect_activate(|view, at| {
            let row = view.model().and_then(|m| m.item(at));
            if let Some(row) = row.and_downcast::<gtk::TreeListRow>() {
                row.set_expanded(!row.is_expanded());
            }
        });
        Tree { view, root, bound }
    }

    pub fn widget(&self) -> &gtk::ListView {
        &self.view
    }

    pub fn show(&self, node: &Node) {
        sync(&self.root, node.entries());
        let bound = self.bound.borrow().clone();
        bound.iter().for_each(fill);
    }
}
