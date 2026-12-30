// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Reading a QR code with a camera, which runs only while the dialog that
//! asked for it is open.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gst::prelude::{DeviceExt, *};
use gtk::{gdk, gio, glib};

use super::add_network::{body, dialog, error_label, own, show_error};

/// From the camera's frames to the picture and the reader. Each takes the
/// newest frame it has time for.
const PIPELINE: &str = "decodebin name=decode ! videoconvert ! tee name=frames \
    frames. ! queue leaky=downstream max-size-buffers=1 ! videoconvert \
        ! gtk4paintablesink name=view sync=false \
    frames. ! queue leaky=downstream max-size-buffers=1 ! videoconvert \
        ! video/x-raw,format=GRAY8 \
        ! appsink name=reader sync=false drop=true max-buffers=1";

/// A camera, and how to open it.
pub struct Camera {
    pub name: String,
    pub open: Box<dyn Fn() -> Result<gst::Element, glib::BoolError>>,
}

/// The computer's cameras, looked for off the main thread: it takes opening
/// each.
pub async fn cameras() -> Vec<Camera> {
    let devices = gio::spawn_blocking(|| {
        let monitor = gst::DeviceMonitor::new();
        monitor.add_filter(Some("Video/Source"), None);
        if monitor.start().is_err() {
            return Vec::new();
        }
        let devices = monitor.devices();
        monitor.stop();
        devices.into_iter().collect::<Vec<gst::Device>>()
    });
    devices
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|d| Camera {
            name: d.display_name().into(),
            open: Box::new(move || d.create_element(None)),
        })
        .collect()
}

/// The text of the first QR code in a picture of `stride` bytes a row, a
/// byte a pixel.
fn read(luma: &[u8], width: usize, height: usize, stride: usize) -> Option<String> {
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(width, height, |x, y| {
        luma.get(y * stride + x).copied().unwrap_or(0)
    });
    let grids = image.detect_grids();
    grids.iter().find_map(|g| Some(g.decode().ok()?.1))
}

/// A camera at work. Dropping it turns the camera off.
struct Running {
    pipeline: gst::Pipeline,
    _watch: gst::bus::BusWatchGuard,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

struct Scanner {
    cameras: Vec<Camera>,
    running: RefCell<Option<Running>>,
    view: gtk::Picture,
    error: gtk::Label,
    /// Each text read, from GStreamer's thread.
    texts: async_channel::Sender<String>,
}

impl Scanner {
    /// Turns on the camera at `at`, and the one before it off.
    fn start(self: &Rc<Self>, at: usize) {
        self.running.take();
        self.view.set_paintable(gdk::Paintable::NONE);
        show_error(&self.error, "");
        let Some(camera) = self.cameras.get(at) else {
            return;
        };
        match self.run(camera) {
            Ok(running) => {
                self.running.replace(Some(running));
            }
            Err(e) => self.fail(&e.to_string()),
        }
    }

    fn fail(&self, why: &str) {
        self.running.take();
        self.view.set_paintable(gdk::Paintable::NONE);
        show_error(&self.error, &format!("The camera doesn't work: {why}"));
    }

