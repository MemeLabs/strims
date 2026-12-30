// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What the settings' pages are made of: pages that load as they show, forms
//! that check and save, and lists.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gio, glib};
use strims_proto::service::UnaryMethod;

use super::fields::{Field, Row, texts};
use crate::api::ApiError;
use crate::ui::{Ctx, confirm, icon_button, spawn_for};

/// The settings' navigation. Clones share it.
#[derive(Clone)]
pub struct Nav {
    pub ctx: Ctx,
    /// Weak, as its pages hold this.
    pub view: glib::WeakRef<adw::NavigationView>,
}

impl Nav {
    pub fn push(&self, page: &Page) {
        page.form.0.ctx.replace(Some(self.ctx.clone()));
        if let Some(view) = self.view.upgrade() {
            view.push(&page.page);
        }
    }

    pub fn pop(&self) {
        if let Some(view) = self.view.upgrade() {
            view.pop();
        }
    }

    pub fn pop_to_root(&self) {
        if let Some(view) = self.view.upgrade() {
            view.pop_to_tag("root");
        }
    }

    /// Puts `page` in the place of the one shown.
    pub fn replace(&self, page: &Page) {
        page.form.0.ctx.replace(Some(self.ctx.clone()));
        if let Some(view) = self.view.upgrade() {
            let mut stack: Vec<adw::NavigationPage> = view
                .navigation_stack()
                .iter::<adw::NavigationPage>()
                .flatten()
                .collect();
            stack.pop();
            stack.push(page.page.clone());
            view.replace(&stack);
        }
    }
}

/// A page of the settings. Clones share it.
#[derive(Clone)]
pub struct Page {
    pub page: adw::NavigationPage,
    pub form: Form,
    content: gtk::Box,
    header: adw::HeaderBar,
}

impl Page {
    pub fn new(title: &str) -> Page {
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .margin_top(18)
            .margin_bottom(24)
            .margin_start(12)
            .margin_end(12)
            .build();
        let form = Form::default();
        content.append(&form.0.failure);
        let clamp = adw::Clamp::builder()
            .maximum_size(560)
            .child(&content)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&clamp)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        let view = adw::ToolbarView::builder().content(&scroll).build();
        let header = adw::HeaderBar::new();
        view.add_top_bar(&header);
        let page = adw::NavigationPage::builder()
            .title(title)
            .child(&view)
            .build();
        // The form lives as long as its page.
        page.connect_showing({
            let form = form.clone();
            move |_| form.0.refresh()
        });
        Page {
            page,
            form,
            content,
            header,
        }
    }

    pub fn add(&self, widget: &impl IsA<gtk::Widget>) {
        self.content.append(widget);
    }

    /// A place in the page for groups that come and go.
    pub fn section(&self) -> gtk::Box {
        let section = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .visible(false)
            .build();
        self.add(&section);
        section
    }

    /// Rows that aren't the form's.
    pub fn group(&self, title: &str, rows: &[&dyn Row]) -> adw::PreferencesGroup {
        let group = group(title);
        for row in rows {
            group.add(&row.widget());
        }
        self.add(&group);
        group
    }

    /// Rows of the page's form.
    pub fn fields(&self, title: &str, rows: &[&dyn Field]) -> adw::PreferencesGroup {
        let group = self.form.group(title, rows);
        self.add(&group);
        group
    }

    /// A button in the header.
    pub fn header_button(&self, icon: &str, label: &str, f: impl Fn() + 'static) {
        let button = icon_button(icon, label);
        button.connect_clicked(move |_| f());
        self.header.pack_end(&button);
    }

    /// Runs `load` each time the page shows: first, and again when one over
    /// it closes. It is given what loads the page again. The form can't be
    /// used until it succeeds. What still loads as the page goes is dropped,
    /// with the rows it holds.
    pub fn on_show<F>(&self, load: impl Fn(Rc<dyn Fn()>) -> F + 'static)
    where
        F: Future<Output = Result<(), ApiError>> + 'static,
    {
        let form = Rc::downgrade(&self.form.0);
        let page = self.page.downgrade();
        let loader = Rc::new(Loader(Box::new(move |reload| {
            let Some(page) = page.upgrade() else { return };
            let (load, form) = (load(reload), form.clone());
            spawn_for(&page, async move {
                let res = load.await;
                if let Some(form) = form.upgrade() {
                    form.loaded(res.err().as_ref());
                }
            });
        })));
        self.form.0.ready.set(false);
        self.form.0.loader.replace(Rc::downgrade(&loader));
        self.form.0.refresh();
        self.page.connect_showing(move |_| loader.run());
    }

    /// The button that sends the form: `send` sends it once its fields'
    /// checks pass, then `done` runs with what it gave.
    pub fn submit<T, F>(
        &self,
        label: &str,
        send: impl Fn() -> F + 'static,
        done: impl Fn(T) + 'static,
    ) where
        T: 'static,
        F: Future<Output = Result<T, ApiError>> + 'static,
    {
        let button = gtk::Button::builder()
            .label(label)
            .halign(gtk::Align::Center)
            .css_classes(["suggested-action", "pill"])
            .build();
        let form = &self.form.0;
        let weak = Rc::downgrade(form);
        button.connect_clicked(move |_| {
            if let Some(form) = weak.upgrade() {
                form.send();
            }
        });
        // The user may have left the page while it was sent, and what
        // follows moves on from it.
        let page = self.page.downgrade();
        let done = Rc::new(move |value| {
            if page.upgrade().is_some_and(|p| is_open(&p)) {
                done(value);
            }
        });
        form.sender.replace(Some(Rc::new(move || {
            let (res, done) = (send(), done.clone());
            Box::pin(async move {
                let value = res.await?;
                Ok(Box::new(move || done(value)) as Box<dyn FnOnce()>)
            })
        })));
        form.button.replace(Some(button.clone()));
        form.refresh();
        self.add(&form.error);
        self.add(&button);
    }

    /// As [`submit`](Self::submit), for a form of what is stored: there is
    /// nothing to save until the user changes it.
    pub fn save<T, F>(&self, send: impl Fn() -> F + 'static, done: impl Fn(T) + 'static)
    where
        T: 'static,
        F: Future<Output = Result<T, ApiError>> + 'static,
    {
        self.form.0.stored.set(true);
        self.submit("Save", send, done);
    }

    /// What follows a save that leaves the page open: it says so, and loads
    /// the form as it was stored.
    pub fn saved(&self, ctx: &Ctx) -> impl Fn(()) + 'static {
        let (ctx, form) = (ctx.clone(), Rc::downgrade(&self.form.0));
        move |()| {
            ctx.toast("Saved");
            if let Some(form) = form.upgrade() {
                form.reload();
            }
        }
    }
}

