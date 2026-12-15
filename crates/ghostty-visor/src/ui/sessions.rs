use super::*;
use visor_core::list_sessions;

pub(super) struct SessionPanel {
    pub(super) root: gtk::Box,
    pub(super) refresh: gtk::Button,
    host: gtk::Label,
    rows: gtk::Box,
    pub(super) target: Option<String>,
    request: u64,
    loading: bool,
    pub(super) sessions: Vec<Session>,
    names: Vec<gtk::Label>,
}

impl SessionPanel {
    pub(super) fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 3);
        root.set_margin_top(6);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        header.set_margin_start(6);
        header.set_margin_end(2);
        let title = gtk::Label::new(Some("SESSIONS"));
        title.add_css_class("visor-section-label");
        title.set_hexpand(true);
        title.set_xalign(0.0);
        let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
        refresh.add_css_class("visor-new-tab-btn");
        refresh.set_can_focus(false);
        refresh.set_tooltip_text(Some("Refresh tmux and Zellij sessions"));
        header.append(&title);
        header.append(&refresh);
        let host = gtk::Label::new(None);
        host.add_css_class("visor-session-host");
        host.set_xalign(0.0);
        host.set_margin_start(6);
        host.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let rows = gtk::Box::new(gtk::Orientation::Vertical, 1);
        root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        root.append(&header);
        root.append(&host);
        root.append(&rows);
        Self {
            root,
            refresh,
            host,
            rows,
            target: None,
            request: 0,
            loading: false,
            sessions: Vec::new(),
            names: Vec::new(),
        }
    }

    fn clear(&mut self) {
        while let Some(row) = self.rows.first_child() {
            self.rows.remove(&row);
        }
        self.sessions.clear();
        self.names.clear();
    }

    fn message(&mut self, text: &str) {
        self.clear();
        let label = gtk::Label::new(Some(text));
        label.add_css_class("visor-host-sub");
        label.set_margin_start(6);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        self.rows.append(&label);
    }

    fn show(
        &mut self,
        ctrl: &Rc<RefCell<AppController>>,
        host: &HostEntry,
        sessions: Vec<Session>,
    ) {
        if sessions.is_empty() {
            self.message("No sessions found");
            return;
        }
        if self.sessions == sessions {
            return;
        }
        self.clear();
        for session in &sessions {
            let row = gtk::Button::new();
            row.add_css_class("visor-host-row");
            row.add_css_class("visor-session");
            row.set_can_focus(false);
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 5);
            let name = gtk::Label::new(None);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            name.set_xalign(0.0);
            name.set_hexpand(true);
            let kind = gtk::Label::new(Some(session.kind()));
            kind.add_css_class("visor-host-key");
            content.append(&name);
            self.names.push(name);
            content.append(&kind);
            row.set_child(Some(&content));
            row.set_tooltip_text(Some(&format!(
                "Open {} · {} on {}",
                session.kind(),
                session.name(),
                host.label
            )));
            let weak = Rc::downgrade(ctrl);
            let target = host.id.clone();
            let session = session.clone();
            row.connect_clicked(move |_| {
                if let Some(ctrl) = weak.upgrade() {
                    open_session(&ctrl, &target, &session);
                }
            });
            self.rows.append(&row);
        }
        self.sessions = sessions;
    }
}

pub(super) fn update_session_labels(c: &AppController) {
    let Some(target) = c.panel.target.as_deref() else {
        return;
    };
    for (session, label) in c.panel.sessions.iter().zip(&c.panel.names) {
        let open = c
            .slots
            .iter()
            .find(|s| s.entry.id == target && s.session.as_ref() == Some(session));
        let key = title_key(target, false, Some(session));
        let alias = key.as_deref().and_then(|key| c.titles.get(key));
        let text = match alias {
            Some(alias) => format!("{alias} · {}", session.name()),
            None => session.name().to_owned(),
        };
        label.set_text(&text);
        if open.is_some_and(|s| c.active_slot_id.get() == Some(s.slot_id)) {
            label.add_css_class("visor-session-host");
        } else {
            label.remove_css_class("visor-session-host");
        }
    }
}

pub(super) fn refresh_sessions(ctrl: &Rc<RefCell<AppController>>, force: bool) {
    let (host, request) = {
        let mut c = ctrl.borrow_mut();
        let Some(index) = c.active_index() else {
            return;
        };
        let host = c.slots[index].entry.clone();
        let panel = &mut c.panel;
        let changed = panel.target.as_ref() != Some(&host.id);
        if !changed && (!force || panel.loading) {
            return;
        }
        panel.request += 1;
        panel.target = Some(host.id.clone());
        panel.host.set_text(&host.label);
        panel.loading = false;
        let available = host.is_local
            || host
                .custom_command
                .as_ref()
                .is_none_or(|s| s.trim().is_empty());
        panel.root.set_visible(available);
        if !available {
            panel.clear();
            return;
        }
        if changed || panel.sessions.is_empty() {
            panel.message("Looking for sessions…");
        }
        panel.loading = true;
        panel.refresh.set_sensitive(false);
        (host, panel.request)
    };
    let weak = Rc::downgrade(ctrl);
    glib::spawn_future_local(async move {
        let result = gtk::gio::spawn_blocking(move || list_sessions(&host)).await;
        let Some(ctrl) = weak.upgrade() else { return };
        let mut c = ctrl.borrow_mut();
        if c.panel.request != request {
            return;
        }
        let Some(index) = c.active_index() else {
            return;
        };
        let host = c.slots[index].entry.clone();
        c.panel.loading = false;
        c.panel.refresh.set_sensitive(true);
        match result {
            Ok(Ok(sessions)) => {
                c.panel.show(&ctrl, &host, sessions);
                update_session_labels(&c);
            }
            _ => c.panel.message("Session lookup failed"),
        }
    });
}

pub(super) fn open_session(ctrl: &Rc<RefCell<AppController>>, host_id: &str, session: &Session) {
    let (host, existing) = {
        let c = ctrl.borrow();
        let Some(index) = c.active_index() else {
            return;
        };
        let host = &c.slots[index].entry;
        if host.id != host_id {
            return;
        }
        let existing = c
            .slots
            .iter()
            .find(|slot| slot.entry.id == host_id && slot.session.as_ref() == Some(session))
            .map(|slot| {
                (
                    slot.slot_id,
                    matches!(slot.state, ConnectionState::Disconnected { .. }),
                )
            });
        (host.clone(), existing)
    };
    if let Some((id, disconnected)) = existing {
        select_slot(ctrl, id);
        if disconnected {
            reconnect_slot(ctrl, id);
        }
    } else {
        open_tab(ctrl, host, Some(session.clone()), true);
    }
}
