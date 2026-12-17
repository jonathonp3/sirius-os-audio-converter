use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;

pub fn confirm(
    parent: &impl IsA<gtk::Window>,
    title: &str,
    message: &str,
    action: &str,
    destructive: bool,
    on_confirm: impl FnOnce() + 'static,
) {
    let window = dialog_window(parent, title, 440);
    let content = dialog_content(&window);
    let label = message_label(message);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancel");
    let confirm = gtk::Button::with_label(action);
    if destructive {
        confirm.add_css_class("destructive-action");
    } else {
        confirm.add_css_class("suggested-action");
    }
    buttons.append(&cancel);
    buttons.append(&confirm);
    content.append(&label);
    content.append(&buttons);
    let close_window = window.clone();
    cancel.connect_clicked(move |_| close_window.close());
    let callback: Rc<RefCell<Option<Box<dyn FnOnce()>>>> =
        Rc::new(RefCell::new(Some(Box::new(on_confirm))));
    let close_confirm = window.clone();
    confirm.connect_clicked(move |_| {
        close_confirm.close();
        if let Some(callback) = callback.borrow_mut().take() {
            callback();
        }
    });
    window.present();
}

pub fn show_error(parent: &impl IsA<gtk::Window>, title: &str, message: &str) {
    let window = dialog_window(parent, title, 480);
    let content = dialog_content(&window);
    let label = message_label(message);
    label.set_selectable(true);
    let close = gtk::Button::with_label("Close");
    close.set_halign(gtk::Align::End);
    let close_window = window.clone();
    close.connect_clicked(move |_| close_window.close());
    content.append(&label);
    content.append(&close);
    window.present();
}

pub fn prompt_text(
    parent: &impl IsA<gtk::Window>,
    title: &str,
    prompt: &str,
    initial: &str,
    action: &str,
    on_accept: impl FnOnce(String) + 'static,
) {
    let window = dialog_window(parent, title, 420);
    let content = dialog_content(&window);
    let label = message_label(prompt);
    let entry = gtk::Entry::new();
    entry.set_text(initial);
    entry.set_activates_default(true);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancel");
    let accept = gtk::Button::with_label(action);
    accept.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&accept);
    content.append(&label);
    content.append(&entry);
    content.append(&buttons);
    let close_window = window.clone();
    cancel.connect_clicked(move |_| close_window.close());
    let callback: Rc<RefCell<Option<Box<dyn FnOnce(String)>>>> =
        Rc::new(RefCell::new(Some(Box::new(on_accept))));
    let close_accept = window.clone();
    let entry_accept = entry.clone();
    accept.connect_clicked(move |_| {
        let value = entry_accept.text().to_string();
        close_accept.close();
        if let Some(callback) = callback.borrow_mut().take() {
            callback(value);
        }
    });
    let accept_enter = accept.clone();
    entry.connect_activate(move |_| accept_enter.emit_clicked());
    window.present();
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
    let window = dialog_window(parent, "Resolve output conflicts", 520);
    let content = dialog_content(&window);
    let message = format!(
        "{count} output file(s) already exist or would collide with another queued file. How should Alcor handle them?"
    );
    content.append(&message_label(&message));
    let callback: Rc<RefCell<Option<Box<dyn FnOnce(ConflictChoice)>>>> =
        Rc::new(RefCell::new(Some(Box::new(on_choice))));
    let options = [
        ("Rename conflicts", ConflictChoice::Rename, false),
        ("Overwrite conflicts", ConflictChoice::Overwrite, false),
        ("Skip conflicts", ConflictChoice::Skip, false),
        ("Cancel", ConflictChoice::Cancel, false),
    ];
    for (label, choice, destructive) in options {
        let button = gtk::Button::with_label(label);
        if destructive {
            button.add_css_class("destructive-action");
        }
        let window = window.clone();
        let callback = callback.clone();
        button.connect_clicked(move |_| {
            window.close();
            if let Some(callback) = callback.borrow_mut().take() {
                callback(choice);
            }
        });
        content.append(&button);
    }
    window.present();
}

fn dialog_window(parent: &impl IsA<gtk::Window>, title: &str, width: i32) -> gtk::Window {
    let window = gtk::Window::builder()
        .title(title)
        .modal(true)
        .default_width(width)
        .resizable(false)
        .build();
    window.set_transient_for(Some(parent));
    window.set_destroy_with_parent(true);
    window
}

fn dialog_content(window: &gtk::Window) -> gtk::Box {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    window.set_child(Some(&content));
    content
}

fn message_label(message: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(message));
    label.set_wrap(true);
    label.set_xalign(0.0);
    label
}