/// Whether the page is the one its navigation shows.
fn is_open(page: &adw::NavigationPage) -> bool {
    page.ancestor(adw::NavigationView::static_type())
        .and_downcast::<adw::NavigationView>()
        .and_then(|view| view.visible_page())
        .is_some_and(|shown| shown == *page)
}

fn group(title: &str) -> adw::PreferencesGroup {
    adw::PreferencesGroup::builder()
        .title(glib::markup_escape_text(title))
        .build()
}

/// Loads a page, given what loads it again.
struct Loader(Box<dyn Fn(Rc<dyn Fn()>)>);

impl Loader {
    fn run(self: &Rc<Self>) {
        // Weak, as the rows it loads hold this.
        let again = Rc::downgrade(self);
        (self.0)(Rc::new(move || {
            if let Some(loader) = again.upgrade() {
                loader.run();
            }
        }));
    }
}

type Local<T> = Pin<Box<dyn Future<Output = T>>>;
/// Finds what is wrong with a field.
type Check = Rc<dyn Fn() -> Local<Option<String>>>;
/// Sends the form, giving what to do then.
type Sender = Rc<dyn Fn() -> Local<Result<Box<dyn FnOnce()>, ApiError>>>;

/// A field of a form, and the line under it that says what is wrong.
struct Entry {
    row: gtk::Widget,
    input: gtk::Widget,
    group: adw::PreferencesGroup,
    line: adw::PreferencesRow,
    label: gtk::Label,
    check: Option<Check>,
    /// The user changed it since its last check.
    unchecked: Cell<bool>,
}

/// A page's fields: whether they can be used, what is wrong with them, and
/// sending them. Clones share it. What its fields hold has to hold it
/// weakly.
#[derive(Clone)]
pub struct Form(Rc<Inner>);

