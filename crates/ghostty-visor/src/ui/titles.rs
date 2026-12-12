use super::*;

pub(super) fn update_title(slot: &TabSlot) {
    let automatic = if slot.is_pinned {
        &slot.entry.label
    } else if let Some(session) = &slot.session {
        session.name()
    } else {
        slot.live_title.as_deref().unwrap_or(&slot.entry.label)
    };
    slot.name_label
        .set_text(slot.custom_title.as_deref().unwrap_or(automatic));
    if slot.is_pinned {
        slot.status_label.set_visible(slot.custom_title.is_some());
    }
}

pub(super) fn begin_rename(ctrl: &Rc<RefCell<AppController>>, id: u64) {
    let c = ctrl.borrow();
    let Some(i) = c.index_of(id) else { return };
    let slot = &c.slots[i];
    c.sidebar_box.set_visible(true);
    slot.editor.set_text(&slot.name_label.text());
    slot.editor.set_visible(true);
    slot.editor.grab_focus();
    slot.editor.select_region(0, -1);
}

fn finish(ctrl: &Rc<RefCell<AppController>>, id: u64, title: Option<&str>) {
    let mut c = ctrl.borrow_mut();
    let Some(i) = c.index_of(id) else { return };
    if let Some(title) = title
        && title != c.slots[i].name_label.text().as_str()
    {
        let slot = &mut c.slots[i];
        let title = title.trim();
        slot.custom_title = (!title.is_empty()).then(|| title.to_owned());
        update_title(slot);
        update_slot_status_widgets(slot);
        if let Some(key) = title_key(&slot.entry.id, slot.is_pinned, slot.session.as_ref()) {
            let custom = slot.custom_title.clone();
            if let Err(err) = c.titles.set(key, custom) {
                eprintln!("ghostty-visor: could not save title: {err}");
            }
        }
    }
    sessions::update_session_labels(&c);
    c.slots[i].editor.set_visible(false);
    if let Some(idx) = c.active_index()
        && let Some(term) = &c.slots[idx].terminal
    {
        term.focus();
    }
}

pub(super) fn install_editor(
    ctrl: &Rc<RefCell<AppController>>,
    id: u64,
    button: &gtk::Button,
) -> gtk::Entry {
    let editor = gtk::Entry::builder()
        .visible(false)
        .hexpand(true)
        .width_chars(5)
        .max_length(160)
        .placeholder_text("Automatic title")
        .build();
    editor.add_css_class("visor-title-entry");
    editor
        .bind_property("visible", button, "visible")
        .invert_boolean()
        .sync_create()
        .build();
    let click = gtk::GestureClick::new();
    click.set_button(0);
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(ctrl);
    click.connect_pressed(move |click, count, _, _| {
        if matches!((click.current_button(), count), (3, 1) | (1, 2))
            && let Some(ctrl) = weak.upgrade()
        {
            click.set_state(gtk::EventSequenceState::Claimed);
            begin_rename(&ctrl, id);
        }
    });
    button.add_controller(click);

    let weak = Rc::downgrade(ctrl);
    editor.connect_activate(move |entry| {
        if let Some(ctrl) = weak.upgrade() {
            finish(&ctrl, id, Some(&entry.text()));
        }
    });
    let keys = gtk::EventControllerKey::new();
    let weak = Rc::downgrade(ctrl);
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape
            && let Some(ctrl) = weak.upgrade()
        {
            finish(&ctrl, id, None);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    editor.add_controller(keys);
    let focus = gtk::EventControllerFocus::new();
    let weak = editor.downgrade();
    focus.connect_leave(move |_| {
        if let Some(entry) = weak.upgrade() {
            entry.set_visible(false);
        }
    });
    editor.add_controller(focus);
    editor
}
