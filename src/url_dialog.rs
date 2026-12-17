use std::rc::Rc;
use std::sync::mpsc::{self, TryRecvError};
use std::time::Duration;

use glib::ControlFlow;
use gtk::prelude::*;
use gtk4 as gtk;

use crate::app::App;
use alcor::formats::UrlOutput;

pub fn open(app: Rc<App>) {
    let window = gtk::Window::builder()
        .title("Import from URL")
        .transient_for(&app.window)
        .modal(true)
        .default_width(620)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    let note = gtk::Label::new(Some(
        "Downloads the best WebM/Opus audio with yt-dlp and never re-encodes the audio. Use for content you are allowed to download.",
    ));
    note.set_wrap(true);
    note.set_xalign(0.0);
    note.add_css_class("dim-label");
    content.append(&note);
    let url_entry = gtk::Entry::new();
    url_entry.set_placeholder_text(Some("https://www.youtube.com/watch?v=…"));
    url_entry.set_hexpand(true);
    content.append(&url_entry);
    let output_dropdown =
        gtk::DropDown::from_strings(&[UrlOutput::Webm.label(), UrlOutput::Opus.label()]);
    output_dropdown.set_selected(0);
    content.append(&output_dropdown);
    let status = gtk::Label::new(Some(
        "Enter a URL to inspect its available Opus/WebM audio.",
    ));
    status.set_wrap(true);
    status.set_xalign(0.0);
    status.add_css_class("dim-label");
    content.append(&status);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancel");
    let add = gtk::Button::with_label("Add URL");
    add.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&add);
    content.append(&buttons);
    window.set_child(Some(&content));
    {
        let close_window = window.clone();
        cancel.connect_clicked(move |_| close_window.close());
    }
    {
        let app = app.clone();
        let window = window.clone();
        let url_entry = url_entry.clone();
        let output_dropdown = output_dropdown.clone();
        let status = status.clone();
        let add_click = add.clone();
        add.connect_clicked(move |_| {
            let url = url_entry.text().trim().to_string();
            if url.is_empty() {
                status.set_text("Enter a URL first.");
                return;
            }
            if !url.starts_with("http://") && !url.starts_with("https://") {
                status.set_text("Enter an http:// or https:// URL.");
                return;
            }
            let yt_dlp = app.yt_dlp_candidates();
            if yt_dlp.is_empty() {
                status.set_text("yt-dlp is not installed; URL import is unavailable.");
                return;
            }
            let output = if output_dropdown.selected() == 0 {
                UrlOutput::Webm
            } else {
                UrlOutput::Opus
            };
            add_click.set_sensitive(false);
            url_entry.set_sensitive(false);
            output_dropdown.set_sensitive(false);
            status.set_text("Inspecting URL…");
            let (sender, receiver) = mpsc::channel();
            let url_thread = url.clone();
            std::thread::spawn(move || {
                let result = alcor::ytdlp::probe_url_with_fallback(&yt_dlp, &url_thread)
                    .map_err(|error| format!("{error:#}"));
                let _ = sender.send(result);
            });
            let app = app.clone();
            let window = window.clone();
            let url_entry = url_entry.clone();
            let output_dropdown = output_dropdown.clone();
            let status = status.clone();
            let add = add_click.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                if !window.is_visible() {
                    return ControlFlow::Break;
                }
                match receiver.try_recv() {
                    Ok(Ok(probe)) => {
                        if !probe.has_webm_opus {
                            status.set_text(
                                "This URL has no WebM/Opus audio-only stream; Alcor will not re-encode another codec.",
                            );
                            add.set_sensitive(true);
                            url_entry.set_sensitive(true);
                            output_dropdown.set_sensitive(true);
                            return ControlFlow::Break;
                        }
                        app.add_url_job(url.clone(), output, probe);
                        window.close();
                        ControlFlow::Break
                    }
                    Ok(Err(error)) => {
                        status.set_text(&format!("Could not read URL: {error}"));
                        add.set_sensitive(true);
                        url_entry.set_sensitive(true);
                        output_dropdown.set_sensitive(true);
                        ControlFlow::Break
                    }
                    Err(TryRecvError::Empty) => ControlFlow::Continue,
                    Err(TryRecvError::Disconnected) => {
                        status.set_text("URL inspection stopped unexpectedly.");
                        add.set_sensitive(true);
                        url_entry.set_sensitive(true);
                        output_dropdown.set_sensitive(true);
                        ControlFlow::Break
                    }
                }
            });
        });
    }
    window.present();
}