pub struct Inner {
    entries: RefCell<Vec<Entry>>,
    groups: RefCell<Vec<adw::PreferencesGroup>>,
    /// Shows why the page didn't load, and loads it again.
    failure: gtk::Box,
    why: gtk::Label,
    /// Shows why it wasn't sent.
    error: gtk::Label,
    button: RefCell<Option<gtk::Button>>,
    sender: RefCell<Option<Sender>>,
    loader: RefCell<Weak<Loader>>,
    /// Says why it wasn't sent once its page is gone.
    ctx: RefCell<Option<Ctx>>,
    /// Its values are what is stored, or it has none to load.
    ready: Cell<bool>,
    sending: Cell<bool>,
    /// Its values are set by the page, not the user.
    filling: Cell<bool>,
    /// It shows what is stored, so sending it needs a change.
    stored: Cell<bool>,
    /// Counts the user's changes, and those that are saved.
    edits: Cell<u64>,
    clean: Cell<u64>,
}

impl Default for Form {
    fn default() -> Form {
        let label = || {
            gtk::Label::builder()
                .css_classes(["error"])
                .wrap(true)
                .xalign(0.0)
                .build()
        };
        let why = label();
        why.set_hexpand(true);
        let failure = gtk::Box::builder().spacing(12).visible(false).build();
        let again = gtk::Button::builder()
            .label("Try Again")
            .valign(gtk::Align::Center)
            .build();
        failure.append(&why);
        failure.append(&again);
        let error = label();
        error.set_visible(false);
        let form = Rc::new(Inner {
            entries: RefCell::default(),
            groups: RefCell::default(),
            failure,
            why,
            error,
            button: RefCell::default(),
            sender: RefCell::default(),
            loader: RefCell::new(Weak::new()),
            ctx: RefCell::default(),
            ready: Cell::new(true),
            sending: Cell::new(false),
            filling: Cell::new(false),
            stored: Cell::new(false),
            edits: Cell::new(0),
            clean: Cell::new(0),
        });
        let weak = Rc::downgrade(&form);
        again.connect_clicked(move |_| {
            if let Some(form) = weak.upgrade() {
                form.reload();
            }
        });
        Form(form)
    }
}

impl Form {
    pub fn downgrade(&self) -> WeakForm {
        WeakForm(Rc::downgrade(&self.0))
    }

    /// A group of the form's fields, for the page to place.
    pub fn group(&self, title: &str, rows: &[&dyn Field]) -> adw::PreferencesGroup {
        let group = group(title);
        for field in rows {
            let row = field.widget();
            group.add(&row);
            let label = gtk::Label::builder()
                .css_classes(["error", "caption"])
                .wrap(true)
                .xalign(0.0)
                .margin_top(6)
                .margin_bottom(6)
                .margin_start(12)
                .margin_end(12)
                .build();
            let line = adw::PreferencesRow::builder()
                .child(&label)
                .activatable(false)
                .selectable(false)
                .focusable(false)
                .visible(false)
                .build();
            group.add(&line);
            if let Some(under) = field.under() {
                group.add(&under);
            }
            self.watch(*field, &row, &line);
            self.0.entries.borrow_mut().push(Entry {
                row,
                input: field.input(),
                group: group.clone(),
                line,
                label,
                check: None,
                unchecked: Cell::new(false),
            });
        }
        self.0.groups.borrow_mut().push(group.clone());
        self.0.refresh();
        group
    }

    fn watch(&self, field: &dyn Field, row: &gtk::Widget, line: &adw::PreferencesRow) {
        let weak = Rc::downgrade(&self.0);
        let key = line.downgrade();
        field.on_edit(Rc::new({
            let weak = weak.clone();
            move || {
                let Some(form) = weak.upgrade().filter(|f| !f.filling.get()) else {
                    return;
                };
                form.mark_line(key.upgrade().as_ref(), None);
                form.edits.set(form.edits.get() + 1);
                form.refresh();
            }
        }));
        let key = line.downgrade();
        field.on_refuse(Rc::new({
            let weak = weak.clone();
            move |why| {
                if let Some(form) = weak.upgrade() {
                    form.tell(key.upgrade().as_ref(), why);
                }
            }
        }));
        for text in texts(row) {
            let weak = weak.clone();
            text.connect_activate(move |_| {
                if let Some(form) = weak.upgrade() {
                    form.send();
                }
            });
        }
        // Only what the user has been in and changed: a form that opens
        // says nothing yet.
        let leave = gtk::EventControllerFocus::new();
        let key = line.downgrade();
        leave.connect_leave(move |_| {
            if let Some(form) = weak.upgrade() {
                form.left(key.upgrade().as_ref());
            }
        });
        row.add_controller(leave);
    }

