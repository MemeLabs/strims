// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The native storybook: `strims-storybook [--light] [FILTER]` lists the
//! stories whose names hold FILTER in a window of buttons;
//! `strims-storybook --shoot DIR [--light] [--shard I/N] [FILTER]` holds
//! them still and saves each as a PNG of the X display's corner, by
//! ImageMagick's import, printing `ok`, `unstable` (no two pictures in a row
//! matched) or `FAILED` and its name; `strims-storybook --names [FILTER]`
//! prints the names alone, and `strims-storybook --diff BASE HEAD OUT`
//! compares two directories' PNGs of the same names, a line of JSON each,
//! and saves the marked differences in OUT.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use strims_linux::picture::Picture;
use strims_linux::prefs::Scheme;
use strims_linux::stories::{self, Story, fixtures};
use strims_linux::ui::{self, still};

/// How long a story settles before its picture.
const SETTLE: Duration = Duration::from_millis(700);
/// How far apart a story's pictures are, and how many it has to match two.
const AGAIN: Duration = Duration::from_millis(100);
const PICTURES: usize = 10;
/// How many times as long its emotes may take to be drawn.
const DRAWN: usize = 50;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (mut scheme, mut dir, mut filter) = (Scheme::Dark, None, String::new());
    let (mut shard, mut names) = ((0, 1), false);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--light" => scheme = Scheme::Light,
            "--shoot" => dir = args.next().map(PathBuf::from),
            "--names" => names = true,
            "--shard" => {
                let of = args.next().unwrap_or_default();
                let of = of.split_once('/').map(|(i, n)| (i.parse(), n.parse()));
                let Some((Ok(i), Ok(n @ 1..))) = of else {
                    eprintln!("--shard takes I/N");
                    return ExitCode::from(2);
                };
                shard = (i, n);
            }
            "--diff" => {
                let (Some(base), Some(head), Some(out)) = (args.next(), args.next(), args.next())
                else {
                    eprintln!("--diff takes BASE, HEAD and OUT");
                    return ExitCode::from(2);
                };
                return match diff(base.as_ref(), head.as_ref(), out.as_ref()) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        eprintln!("{e}");
                        ExitCode::FAILURE
                    }
                };
            }
            _ => filter = arg,
        }
    }
    let stories: Vec<&'static Story> = stories::all()
        .filter(|s| s.name.contains(&filter))
        .enumerate()
        .filter(|(i, _)| i % shard.1 == shard.0)
        .map(|(_, s)| s)
        .collect();
    if names {
        for story in stories {
            println!("{}", story.name);
        }
        return ExitCode::SUCCESS;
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
    let failed = Rc::new(Cell::new(false));
    app.connect_activate({
        let failed = failed.clone();
        move |app| match dir.clone() {
            Some(dir) => {
                still::hold(fixtures::EPOCH / 1000);
                let (app, stories, failed) = (app.clone(), stories.clone(), failed.clone());
                // Held from here: the app ends once nothing keeps it.
                let hold = app.hold();
                glib::spawn_future_local(async move {
                    for story in stories {
                        let shot = shoot(&app, story, scheme, &dir).await;
                        failed.set(failed.get() || shot.is_err());
                        match shot {
                            Ok(true) => println!("ok {}", story.name),
                            Ok(false) => println!("unstable {}", story.name),
                            Err(e) => println!("FAILED {}: {e}", story.name),
                        }
                    }
                    drop(hold);
                });
            }
            None => list(app, stories.clone(), scheme),
        }
    });
    let code = app.run_with_args::<&str>(&[]);
    if failed.get() {
        return ExitCode::FAILURE;
    }
    ExitCode::from(code.get())
}

fn window(app: &adw::Application, title: &str) -> adw::ApplicationWindow {
    adw::ApplicationWindow::builder()
        .application(app)
        .title(title)
        .build()
}

fn list(app: &adw::Application, stories: Vec<&'static Story>, scheme: Scheme) {
    let rows = gtk::ListBox::builder()
        .css_classes(["navigation-sidebar"])
        .build();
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

/// Saves a story's picture, and says whether it held still.
async fn shoot(
    app: &adw::Application,
    story: &'static Story,
    scheme: Scheme,
    dir: &Path,
) -> Result<bool, String> {
    let path = dir.join(format!(
        "{}.png",
        story.name.replace('/', "__").replace(' ', "_")
    ));
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let window = window(app, story.name);
    let after = story.show(&window, scheme);
    window.present();
    glib::timeout_future(SETTLE).await;
    after();
    glib::timeout_future(SETTLE).await;
    if story.name.starts_with("Settings/") {
        // The rows it opens.
        glib::timeout_future(SETTLE * 2).await;
    }
    for _ in 0..DRAWN {
        if !still::is_busy() {
            break;
        }
        glib::timeout_future(AGAIN).await;
    }
    let mut stable = Ok(false);
    let mut last = None;
    for _ in 0..PICTURES {
        match take(story.size, &path).await {
            Ok(picture) if last.as_ref() == Some(&picture) => {
                stable = Ok(true);
                break;
            }
            Ok(picture) => last = Some(picture),
            Err(e) => {
                stable = Err(e.to_string());
                break;
            }
        }
        glib::timeout_future(AGAIN).await;
    }
    window.destroy();
    stable
}

/// A picture of the display's corner, saved too.
async fn take((w, h): (i32, i32), path: &Path) -> Result<Picture, glib::Error> {
    gio::Subprocess::newv(
        &[
            "import".as_ref(),
            "-window".as_ref(),
            "root".as_ref(),
            "-crop".as_ref(),
            format!("{w}x{h}+0+0").as_ref(),
            path.as_os_str(),
        ],
        gio::SubprocessFlags::NONE,
    )?
    .wait_check_future()
    .await?;
    Picture::load(path)
}

fn diff(base: &Path, head: &Path, out: &Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(out)?;
    let mut files: Vec<_> = std::fs::read_dir(head)?
        .map(|f| f.map(|f| f.file_name()))
        .collect::<Result<_, _>>()?;
    files.sort();
    for file in files.iter().filter(|f| base.join(f).is_file()) {
        let (a, b) = (
            Picture::load(&base.join(file))?,
            Picture::load(&head.join(file))?,
        );
        let diff = a.diff(&b);
        if let Some(d) = &diff {
            d.marked.save(&out.join(file))?;
        }
        let (changed, bounds, delta) = diff
            .map(|d| (d.changed, d.bounds, d.delta))
            .unwrap_or_default();
        println!(
            r#"{{"file": {:?}, "sizes": [[{}, {}], [{}, {}]], "changed": {changed}, "box": {bounds:?}, "delta": {delta}}}"#,
            file.to_string_lossy(),
            a.width,
            a.height,
            b.width,
            b.height,
        );
    }
    Ok(())
}
