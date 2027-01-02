//! Keyboard dispatch: hotkeys, the Ctrl+K chord, ghost handling,
//! and palette navigation. Extracted from `App` so the precedence
//! (chord > ghost > palette > modifiers) is visible in one place.
//!
//! Letter/digit matching uses the raw keyval, not the produced
//! character: Latin letters and digits have keysyms equal to their
//! ASCII codes, so `Key::n` is Ctrl+N on every keyboard layout,
//! whereas `to_unicode()` would report the layout's character
//! (e.g. Cyrillic) and silently disable the hotkey.

use crate::app::App;
use crate::commands::Action;
use crate::features::autofill::GhostKey;
use crate::palette::PaletteMode;
use crate::workspace::Dir;
use glib::prelude::*;
use glib::translate::IntoGlib;
use gtk4 as gtk;
use std::time::Duration;

/// Chord expiry: a lone Ctrl+K waits this long for its second key.
pub const CHORD_TIMEOUT: Duration = Duration::from_secs(1);

/// The ASCII letter for a Latin-letter keyval (case-insensitive),
/// or `None` for any other key. Matching on the keyval (not the
/// produced character) keeps hotkeys layout-independent.
pub fn letter(keyval: gtk::gdk::Key) -> Option<char> {
    let code = keyval.into_glib();
    if (0x41..=0x5a).contains(&code) || (0x61..=0x7a).contains(&code) {
        Some((code & 0x1f | 0x60) as u8 as char)
    } else {
        None
    }
}

/// The digit for a top-row digit keyval, or `None`.
pub fn digit(keyval: gtk::gdk::Key) -> Option<usize> {
    let code = keyval.into_glib();
    if (0x30..=0x39).contains(&code) {
        Some((code - 0x30) as usize)
    } else {
        None
    }
}

fn clear_pending_k(app: &mut App) {
    app.pending_k = false;
    app.pending_k_gen += 1; // invalidate any pending expiry timer
}

fn editor_has_focus(app: &App) -> bool {
    <gtk::Window as gtk::prelude::RootExt>::focus(&app.window)
        .is_some_and(|focused| focused.is::<sourceview5::View>())
}

fn arrow_direction(keyval: gtk::gdk::Key) -> Option<Dir> {
    match keyval {
        gtk::gdk::Key::Left => Some(Dir::Left),
        gtk::gdk::Key::Right => Some(Dir::Right),
        gtk::gdk::Key::Up => Some(Dir::Up),
        gtk::gdk::Key::Down => Some(Dir::Down),
        _ => None,
    }
}