    /// Adds a group of the form's fields to a page's section.
    pub fn add(&self, to: &gtk::Box, title: &str, rows: &[&dyn Field]) -> adw::PreferencesGroup {
        let group = self.group(title, rows);
        to.append(&group);
        to.set_visible(true);
        group
    }

    /// Takes a group of its fields out of the form.
    pub fn remove(&self, group: &adw::PreferencesGroup) {
        self.0.entries.borrow_mut().retain(|e| e.group != *group);
        self.0.groups.borrow_mut().retain(|g| g != group);
        if let Some(parent) = group.parent().and_downcast::<gtk::Box>() {
            parent.remove(group);
            parent.set_visible(parent.first_child().is_some());
        }
        self.edited();
    }

    /// The user changed something that isn't a field.
    pub fn edited(&self) {
        if !self.0.filling.get() {
            self.0.edits.set(self.0.edits.get() + 1);
            self.0.refresh();
        }
    }

    /// Sets the fields to what is stored, unless the user changed them.
    pub fn fill(&self, set: impl FnOnce()) {
        if self.0.changed() {
            return;
        }
        self.0.filling.set(true);
        set();
        self.0.filling.set(false);
    }

    /// Only shows its fields, from here on.
    pub fn lock(&self) {
        for group in self.0.groups.take() {
            group.set_sensitive(false);
        }
    }

    /// Counts the user's changes so far.
    pub fn edits(&self) -> u64 {
        self.0.edits.get()
    }

    /// The first `edits` changes are stored now.
    pub fn clean(&self, edits: u64) {
        self.0.clean.set(edits);
        self.0.refresh();
    }

    /// Has `check` say what is wrong with a field, before the form is sent
    /// and as the user leaves the field.
    pub fn check(&self, field: &impl Row, check: impl Fn() -> Option<String> + 'static) {
        self.check_later(field, move || std::future::ready(check()));
    }

    /// As [`check`](Self::check), for one that takes a while.
    pub fn check_later<F>(&self, field: &impl Row, check: impl Fn() -> F + 'static)
    where
        F: Future<Output = Option<String>> + 'static,
    {
        let row = field.widget();
        for e in self.0.entries.borrow_mut().iter_mut() {
            if e.row == row {
                e.check = Some(Rc::new(move || Box::pin(check())));
                return;
            }
        }
    }

    /// Says what is wrong with a field, or that nothing is.
    pub fn mark(&self, field: &impl Row, why: Option<&str>) {
        let row = field.widget();
        let line = self
            .0
            .entries
            .borrow()
            .iter()
            .find(|e| e.row == row)
            .map(|e| e.line.clone());
        self.0.mark_line(line.as_ref(), why);
    }
}

/// A form that what it holds can hold.
#[derive(Clone)]
pub struct WeakForm(Weak<Inner>);

impl WeakForm {
    pub fn upgrade(&self) -> Option<Form> {
        self.0.upgrade().map(Form)
    }
}

impl Inner {
    fn changed(&self) -> bool {
        self.edits != self.clean
    }

    fn refresh(&self) {
        let ready = self.ready.get();
        for group in self.groups.borrow().iter() {
            group.set_sensitive(ready);
        }
        if let Some(button) = &*self.button.borrow() {
            let due = !self.stored.get() || self.changed();
            button.set_sensitive(ready && due && !self.sending.get());
        }
    }

    fn reload(&self) {
        let loader = self.loader.borrow().upgrade();
        if let Some(loader) = loader {
            loader.run();
        }
    }

    fn loaded(&self, error: Option<&ApiError>) {
        self.ready.set(error.is_none());
        self.failure.set_visible(error.is_some());
        self.why
            .set_label(&error.map(ToString::to_string).unwrap_or_default());
        self.refresh();
    }

    fn mark_line(&self, line: Option<&adw::PreferencesRow>, why: Option<&str>) {
        for e in self.entries.borrow().iter() {
            if Some(&e.line) != line {
                continue;
            }
            e.unchecked.set(why.is_none());
            e.label.set_label(why.unwrap_or_default());
            e.line.set_visible(why.is_some());
            if why.is_some() {
                e.row.add_css_class("error");
                e.input.update_state(&[gtk::accessible::State::Invalid(
                    gtk::AccessibleInvalidState::True,
                )]);
                e.input
                    .update_relation(&[gtk::accessible::Relation::DescribedBy(&[e
                        .label
                        .upcast_ref()])]);
            } else {
                e.row.remove_css_class("error");
                e.input.reset_state(gtk::AccessibleState::Invalid);
                e.input.reset_relation(gtk::AccessibleRelation::DescribedBy);
            }
        }
    }

