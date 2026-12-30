// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The native storybook: `strims-storybook [--light] [FILTER]` lists the
//! stories whose names hold FILTER in a window of buttons;
//! `strims-storybook --shoot DIR [--light] [FILTER]` saves each as a PNG of
//! the X display's corner, by ImageMagick's import, and prints its name.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use strims_linux::prefs::Scheme;
use strims_linux::stories::{STORIES, Story};
use strims_linux::ui;

/// How long a story settles before its picture.
const SETTLE: Duration = Duration::from_millis(700);

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (mut scheme, mut dir, mut filter) = (Scheme::Dark, None, String::new());
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--light" => scheme = Scheme::Light,
            "--shoot" => dir = args.next().map(PathBuf::from),
            _ => filter = arg,
        }
    }
    if let Err(e) = gst::init() {
        eprintln!("GStreamer didn't start: {e}");
        return ExitCode::FAILURE;
    }
    let app = adw::Application::builder()
        .application_id("gg.strims.Storybook")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_startup(move |_| {
        ui::load_style();
        adw::StyleManager::default().set_color_scheme(match scheme {
            Scheme::Light => adw::ColorScheme::ForceLight,
            _ => adw::ColorScheme::ForceDark,
        });
    });
    app.connect_activate(move |app| {
        let stories = STORIES.iter().filter(|s| s.name.contains(&filter));
        match dir.clone() {
            Some(dir) => {
                let (app, stories) = (app.clone(), stories.collect::<Vec<_>>());
                // Held from here: the app ends once nothing keeps it.
                let hold = app.hold();
                glib::spawn_future_local(async move {
                    for story in stories {
                        shoot(&app, story, scheme, &dir).await;
                    }
                    drop(hold);
                });
            }
            None => list(app, stories, scheme),
        }
    });
    let code = app.run_with_args::<&str>(&[]);
    ExitCode::from(code.get())
}

fn window(app: &adw::Application, title: &str) -> adw::ApplicationWindow {
    adw::ApplicationWindow::builder()
        .application(app)
        .title(title)
        .build()
}

fn list<'a>(app: &adw::Application, stories: impl Iterator<Item = &'a Story>, scheme: Scheme)
where
    'a: 'static,
{
    let rows = gtk::ListBox::builder()
        .css_classes(["navigation-sidebar"])
        .build();
    let stories: Vec<&'static Story> = stories.collect();
    for story in &stories {
        rows.append(&gtk::Label::builder().label(story.name).xalign(0.0).build());
    }
    rows.connect_row_activated({
        let app = app.clone();
        move |_, row| {
            let at = usize::try_from(row.index()).ok();
            if let Some(story) = at.and_then(|at| stories.get(at)) {
                let window = window(&app, story.name);
                let after = story.show(&window, scheme);
                window.present();
                glib::timeout_add_local_once(SETTLE, after);
            }
        }
    });
    let view = adw::ToolbarView::builder()
        .content(&gtk::ScrolledWindow::builder().child(&rows).build())
        .build();
    view.add_top_bar(&adw::HeaderBar::new());
    let main = window(app, "Storybook");
    main.set_default_size(320, 800);
    main.set_content(Some(&view));
    main.present();
}

async fn shoot(
    app: &adw::Application,
    story: &'static Story,
    scheme: Scheme,
    dir: &std::path::Path,
) {
    let window = window(app, story.name);
    let after = story.show(&window, scheme);
    window.present();
    glib::timeout_future(SETTLE).await;
    after();
    glib::timeout_future(SETTLE).await;
    if story.name.starts_with("Settings/") {
        // The rows it opens, and their pages' slides.
        glib::timeout_future(SETTLE * 2).await;
    }
    let path = dir.join(format!(
        "{}.png",
        story.name.replace('/', "__").replace(' ', "_")
    ));
    let (w, h) = story.size;
    let _ = std::fs::create_dir_all(dir);
    let shot = gio::Subprocess::newv(
        &[
            "import".as_ref(),
            "-window".as_ref(),
            "root".as_ref(),
            "-crop".as_ref(),
            format!("{w}x{h}+0+0").as_ref(),
            path.as_os_str(),
        ],
        gio::SubprocessFlags::NONE,
    );
    let ok = match shot {
        Ok(p) => p.wait_check_future().await.is_ok(),
        Err(_) => false,
    };
    println!("{} {}", if ok { "ok" } else { "FAILED" }, story.name);
    window.destroy();
}
