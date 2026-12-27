use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gtk::gio;
use gtk::prelude::*;
use gtk4 as gtk;

use alcor::metadata::{Cover, Field, Metadata, TagValues, make_cover, validate_tag_values};

use crate::app::App;
use crate::dialogs;

pub fn open(app: Rc<App>, job_id: u64) {
    let Some(job) = app.job(job_id) else {
        return;
    };
    let file_path = match &job.source {
        alcor::plan::Source::File { path, .. } => path.clone(),
        _ => {
            dialogs::show_error(
                &app.window,
                "Tags unavailable",
                "Tags can only be edited for local files.",
            );
            return;
        }
    };
    let (window, content) = dialogs::window(&app.window, "Tags and album art", 720, 760);
    content.set_spacing(10);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    let note = gtk::Label::new(Some(
        "Tags and cover art apply to the converted output. The source file is not changed.",
    ));
    note.set_wrap(true);
    note.set_xalign(0.0);
    note.add_css_class("dim-label");
    content.append(&note);
    let file_label = gtk::Label::new(Some(&file_path.to_string_lossy()));
    file_label.set_wrap(true);
    file_label.set_xalign(0.0);
    file_label.set_selectable(true);
    content.append(&file_label);

    let cover_value: Rc<RefCell<Option<Arc<Cover>>>> =
        Rc::new(RefCell::new(job.metadata.cover.clone()));
    let picture = gtk::Picture::new();
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.set_size_request(150, 150);
    let cover_info = gtk::Label::new(None);
    cover_info.set_xalign(0.0);
    cover_info.add_css_class("dim-label");
    let choose = gtk::Button::from_icon_name("image-x-generic-symbolic");
    choose.add_css_class("flat");
    choose.set_tooltip_text(Some("Choose image…"));
    let remove = gtk::Button::from_icon_name("user-trash-symbolic");
    remove.add_css_class("flat");
    remove.set_tooltip_text(Some("Remove cover"));
    let cover_actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    cover_actions.append(&choose);
    cover_actions.append(&remove);
    let cover_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    cover_box.append(&picture);
    cover_box.append(&cover_info);
    cover_box.append(&cover_actions);
    cover_box.set_size_request(180, -1);
    let fields_grid = gtk::Grid::new();
    fields_grid.set_column_spacing(18);
    fields_grid.set_row_spacing(8);
    fields_grid.set_column_homogeneous(true);
    fields_grid.set_hexpand(true);
    let mut entries = Vec::new();
    for (index, field) in Field::ALL.iter().enumerate() {
        let entry = gtk::Entry::new();
        entry.set_text(field.get(&job.metadata.values));
        entry.set_placeholder_text(Some("Empty"));
        entry.set_hexpand(true);
        let label = gtk::Label::new(Some(field.label()));
        label.set_xalign(0.0);
        label.add_css_class("dim-label");
        let cell = gtk::Box::new(gtk::Orientation::Vertical, 3);
        cell.set_hexpand(true);
        cell.append(&label);
        cell.append(&entry);
        fields_grid.attach(&cell, (index % 2) as i32, (index / 2) as i32, 1, 1);
        entries.push((*field, entry));
    }
    let main = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    main.append(&cover_box);
    main.append(&fields_grid);
    content.append(&main);

    let refresh_cover = {
        let picture = picture.clone();
        let cover_info = cover_info.clone();
        let cover_value = cover_value.clone();
        move || {
            let cover = cover_value.borrow().clone();
            if let Some(cover) = cover {
                let bytes = glib::Bytes::from(&cover.data);
                if let Ok(texture) = gtk::gdk::Texture::from_bytes(&bytes) {
                    picture.set_paintable(Some(&texture));
                }
                cover_info.set_text(&format!("{} × {} px", cover.width, cover.height));
            } else {
                picture.set_paintable(None::<&gtk::gdk::Texture>);
                cover_info.set_text("No cover art");
            }
        }
    };
    refresh_cover();
    {
        let window = window.clone();
        let cover_value = cover_value.clone();
        let refresh_cover = refresh_cover.clone();
        choose.connect_clicked(move |_| {
            let dialog = gtk::FileDialog::new();
            dialog.set_title("Choose album art");
            dialog.set_modal(true);
            let cover_value = cover_value.clone();
            let refresh_cover = refresh_cover.clone();
            let parent = window.clone();
            let dialog_parent = parent.clone();
            dialog.open(
                Some(&dialog_parent),
                gio::Cancellable::NONE,
                move |result| {
                    let Ok(file) = result else {
                        return;
                    };
                    let Some(path) = file.path() else {
                        return;
                    };
                    let bytes = match std::fs::read(&path) {
                        Ok(bytes) => bytes,
                        Err(error) => {
                            dialogs::show_error(
                                &parent,
                                "Could not read image",
                                &error.to_string(),
                            );
                            return;
                        }
                    };
                    match make_cover(bytes) {
                        Ok(cover) => {
                            *cover_value.borrow_mut() = Some(Arc::new(cover));
                            refresh_cover();
                        }
                        Err(error) => {
                            dialogs::show_error(&parent, "Unsupported image", &format!("{error:#}"))
                        }
                    }
                },
            );
        });
    }
    {
        let cover_value = cover_value.clone();
        let refresh_cover = refresh_cover.clone();
        remove.connect_clicked(move |_| {
            *cover_value.borrow_mut() = None;
            refresh_cover();
        });
    }

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancel");
    let apply = gtk::Button::with_label("Apply to output");
    apply.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&apply);
    content.append(&buttons);
    {
        let close_window = window.clone();
        cancel.connect_clicked(move |_| close_window.close());
    }
    {
        let app = app.clone();
        let window = window.clone();
        let cover_value = cover_value.clone();
        apply.connect_clicked(move |_| {
            let mut values = TagValues::default();
            for (field, entry) in &entries {
                *field.get_mut(&mut values) = entry.text().to_string();
            }
            if let Err(error) = validate_tag_values(&values) {
                dialogs::show_error(&window, "Invalid tags", &format!("{error:#}"));
                return;
            }
            app.update_job_metadata(
                job_id,
                Metadata {
                    values,
                    cover: cover_value.borrow().clone(),
                },
            );
            window.close();
        });
    }
    window.present();
}