    /// As [`mark_line`](Self::mark_line), for a field that may not have the
    /// focus: a screen reader says it.
    fn tell(&self, line: Option<&adw::PreferencesRow>, why: &str) {
        self.mark_line(line, Some(why));
        if let Some(line) = line {
            announce(line.upcast_ref(), why);
        }
    }

    fn left(self: &Rc<Self>, line: Option<&adw::PreferencesRow>) {
        let found = self
            .entries
            .borrow()
            .iter()
            .find(|e| Some(&e.line) == line && e.unchecked.get())
            .and_then(|e| Some((e.line.clone(), e.check.clone()?)));
        let Some((line, check)) = found.filter(|_| self.ready.get()) else {
            return;
        };
        let (form, edits) = (self.clone(), self.edits.get());
        glib::spawn_future_local(async move {
            if let Some(why) = check().await
                && form.edits.get() == edits
            {
                form.tell(Some(&line), &why);
            }
        });
    }

    /// Checks every field, then sends the form if none is wrong.
    fn send(self: &Rc<Self>) {
        let sender = self.sender.borrow().clone();
        let due = !self.stored.get() || self.changed();
        let Some(sender) = sender.filter(|_| self.ready.get() && due && !self.sending.get()) else {
            return;
        };
        self.sending.set(true);
        self.error.set_visible(false);
        let button = self.button.borrow().clone();
        // It loses the focus while it can't be used.
        let button = button.filter(gtk::prelude::WidgetExt::has_focus);
        self.refresh();
        let form = self.clone();
        glib::spawn_future_local(async move {
            let edits = form.edits.get();
            let res = if form.valid().await {
                Some(sender().await)
            } else {
                None
            };
            form.sending.set(false);
            if matches!(res, Some(Ok(_))) {
                form.clean.set(edits);
            }
            form.refresh();
            match res {
                Some(Ok(done)) => done(),
                Some(Err(e)) => {
                    let why = e.to_string();
                    form.error.set_label(&why);
                    form.error.set_visible(true);
                    if form.error.is_mapped() && form.error.is_sensitive() {
                        announce(form.error.upcast_ref(), &why);
                    } else if let Some(ctx) = &*form.ctx.borrow() {
                        ctx.toast(&format!("Couldn't save your changes: {why}"));
                    }
                }
                None => {}
            }
            if let Some(button) = button
                && button.root().is_some_and(|r| r.focus().is_none())
            {
                form.refocus(&button);
            }
        });
    }

    /// Gives the focus back to the button, or what is before it.
    fn refocus(&self, button: &gtk::Button) {
        if !button.grab_focus() {
            let last = self.entries.borrow().last().map(|e| e.input.clone());
            if let Some(input) = last {
                input.grab_focus();
            }
        }
    }

    /// Marks every wrong field, and goes to the first.
    async fn valid(&self) -> bool {
        let checks: Vec<_> = self
            .entries
            .borrow()
            .iter()
            .filter(|e| e.row.is_sensitive())
            .filter_map(|e| Some((e.row.clone(), e.line.clone(), e.check.clone()?)))
            .collect();
        let mut first = None;
        for (row, line, check) in checks {
            let why = check().await;
            self.mark_line(Some(&line), why.as_deref());
            if why.is_some() {
                first.get_or_insert(row);
            }
        }
        if let Some(row) = &first
            && !row.grab_focus()
        {
            row.child_focus(gtk::DirectionType::TabForward);
        }
        first.is_none()
    }
}

pub fn invalid<T>(why: &str) -> Result<T, ApiError> {
    Err(ApiError::new(why))
}

/// What is wrong with text that has to be there.
pub fn required(text: &str, why: &str) -> Option<String> {
    text.trim().is_empty().then(|| why.to_owned())
}

/// Has a screen reader say what shows away from the focus.
fn announce(at: &gtk::Widget, what: &str) {
    at.announce(what, gtk::AccessibleAnnouncementPriority::Medium);
}

/// A group whose rows are what a call listed.
#[derive(Clone)]
pub struct List {
    group: adw::PreferencesGroup,
    rows: Rc<RefCell<Vec<gtk::Widget>>>,
    empty: String,
}

impl List {
    pub fn new(page: &Page, title: &str, empty: &str) -> List {
        List {
            group: page.group(title, &[]),
            rows: Rc::default(),
            empty: empty.to_owned(),
        }
    }

