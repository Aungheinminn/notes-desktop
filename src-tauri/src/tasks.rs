//! The New Note task on the app's right-click menu on the taskbar and in Start. Choosing it runs the app with an argument,
//! which either starts it or reaches the one already running.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::security;

const NEW_NOTE: &str = "--new-note";

/// Whether a new note was asked for and not opened yet. The window takes it when it is ready.
#[derive(Default)]
pub struct Asked(AtomicBool);

/// Notes what the app was started with.
pub fn asked_by(args: &[String]) -> Asked {
    Asked(AtomicBool::new(args.iter().any(|a| a == NEW_NOTE)))
}

/// Passes on what a second start of the app was asked for.
pub fn pass_on(app: &AppHandle, args: &[String]) {
    if args.iter().any(|a| a == NEW_NOTE) {
        app.state::<Asked>().0.store(true, Ordering::SeqCst);
        let _ = app.emit("new-note", ());
    }
}

#[tauri::command]
pub fn take_new_note(asked: State<'_, Asked>) -> bool {
    asked.0.swap(false, Ordering::SeqCst)
}

#[tauri::command(async)]
pub fn set_new_note_task(app: AppHandle, title: String) -> Result<(), String> {
    security::set_task(&app.config().identifier, &title, NEW_NOTE)
}
