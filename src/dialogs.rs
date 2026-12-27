use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;
use libadwaita as adw;
use adw::prelude::*;

pub fn confirm(
    parent: &impl IsA<gtk::Window>,
    title: &str,
    message: &str,
    action: &str,
    destructive: bool,
    on_confirm: impl FnOnce() + 'static,
) {
    let dialog = adw::MessageDialog::new(Some(parent), Some(title), Some(message));
    dialog.set_modal(true);
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("confirm", action);
    dialog.set_response_appearance(
        "confirm",
        if destructive {
            adw::ResponseAppearance::Destructive
        } else {
            adw::ResponseAppearance::Suggested
        },
    );
    dialog.set_default_response(Some("confirm"));
    dialog.set_close_response("cancel");
    let callback: Rc<RefCell<Option<Box<dyn FnOnce()>>>> =
        Rc::new(RefCell::new(Some(Box::new(on_confirm))));
    dialog.connect_response(None, move |_, response| {
        if response == "confirm" {
            if let Some(callback) = callback.borrow_mut().take() {
                callback();
            }
        }
    });
    dialog.present();
}

pub fn show_error(parent: &impl IsA<gtk::Window>, title: &str, message: &str) {
    let dialog = adw::MessageDialog::new(Some(parent), Some(title), Some(message));
    dialog.set_modal(true);
    dialog.add_response("close", "Close");
    dialog.set_default_response(Some("close"));
    dialog.set_close_response("close");
    dialog.present();
}

pub fn prompt_text(
    parent: &impl IsA<gtk::Window>,
    title: &str,
    prompt: &str,
    initial: &str,
    action: &str,
    on_accept: impl FnOnce(String) + 'static,
) {
    let dialog = adw::MessageDialog::new(Some(parent), Some(title), Some(prompt));
    dialog.set_modal(true);
    let entry = gtk::Entry::new();
    entry.set_text(initial);
    entry.set_activates_default(true);
    dialog.set_extra_child(Some(&entry));
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("accept", action);
    dialog.set_response_appearance("accept", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("accept"));
    dialog.set_close_response("cancel");
    let callback: Rc<RefCell<Option<Box<dyn FnOnce(String)>>>> =
        Rc::new(RefCell::new(Some(Box::new(on_accept))));
    let entry_accept = entry.clone();
    dialog.connect_response(None, move |_, response| {
        if response == "accept" {
            if let Some(callback) = callback.borrow_mut().take() {
                callback(entry_accept.text().to_string());
            }
        }
    });
    let accept_enter = dialog.clone();
    entry.connect_activate(move |_| accept_enter.response("accept"));
    dialog.present();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    Skip,
    Rename,
    Overwrite,
    Cancel,
}

pub fn choose_conflict(
    parent: &impl IsA<gtk::Window>,
    count: usize,
    on_choice: impl FnOnce(ConflictChoice) + 'static,
) {
    let message = format!(
        "{count} output file(s) already exist or would collide with another queued file. How should Alcor handle them?"
    );
    let dialog = adw::MessageDialog::new(
        Some(parent),
        Some("Resolve output conflicts"),
        Some(&message),
    );
    dialog.set_modal(true);
    dialog.add_response("rename", "Rename conflicts");
    dialog.add_response("overwrite", "Overwrite conflicts");
    dialog.add_response("skip", "Skip conflicts");
    dialog.add_response("cancel", "Cancel");
    dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
    dialog.set_response_appearance("overwrite", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("rename"));
    dialog.set_close_response("cancel");
    let callback: Rc<RefCell<Option<Box<dyn FnOnce(ConflictChoice)>>>> =
        Rc::new(RefCell::new(Some(Box::new(on_choice))));
    dialog.connect_response(None, move |_, response| {
        let choice = match response {
            "rename" => ConflictChoice::Rename,
            "overwrite" => ConflictChoice::Overwrite,
            "skip" => ConflictChoice::Skip,
            _ => ConflictChoice::Cancel,
        };
        if let Some(callback) = callback.borrow_mut().take() {
            callback(choice);
        }
    });
    dialog.present();
}

pub fn window(
    parent: &impl IsA<gtk::Window>,
    title: &str,
    width: i32,
    height: i32,
) -> (adw::Window, gtk::Box) {
    let window = adw::Window::builder()
        .title(title)
        .transient_for(parent)
        .modal(true)
        .default_width(width)
        .default_height(height)
        .build();
    window.set_destroy_with_parent(true);
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(title, "")));
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    window.set_content(Some(&toolbar));
    (window, content)
}