pub fn handle_key(app: &mut App, keyval: gtk::gdk::Key, state: gtk::gdk::ModifierType) -> bool {
    let ctrl = state.contains(gtk::gdk::ModifierType::CONTROL_MASK);
    let shift = state.contains(gtk::gdk::ModifierType::SHIFT_MASK);
    let alt = state.contains(gtk::gdk::ModifierType::ALT_MASK);
    let unicode = keyval.to_unicode();

    // Ctrl+K chord.
    if app.pending_k {
        clear_pending_k(app);
        if ctrl && letter(keyval) == Some('s') {
            app.save_all();
            return true;
        }
        if ctrl && letter(keyval) == Some('w') {
            app.run_action(Action::CloseAllPane);
            return true;
        }
        // Ctrl+K Ctrl+Arrow focuses a pane. Tab movement uses the
        // unchorded VS Code-style Ctrl+Alt+Arrow binding below.
        if ctrl && !shift && !alt {
            if let Some(direction) = arrow_direction(keyval) {
                app.focus_pane(direction);
                return true;
            }
        }
        // A direct Ctrl+Alt binding still wins if Ctrl+K was pressed first.
        if ctrl && alt && !shift {
            if let Some(direction) = arrow_direction(keyval) {
                app.move_tab(direction);
                return true;
            }
        }
        // Bare `V` (no Ctrl required) matches VS Code's Ctrl+K V.
        if letter(keyval) == Some('v') {
            app.open_preview(true);
            return true;
        }
        return false; // Let GTK handle an unrecognized chord key.
    }
    // Ctrl+Shift+K is Delete Line, not the start of a chord.
    if ctrl && !shift && letter(keyval) == Some('k') {
        app.pending_k = true;
        app.pending_k_gen += 1;
        let gen = app.pending_k_gen;
        let app_weak = app.self_rc();
        glib::timeout_add_local_once(CHORD_TIMEOUT, move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            // try_borrow: a timer must never panic if a signal
            // handler still holds a borrow; a missed expiry is
            // harmless because the next key clears the chord.
            let Ok(app_b) = app.try_borrow() else { return };
            if app_b.pending_k_gen != gen {
                return;
            }
            drop(app_b);
            let Ok(mut app_b) = app.try_borrow_mut() else {
                return;
            };
            app_b.pending_k = false;
        });
        return true;
    }

    // Ghost suggestion: Tab accepts, Esc dismisses, anything else dismisses + normal.
    if let Some(ed) = app.focused_editor() {
        let had_ghost = ed.borrow().ghost.is_some();
        let key = {
            let mut editor = ed.borrow_mut();
            app.autofill.handle_key(keyval, ctrl, alt, &mut editor)
        };
        // Accepting removes only the tag, so no buffer `changed`
        // signal is emitted. Refresh document-dependent features explicitly.
        if had_ghost && keyval == gtk::gdk::Key::Tab && matches!(key, GhostKey::Handled) {
            crate::app::schedule_preview_for(&app.self_rc(), ed.clone());
            crate::app::schedule_find_for(&app.self_rc(), ed.clone());
            crate::app::schedule_spellcheck_for(&app.self_rc(), ed.clone());
        }
        match key {
            GhostKey::Handled => return true,
            GhostKey::FallThrough | GhostKey::NotHandled => {}
        }
    }

    // Palette navigation and activation stay in the host dispatcher so
    // they cannot leak into the editor after the palette closes.
    if app.palette.is_visible() {
        if ctrl && shift && letter(keyval) == Some('p') {
            app.close_palette();
            return true;
        }
        match keyval {
            gtk::gdk::Key::Down => {
                app.palette_move(1);
                return true;
            }
            gtk::gdk::Key::Up => {
                app.palette_move(-1);
                return true;
            }
            gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                app.activate_palette_item();
                return true;
            }
            gtk::gdk::Key::Escape => {
                app.close_palette();
                return true;
            }
            _ => return false,
        }
    }

    // Editor indentation owns unmodified Tab/Shift+Tab. This is after
    // ghost acceptance and palette navigation, but before global tab
    // cycling; Ctrl+Tab and other modified bindings keep their behavior.
    if !ctrl
        && !alt
        && editor_has_focus(app)
        && matches!(keyval, gtk::gdk::Key::Tab | gtk::gdk::Key::ISO_Left_Tab)
    {
        let previous = shift || keyval == gtk::gdk::Key::ISO_Left_Tab;
        if let Some(editor) = app.focused_editor() {
            editor.borrow_mut().tab(previous);
            return true;
        }
    }

    // Let the editor handle word selection instead of treating these
    // keys as tab movement. The operation uses the same word boundaries
    // as Gtk's normal Ctrl+Left/Right navigation.
    if ctrl && shift && !alt && editor_has_focus(app) {
        let direction = match keyval {
            gtk::gdk::Key::Left => Some(-1),
            gtk::gdk::Key::Right => Some(1),
            _ => None,
        };
        if let (Some(direction), Some(editor)) = (direction, app.focused_editor()) {
            // Cursor-moved handlers may re-borrow the editor to dismiss a
            // ghost suggestion. Drop our borrow before emitting the move.
            let (view, buffer) = {
                let editor = editor.borrow();
                (editor.view.clone(), editor.buffer.clone())
            };
            crate::editor::select_word_in_view(&view, &buffer, direction);
            return true;
        }
    }

    // Copy the focused file's path. Match the raw keyval so the binding
    // remains layout-independent, including when Shift produces `C`.
    if ctrl && alt && letter(keyval) == Some('c') {
        app.run_action(if shift {
            Action::CopyRelativePath
        } else {
            Action::CopyPath
        });
        return true;
    }

    // VS Code-style tab movement. Keep this separate from
    // Ctrl+Shift+Left/Right, which is word selection in the editor.
    if ctrl && alt && !shift {
        if let Some(direction) = arrow_direction(keyval) {
            app.move_tab(direction);
            return true;
        }
    }

    if !ctrl && keyval == gtk::gdk::Key::F11 {
        app.toggle_fullscreen();
        return true;
    }

    if ctrl && shift && letter(keyval) == Some('p') {
        app.run_action(Action::CommandPalette);
        return true;
    }
    if ctrl && !shift && !alt && letter(keyval) == Some('p') {
        app.open_palette(PaletteMode::QuickOpen);
        return true;
    }

    if ctrl && !alt {
        match letter(keyval) {
            Some('n') => {
                app.new_tab();
                return true;
            }
            Some('o') => {
                app.open_dialog();
                return true;
            }
            Some('s') => {
                if shift {
                    if let Some(e) = app.focused_editor() {
                        app.save_as_dialog(e, crate::app::PendingKind::AfterSaveAs);
                    }
                } else if let Some(e) = app.focused_editor() {
                    app.request_save(e, crate::app::PendingKind::AfterSaveAs);
                }
                return true;
            }
            Some('w') => {
                app.run_action(Action::CloseTab);
                return true;
            }
            Some('q') => {
                app.begin_quit();
                return true;
            }
            Some('f') => {
                app.open_find(false);
                return true;
            }
            Some('h') => {
                app.open_find(true);
                return true;
            }
            Some('g') => {
                app.open_palette(PaletteMode::GoToLine);
                return true;
            }
            Some('z') => {
                app.run_action(if shift { Action::Redo } else { Action::Undo });
                return true;
            }
            Some('y') => {
                app.run_action(Action::Redo);
                return true;
            }
            Some('d') => {
                app.select_next_occurrence();
                return true;
            }
            Some('j') => {
                app.join_lines();
                return true;
            }
            _ => {}
        }
        if keyval == gtk::gdk::Key::slash {
            app.toggle_comment();
            return true;
        }
        if keyval == gtk::gdk::Key::equal || keyval == gtk::gdk::Key::plus {
            app.run_action(Action::ZoomIn);
            return true;
        }
        if keyval == gtk::gdk::Key::minus {
            app.run_action(Action::ZoomOut);
            return true;
        }
        // Numpad 0 is an alias for top-row 0; KP_1..KP_9 keep their
        // current (unbound) behavior instead of switching tabs.
        if digit(keyval) == Some(0) || keyval == gtk::gdk::Key::KP_0 {
            app.run_action(Action::ZoomReset);
            return true;
        }
        if let Some(n) = digit(keyval).filter(|n| (1..=9).contains(n)) {
            if let Some(leaf_id) = app.workspace.focused_leaf {
                app.activate_tab(leaf_id, n - 1);
            }
            return true;
        }
        // Shift+Tab arrives as ISO_Left_Tab, not Tab, so the keyval
        // alone must also select the previous direction.
        if matches!(keyval, gtk::gdk::Key::Tab | gtk::gdk::Key::ISO_Left_Tab) {
            let previous = shift || keyval == gtk::gdk::Key::ISO_Left_Tab;
            app.next_tab(if previous { -1 } else { 1 });
            return true;
        }
        if keyval == gtk::gdk::Key::Page_Down {
            app.next_tab(1);
            return true;
        }
        if keyval == gtk::gdk::Key::Page_Up {
            app.next_tab(-1);
            return true;
        }
        if shift && letter(keyval) == Some('k') {
            app.delete_line();
            return true;
        }
        if shift && letter(keyval) == Some('v') {
            app.open_preview(false);
            return true;
        }
    }
    if alt && !ctrl {
        if shift && letter(keyval) == Some('f') {
            app.format_json();
            return true;
        }
        if letter(keyval) == Some('z') {
            app.toggle_wrap();
            return true;
        }
        if keyval == gtk::gdk::Key::Up {
            app.move_line(-1);
            return true;
        }
        if keyval == gtk::gdk::Key::Down {
            app.move_line(1);
            return true;
        }
        if letter(keyval) == Some('r') {
            if let Some(controller) = app
                .workspace
                .focused_leaf
                .and_then(|leaf_id| app.find.get(&leaf_id))
            {
                controller.toggle_regex();
            }
            return true;
        }
        if letter(keyval) == Some('c') {
            if let Some(controller) = app
                .workspace
                .focused_leaf
                .and_then(|leaf_id| app.find.get(&leaf_id))
            {
                controller.toggle_case();
            }
            return true;
        }
        if letter(keyval) == Some('w') {
            if let Some(controller) = app
                .workspace
                .focused_leaf
                .and_then(|leaf_id| app.find.get(&leaf_id))
            {
                controller.toggle_word();
            }
            return true;
        }
    }
    // Printable insertion -> schedule auto-fill debounce.
    if !ctrl && !alt && unicode.is_some_and(|c| !c.is_control()) && editor_has_focus(app) {
        app.schedule_autofill();
    }
    false
}
