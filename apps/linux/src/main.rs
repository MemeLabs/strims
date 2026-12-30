// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The app: `strims [--data-dir DIR]`.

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
    let mut args = std::env::args().skip(1);
    let mut data_dir = glib::user_data_dir().join("strims");
    // A store has one node: a second instance on it only shows the first.
    let mut flags = gio::ApplicationFlags::FLAGS_NONE;
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next()) {
            ("--data-dir", Some(dir)) => {
                data_dir = PathBuf::from(dir);
                flags = gio::ApplicationFlags::NON_UNIQUE;
            }
            _ => {
                eprintln!("usage: strims [--data-dir DIR]");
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
    app.connect_activate({
        let node = node.clone();
        move |app| {
            if let Some(window) = app.active_window() {
                window.present();
                return;
            }
            match open(app, &data_dir) {
                Ok((window, started)) => {
                    node.replace(Some(started));
                    window.window().present();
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
                }
            }
        }
    });
    let code = app.run_with_args::<&str>(&[]);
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
