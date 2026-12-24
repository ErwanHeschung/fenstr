//! Settings: the title bar's settings menu (edit the file, import from kitty) and the
//! kitty import question asked at first start.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Context, SharedString, Window, div};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use gpui_component::notification::Notification;
use gpui_component::{IconName, Sizable, WindowExt};

use super::FenstrApp;
use crate::config::kitty_import::{self, KittyImport};
use crate::config::load;
use crate::persist::snapshot::SavedSession;

/// Where the question comes from: first start (then the restore question follows), or
/// the settings menu.
enum Asked {
    AtStartup(Option<SavedSession>),
    FromMenu,
}

impl FenstrApp {
    /// At startup, before restoring: offers to import kitty's settings when the user
    /// has some and no Fenstr configuration yet.
    pub(super) fn startup_questions(
        &mut self,
        kitty: Option<KittyImport>,
        saved: Option<SavedSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(kitty) = kitty else {
            self.start_restore(saved, window, cx);
            return;
        };
        // Don't save the fresh terminal over the saved session meanwhile.
        self.saver.paused = true;
        // Dialogs live in Root, which exists after the first frame.
        cx.on_next_frame(window, move |this, window, cx| {
            this.ask_kitty_import(kitty, Asked::AtStartup(saved), window, cx);
        });
    }

    fn ask_kitty_import(
        &mut self,
        import: KittyImport,
        asked: Asked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let what = list(&import.summary());
        let at_startup = matches!(asked, Asked::AtStartup(_));
        let (title, cancel) = if at_startup {
            ("Use your kitty settings?", "Keep Fenstr's defaults")
        } else {
            ("Import kitty settings?", "Cancel")
        };
        let lines: Rc<Vec<SharedString>> = Rc::new(vec![
            format!("Fenstr can copy your kitty {what} into its own settings file.").into(),
            if at_startup {
                "kitty.conf isn't read afterwards. You can change everything later from \
                 the settings menu."
                    .into()
            } else {
                "This replaces settings imported before. kitty.conf isn't read afterwards.".into()
            },
        ]);
        let import = Rc::new(import);
        let asked = Rc::new(RefCell::new(Some(asked)));
        let imported = Rc::new(Cell::new(false));
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (on_ok, on_close) = (this.clone(), this.clone());
            let (import, asked, lines) = (import.clone(), asked.clone(), lines.clone());
            let imported_ok = imported.clone();
            let imported = imported.clone();
            alert
                .title(title)
                .description(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(lines.iter().map(|l| div().child(l.clone()))),
                )
                .ok_text("Import")
                .cancel_text(cancel)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    imported_ok.set(true);
                    let _ = on_ok.update(cx, |this, cx| this.import_kitty(&import, window, cx));
                    true
                })
                // After Import too; alone: the other button, Escape.
                .on_close(move |_, window, cx| {
                    let Some(Asked::AtStartup(saved)) = asked.borrow_mut().take() else {
                        return;
                    };
                    if !imported.get()
                        && let Err(e) = kitty_import::remember_declined()
                    {
                        tracing::warn!("could not remember the kitty import answer: {e}");
                    }
                    let _ = on_close.update(cx, |this, cx| {
                        this.saver.paused = false;
                        // Opening a dialog while this one closes: wait a frame.
                        cx.on_next_frame(window, move |this, window, cx| {
                            this.start_restore(saved, window, cx);
                        });
                    });
                })
        });
    }

    fn import_kitty(&mut self, import: &KittyImport, window: &mut Window, cx: &mut Context<Self>) {
        let Some(paths) = self.paths.clone() else {
            return;
        };
        match kitty_import::write(&paths, import) {
            Ok(path) => {
                tracing::info!(path = %path.display(), "imported kitty settings");
                self.reload(window, cx);
                self.report_warnings(&import.skipped, window, cx);
                window.push_notification(
                    Notification::success(format!(
                        "{} settings copied into {}",
                        import.settings.len(),
                        path.display()
                    ))
                    .title("kitty settings imported"),
                    cx,
                );
            }
            Err(e) => window.push_notification(
                Notification::error(e.to_string())
                    .title(format!("Could not write {}", paths.config_file.display())),
                cx,
            ),
        }
    }

    /// The settings menu, in the title bar.
    pub(super) fn settings_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let has_kitty = self.paths.as_ref().is_some_and(|p| p.kitty_file.exists());
        let visualizer_on = self.config.audio_visualizer;
        Button::new("settings")
            .icon(IconName::Settings)
            .ghost()
            .small()
            .tooltip("Settings")
            .dropdown_menu(move |menu, _, _| {
                let edit = this.clone();
                let toggle = this.clone();
                let menu = menu
                    .item(
                        PopupMenuItem::new("Edit settings file")
                            .icon(IconName::File)
                            .on_click(move |_, window, cx| {
                                let _ = edit.update(cx, |this, cx| this.edit_settings(window, cx));
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("Audio visualizer")
                            .checked(visualizer_on)
                            .on_click(move |_, window, cx| {
                                let _ = toggle
                                    .update(cx, |this, cx| this.toggle_visualizer(window, cx));
                            }),
                    );
                if !has_kitty {
                    return menu;
                }
                let import = this.clone();
                menu.separator()
                    .item(PopupMenuItem::new("Import kitty settings…").on_click(
                        move |_, window, cx| {
                            let _ = import.update(cx, |this, cx| {
                                this.import_kitty_from_menu(window, cx);
                            });
                        },
                    ))
            })
    }

    fn import_kitty_from_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.paths.as_ref().and_then(kitty_import::collect) {
            Some(import) => self.ask_kitty_import(import, Asked::FromMenu, window, cx),
            None => window.push_notification(
                Notification::info("Your kitty.conf has no font, color or window settings.")
                    .title("Nothing to import"),
                cx,
            ),
        }
    }

    /// Opens fenstr.conf in the user's editor (written first, with the commented
    /// defaults, if missing). Saving it applies the changes (hot reload).
    fn edit_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(paths) = self.paths.clone() else {
            return;
        };
        let path = paths.config_file.clone();
        if !path.exists() {
            if let Err(e) = load::init_config_file(&paths) {
                window.push_notification(
                    Notification::error(e.to_string())
                        .title(format!("Could not write {}", path.display())),
                    cx,
                );
                return;
            }
            // Now that it exists, watch it.
            self.reload(window, cx);
        }
        match std::process::Command::new("xdg-open").arg(&path).spawn() {
            Ok(mut child) => {
                // Reap it; xdg-open returns once the editor is launched.
                std::thread::spawn(move || child.wait());
            }
            Err(e) => {
                tracing::warn!("xdg-open: {e}");
                window.push_notification(
                    Notification::info(path.display().to_string())
                        .title("Open this file in your editor")
                        .autohide(false),
                    cx,
                );
            }
        }
    }
}

/// "a, b and c".
fn list(items: &[&str]) -> String {
    match items {
        [] => "settings".to_owned(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lists_read_naturally() {
        assert_eq!(super::list(&["font"]), "font");
        assert_eq!(
            super::list(&["font", "colors", "cursor"]),
            "font, colors and cursor"
        );
    }
}