    fn run(self: &Rc<Self>, camera: &Camera) -> Result<Running, Box<dyn std::error::Error>> {
        let source = (camera.open)()?;
        let pipeline = gst::parse::launch(PIPELINE)?
            .downcast::<gst::Pipeline>()
            .map_err(|_| "GStreamer made no pipeline")?;
        let part = |name| pipeline.by_name(name).ok_or("GStreamer lost a part");
        pipeline.add(&source)?;
        source.link(&part("decode")?)?;
        let paintable = part("view")?.property::<gdk::Paintable>("paintable");
        self.view.set_paintable(Some(&paintable));
        let reader = part("reader")?
            .downcast::<gst_app::AppSink>()
            .map_err(|_| "GStreamer's appsink isn't one")?;
        let texts = self.texts.clone();
        reader.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some(text) = read_sample(&sample) {
                        // A full channel holds one still to be looked at.
                        let _ = texts.try_send(text);
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        let weak = Rc::downgrade(self);
        let watch = pipeline
            .bus()
            .ok_or("the pipeline has no bus")?
            .add_watch_local(move |_, message| {
                if let gst::MessageView::Error(e) = message.view()
                    && let Some(scanner) = weak.upgrade()
                {
                    tracing::warn!(debug = ?e.debug(), "the camera failed");
                    scanner.fail(&e.error().to_string());
                }
                glib::ControlFlow::Continue
            })?;
        let running = Running {
            pipeline,
            _watch: watch,
        };
        running.pipeline.set_state(gst::State::Playing)?;
        Ok(running)
    }
}

fn read_sample(sample: &gst::Sample) -> Option<String> {
    let info = sample.caps()?.structure(0)?;
    let size = |name| info.get::<i32>(name).ok().and_then(|n| n.try_into().ok());
    let (width, height): (usize, usize) = (size("width")?, size("height")?);
    let frame = sample.buffer()?.map_readable().ok()?;
    let stride = frame.len().checked_div(height)?;
    read(&frame, width, height, stride)
}

/// Shows what the first of `cameras` sees until `found` takes the text of a
/// QR code, or says why it isn't the one.
pub fn show(
    parent: &impl IsA<gtk::Widget>,
    cameras: Vec<Camera>,
    found: impl Fn(&str) -> Result<(), &'static str> + 'static,
) {
    let content = body();
    let shown = dialog("Scan a QR Code", &content);
    if cameras.is_empty() {
        content.append(
            &adw::StatusPage::builder()
                .icon_name("camera-disabled-symbolic")
                .title("No Camera")
                .description("No camera was found on this computer. Paste the token instead.")
                .css_classes(["compact"])
                .build(),
        );
        shown.present(Some(parent));
        return;
    }
    content.append(
        &gtk::Label::builder()
            .label("Hold the code on your other device's screen up to the camera.")
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build(),
    );
    let view = gtk::Picture::builder()
        .height_request(280)
        .content_fit(gtk::ContentFit::Contain)
        .alternative_text("What the camera sees")
        .css_classes(["scanner"])
        .build();
    content.append(&view);
    let error = error_label();
    content.append(&error);
    let names: Vec<&str> = cameras.iter().map(|c| c.name.as_str()).collect();
    let choice = gtk::DropDown::from_strings(&names);
    choice.set_halign(gtk::Align::Center);
    choice.set_visible(cameras.len() > 1);
    choice.set_tooltip_text(Some("Camera"));
    choice.update_property(&[gtk::accessible::Property::Label("Camera")]);
    content.append(&choice);

    let (texts, read) = async_channel::bounded::<String>(1);
    let scanner = Rc::new(Scanner {
        cameras,
        running: RefCell::default(),
        view,
        error: error.clone(),
        texts,
    });
    let weak = Rc::downgrade(&scanner);
    choice.connect_selected_notify(move |choice| {
        if let Some(scanner) = weak.upgrade() {
            scanner.start(usize::try_from(choice.selected()).unwrap_or(0));
        }
    });
    scanner.start(0);
    let weak = Rc::downgrade(&scanner);
    shown.connect_closed(move |_| {
        if let Some(scanner) = weak.upgrade() {
            scanner.running.take();
        }
    });
    own(&shown, scanner);
    let weak = shown.downgrade();
    // It ends with the scanner, which holds the other end.
    glib::spawn_future_local(async move {
        while let Ok(text) = read.recv().await {
            let Some(dialog) = weak.upgrade() else { return };
            match found(&text) {
                Ok(()) => {
                    dialog.force_close();
                    return;
                }
                Err(e) => show_error(&error, e),
            }
        }
    });
    shown.present(Some(parent));
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// A code of `text`, `scale` pixels a module, padded to `stride`.
    fn draw(text: &str, scale: usize) -> (Vec<u8>, usize, usize) {
        let code = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).unwrap();
        let side = usize::try_from(code.size()).unwrap();
        let size = (side + 8) * scale;
        let stride = size.next_multiple_of(4);
        let mut luma = vec![255; stride * size];
        for (i, pixel) in luma.iter_mut().enumerate() {
            let (x, y) = ((i % stride) / scale, i / stride / scale);
            let at = |v: usize| v.checked_sub(4).and_then(|v| i32::try_from(v).ok());
            if let (Some(x), Some(y)) = (at(x), at(y))
                && code.get_module(x, y)
            {
                *pixel = 20;
            }
        }
        (luma, size, stride)
    }

    #[test]
    fn a_code_as_long_as_a_token_reads() {
        let text = crate::stories::fixtures::pairing_token(&"a".repeat(900));
        for (text, scale) in [("hello", 3), (&text, 3)] {
            let (luma, size, stride) = draw(text, scale);
            assert_eq!(read(&luma, size, size, stride).as_deref(), Some(text));
        }
        assert_eq!(read(&[0; 64 * 64], 64, 64, 64), None);
    }
}
