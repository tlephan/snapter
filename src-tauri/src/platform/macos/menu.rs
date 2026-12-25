//! The menu bar while the app is in front.
//!
//! Tauri's own has a *Quit* that ends the app at once. This one asks the page to save first, like the
//! tray's. The *Edit* menu is what makes Command+C and the like work in text fields.

use tauri::menu::{MenuBuilder, MenuItem, SubmenuBuilder};
use tauri::AppHandle;

use crate::tray;

const QUIT: &str = "app-quit";

pub fn set(app: &AppHandle) -> tauri::Result<()> {
    let quit = MenuItem::with_id(app, QUIT, "Quit Snapter", true, Some("Cmd+Q"))?;
    let snapter = SubmenuBuilder::new(app, "Snapter")
        .about(None)
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .item(&quit)
        .build()?;
    let edit = SubmenuBuilder::new(app, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;
    let window = SubmenuBuilder::new(app, "Window")
        .minimize()
        .close_window()
        .build()?;
    let menu = MenuBuilder::new(app)
        .items(&[&snapter, &edit, &window])
        .build()?;
    app.set_menu(menu)?;
    app.on_menu_event(|app, event| {
        if event.id() == QUIT {
            tray::request_quit(app);
        }
    });
    Ok(())
}
