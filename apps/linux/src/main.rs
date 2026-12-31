// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The app: `strims [--data-dir DIR] [LINK]`.

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use strims_linux::logins::Logins;
use strims_linux::node::{Node, store_path};
use strims_linux::prefs::Prefs;
use strims_linux::ui;
use strims_linux::ui::window::Window;
use strims_svc::Db;

const APP_ID: &str = "gg.strims.Strims";

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn,strims_linux=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    #[allow(clippy::disallowed_methods)]
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
    ui::still::set_desktop(desktop.as_deref());
    let mut args = std::env::args().skip(1);
    let mut data_dir = glib::user_data_dir().join("strims");
    // A store has one node: a second instance on it only shows the first.
    let mut flags = gio::ApplicationFlags::HANDLES_OPEN;
    let mut run = vec![APP_ID.to_owned()];
    while let Some(arg) = args.next() {
        if !arg.starts_with('-') {
            run.push(arg);
            continue;
        }
        match (arg.as_str(), args.next()) {
            ("--data-dir", Some(dir)) => {
                data_dir = PathBuf::from(dir);
                flags |= gio::ApplicationFlags::NON_UNIQUE;
            }
            _ => {
                eprintln!("usage: strims [--data-dir DIR] [LINK]");
                return ExitCode::from(2);
            }
        }
    }
    if let Err(e) = gst::init() {
        tracing::error!(error = %e, "GStreamer didn't start");
        return ExitCode::FAILURE;
    }
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(flags)
        .build();
    app.connect_startup(|_| {
        ui::load_style();
        gtk::Window::set_default_icon_name(APP_ID);
    });
    let node = Rc::new(RefCell::new(None::<Rc<Node>>));
    let shown = Rc::new(RefCell::new(None::<Window>));
    let show = Rc::new({
        let (node, shown) = (node.clone(), shown.clone());
        move |app: &adw::Application| {
            let window = shown.borrow().clone();
            if let Some(window) = window {
                window.window().present();
                return Some(window);
            }
            match open(app, &data_dir) {
                Ok((window, started)) => {
                    node.replace(Some(started));
                    window.window().present();
                    shown.replace(Some(window.clone()));
                    Some(window)
                }
                Err(e) => {
                    let dialog = adw::AlertDialog::new(Some("Strims Can't Start"), Some(&e));
                    dialog.add_response("close", "Close");
                    let app = app.clone();
                    let hold = app.hold();
                    dialog.connect_response(None, move |_, _| {
                        let _ = &hold;
                        app.quit();
                    });
                    dialog.present(gtk::Widget::NONE);
                    None
                }
            }
        }
    });
    app.connect_activate({
        let show = show.clone();
        move |app| drop(show(app))
    });
    app.connect_open(move |app, links, _| {
        if let Some(window) = show(app) {
            for link in links {
                window.open_link(&link.uri());
            }
        }
    });
    let code = app.run_with_args(&run);
    drop(shown.take());
    // The node closes its store before the process ends.
    drop(node.take());
    if code == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn open(app: &adw::Application, data_dir: &std::path::Path) -> Result<(Window, Rc<Node>), String> {
    let failed = |e: std::io::Error| format!("{}: {e}", data_dir.display());
    let logins = Logins::open(data_dir).map_err(failed)?;
    let key = logins.session_key().map_err(failed)?;
    let db = Db::File(store_path(data_dir));
    let node = Rc::new(Node::start(db, key).map_err(failed)?);
    let prefs = Prefs::load(data_dir.join("preferences"));
    Ok((Window::new(app, node.clone(), logins, prefs), node))
}