    /// Lists `rows`. The user stays where they were in the list.
    pub fn set(&self, rows: Vec<adw::ActionRow>) {
        let old = self.rows.take();
        let focus = self.group.root().and_then(|r| r.focus());
        let at = focus.and_then(|f| old.iter().position(|r| f == *r || f.is_ancestor(r)));
        let scroll = self
            .group
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
            .map(|s| s.vadjustment());
        let top = scroll.as_ref().map(AdjustmentExt::value);
        for row in old {
            self.group.remove(&row);
        }
        let mut rows: Vec<gtk::Widget> = rows.into_iter().map(Cast::upcast).collect();
        if rows.is_empty() {
            rows.push(
                adw::ActionRow::builder()
                    .title(&self.empty)
                    .sensitive(false)
                    .build()
                    .upcast(),
            );
        }
        for row in &rows {
            self.group.add(row);
        }
        if let Some(row) = at.and_then(|at| rows.get(at).or(rows.last())) {
            row.grab_focus();
        }
        if let (Some(scroll), Some(top)) = (scroll, top) {
            scroll.set_value(top);
        }
        self.rows.replace(rows);
    }
}

/// Adds a button to a row that asks, calls `M`, then loads the page again.
pub fn delete<M: UnaryMethod>(
    row: &adw::ActionRow,
    ctx: &Ctx,
    what: &str,
    reload: &Rc<dyn Fn()>,
    req: M::Request,
) where
    M::Request: Clone + Send,
    M::Response: Send,
{
    let button = icon_button("user-trash-symbolic", &format!("Delete {what}"));
    button.set_valign(gtk::Align::Center);
    let heading = format!("Delete {what}?");
    let (ctx, reload) = (ctx.clone(), reload.clone());
    button.connect_clicked(move |b| {
        let (b, heading, req) = (b.clone(), heading.clone(), req.clone());
        let (ctx, reload) = (ctx.clone(), reload.clone());
        glib::spawn_future_local(async move {
            if confirm(&b, &heading, "This can't be undone.", "Delete").await
                && ctx
                    .call_or_toast::<M>(req, "Couldn't delete it")
                    .await
                    .is_some()
            {
                reload();
            }
        });
    });
    row.add_suffix(&button);
}

/// Adds a menu of calls to a row, each loading the page again after.
pub struct Actions {
    menu: gio::Menu,
    group: gio::SimpleActionGroup,
    ctx: Ctx,
    reload: Rc<dyn Fn()>,
}

impl Actions {
    pub fn new(row: &adw::ActionRow, ctx: &Ctx, reload: &Rc<dyn Fn()>) -> Actions {
        let menu = gio::Menu::new();
        let group = gio::SimpleActionGroup::new();
        let button = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("Actions")
            .menu_model(&menu)
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label("Actions")]);
        button.insert_action_group("row", Some(&group));
        row.add_suffix(&button);
        Actions {
            menu,
            group,
            ctx: ctx.clone(),
            reload: reload.clone(),
        }
    }

    pub fn call<M: UnaryMethod>(&self, label: &str, req: M::Request) -> &Actions
    where
        M::Request: Clone + Send,
        M::Response: Send,
    {
        let (ctx, reload) = (self.ctx.clone(), self.reload.clone());
        self.run(label, move || {
            let (ctx, reload, req) = (ctx.clone(), reload.clone(), req.clone());
            glib::spawn_future_local(async move {
                if ctx.call_or_toast::<M>(req, "That failed").await.is_some() {
                    reload();
                }
            });
        })
    }

    pub fn run(&self, label: &str, f: impl Fn() + 'static) -> &Actions {
        let id = format!("a{}", self.menu.n_items());
        let action = gio::SimpleAction::new(&id, None);
        action.connect_activate(move |_, _| f());
        self.group.add_action(&action);
        self.menu.append(Some(label), Some(&format!("row.{id}")));
        self
    }
}

/// Formats a time in seconds since the epoch.
pub fn date(secs: i64) -> String {
    glib::DateTime::from_unix_local(secs)
        .and_then(|t| t.format("%x %H:%M"))
        .map(Into::into)
        .unwrap_or_default()
}
