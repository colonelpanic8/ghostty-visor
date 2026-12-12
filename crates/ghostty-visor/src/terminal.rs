use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::process::Command;
use std::ptr;
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ghostty_sys::*;
use gtk4 as gtk;
use gtk4::glib;
use gtk4::prelude::*;
use visor_core::Rgb;

use crate::keys::{StackKeyText, encode_scroll, translate_key_event, translate_mods};

struct GhosttyAppState {
    app: ghostty_app_t,
    base_background: Rgb,
    opacity: f64,
}

unsafe impl Send for GhosttyAppState {}
unsafe impl Sync for GhosttyAppState {}

static GHOSTTY_INIT: OnceLock<()> = OnceLock::new();
static GHOSTTY: OnceLock<GhosttyAppState> = OnceLock::new();
static WAKEUP_SCHEDULED: AtomicBool = AtomicBool::new(false);

const DEFAULT_BASE_BACKGROUND: Rgb = Rgb::new(0x16, 0x18, 0x1E);

const UNSUPPORTED_KEYBINDS: [&str; 14] = [
    "ctrl+,",
    "ctrl+tab",
    "ctrl+shift+tab",
    "ctrl+shift+n",
    "ctrl+shift+w",
    "ctrl+shift+q",
    "alt+f4",
    "ctrl+shift+t",
    "ctrl+shift+o",
    "ctrl+shift+e",
    "ctrl+shift+i",
    "ctrl+enter",
    "ctrl+shift+enter",
    "ctrl+shift+p",
];

#[derive(Clone, Copy, Debug)]
pub struct ChildExit {
    pub code: i32,
    pub runtime: Duration,
}

struct ClipboardContext {
    surface: Cell<ghostty_surface_t>,
}

pub type TitleCallback = Box<dyn Fn(&str)>;

struct SurfaceEntry {
    gl_area: gtk::GLArea,
    clipboard_ctx: *mut ClipboardContext,
    on_title: Option<TitleCallback>,
    on_exit: Option<Box<dyn Fn(Option<ChildExit>)>>,
    exit_reported: Cell<bool>,
}

thread_local! {
    static SURFACES: RefCell<HashMap<usize, SurfaceEntry>> = RefCell::new(HashMap::new());
}

pub fn init_ghostty(opacity: f64) {
    GHOSTTY.get_or_init(|| {
        GHOSTTY_INIT.get_or_init(|| {
            ensure_glad_symbols_linked();
            unsafe {
                let rc = ghostty_init(0, ptr::null_mut());
                assert_eq!(rc, 0, "ghostty_init failed with status {rc}");
            }
        });

        let config = build_ghostty_config(opacity, None);
        let base_background = read_base_background(config).unwrap_or(DEFAULT_BASE_BACKGROUND);

        let runtime_config = ghostty_runtime_config_s {
            userdata: ptr::null_mut(),
            supports_selection_clipboard: true,
            wakeup_cb: ghostty_wakeup_cb,
            action_cb: ghostty_action_cb,
            read_clipboard_cb: ghostty_read_clipboard_cb,
            confirm_read_clipboard_cb: ghostty_confirm_read_clipboard_cb,
            write_clipboard_cb: ghostty_write_clipboard_cb,
            close_surface_cb: ghostty_close_surface_cb,
            tmux_control_cb: None,
        };

        let app = unsafe { ghostty_app_new(&runtime_config, config) };
        assert!(!app.is_null(), "ghostty_app_new returned null");

        GhosttyAppState {
            app,
            base_background,
            opacity,
        }
    });
}

pub fn base_background() -> Rgb {
    GHOSTTY
        .get()
        .map(|s| s.base_background)
        .unwrap_or(DEFAULT_BASE_BACKGROUND)
}

fn ghostty_app() -> ghostty_app_t {
    GHOSTTY.get().expect("ghostty not initialized").app
}

fn build_ghostty_config(opacity: f64, background_override: Option<Rgb>) -> ghostty_config_t {
    unsafe {
        let config = ghostty_config_new();
        assert!(!config.is_null(), "ghostty_config_new returned null");

        let mut defaults = String::from("async-backend = epoll\n");
        for trigger in UNSUPPORTED_KEYBINDS {
            defaults.push_str(&format!("keybind = {trigger}=unbind\n"));
        }
        ghostty_config_load_string(
            config,
            defaults.as_ptr().cast::<c_char>(),
            defaults.len(),
            c"/ghostty-visor/defaults.ghostty".as_ptr(),
        );

        ghostty_config_load_default_files(config);
        ghostty_config_load_recursive_files(config);

        let mut overlay = format!(
            "background-opacity = {:.3}\nbackground-opacity-cells = true\nwindow-padding-x = 10\nwindow-padding-y = 8\nconfirm-close-surface = false\n",
            opacity.clamp(0.2, 1.0)
        );
        if let Some(bg) = background_override {
            overlay.push_str(&format!("background = {}\n", bg.to_hex()));
        }
        ghostty_config_load_string(
            config,
            overlay.as_ptr().cast::<c_char>(),
            overlay.len(),
            c"/ghostty-visor/visor-overlay.ghostty".as_ptr(),
        );

        ghostty_config_finalize(config);
        config
    }
}

fn read_base_background(config: ghostty_config_t) -> Option<Rgb> {
    let serialized = unsafe { ghostty_config_serialize(config) };
    if serialized.ptr.is_null() {
        return None;
    }
    let text = unsafe {
        let slice = std::slice::from_raw_parts(serialized.ptr.cast::<u8>(), serialized.len);
        String::from_utf8_lossy(slice).into_owned()
    };
    unsafe { ghostty_string_free(serialized) };

    let mut last_bg = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("background") {
            let rest = rest.trim_start();
            if let Some(val) = rest.strip_prefix('=')
                && let Some(rgb) = Rgb::parse_hex(val.trim())
            {
                last_bg = Some(rgb);
            }
        }
    }
    last_bg
}

#[derive(Clone)]
pub struct TerminalWidget {
    gl_area: gtk::GLArea,
    surface_cell: Rc<RefCell<Option<ghostty_surface_t>>>,
    shutting_down: Rc<Cell<bool>>,
}

impl TerminalWidget {
    pub fn widget(&self) -> &gtk::GLArea {
        &self.gl_area
    }

    pub fn focus(&self) {
        self.gl_area.grab_focus();
        if let Some(surface) = *self.surface_cell.borrow() {
            unsafe { ghostty_surface_set_focus(surface, true) };
        }
    }

    pub fn perform_action(&self, action: &str) -> bool {
        let Some(surface) = *self.surface_cell.borrow() else {
            return false;
        };
        unsafe { ghostty_surface_binding_action(surface, action.as_ptr().cast(), action.len()) }
    }

    pub fn shutdown(&self) {
        if self.shutting_down.replace(true) {
            return;
        }
        let Some(surface) = self.surface_cell.borrow_mut().take() else {
            return;
        };
        let key = surface as usize;
        let entry = SURFACES.with(|map| map.borrow_mut().remove(&key));
        if self.gl_area.is_realized() {
            self.gl_area.make_current();
        }
        unsafe { ghostty_surface_free(surface) };
        if let Some(entry) = entry
            && !entry.clipboard_ctx.is_null()
        {
            unsafe { drop(Box::from_raw(entry.clipboard_ctx)) };
        }
    }
}

pub struct TerminalSpec {
    pub argv: Option<Vec<String>>,
    pub accent_color: Rgb,
    pub tint_strength: f64,
    pub on_title: Option<TitleCallback>,
    pub on_exit: Box<dyn Fn(Option<ChildExit>)>,
}

pub fn create_terminal(spec: TerminalSpec) -> TerminalWidget {
    let gl_area = gtk::GLArea::new();
    // Ghostty's embedded renderer uses desktop OpenGL (3.3+), not GLES.
    gl_area.set_allowed_apis(gtk::gdk::GLAPI::GL);
    gl_area.set_required_version(3, 3);
    gl_area.set_hexpand(true);
    gl_area.set_vexpand(true);
    gl_area.set_auto_render(true);
    gl_area.set_focusable(true);
    gl_area.set_can_focus(true);
    gl_area.set_cursor_from_name(Some("text"));

    let surface_cell: Rc<RefCell<Option<ghostty_surface_t>>> = Rc::new(RefCell::new(None));
    let shutting_down = Rc::new(Cell::new(false));
    let on_title = Rc::new(RefCell::new(spec.on_title));
    let on_exit = Rc::new(RefCell::new(Some(spec.on_exit)));
    let argv = Rc::new(spec.argv);
    let accent_color = spec.accent_color;
    let tint_strength = spec.tint_strength;

    // Realize: create the embedded Ghostty surface inside the active GL context.
    {
        let surface_cell = surface_cell.clone();
        let shutting_down = shutting_down.clone();
        let on_title = on_title.clone();
        let on_exit = on_exit.clone();
        let argv = argv.clone();

        gl_area.connect_realize(move |gl_area| {
            if shutting_down.get() {
                return;
            }
            gl_area.make_current();
            if let Some(err) = gl_area.error() {
                eprintln!("ghostty-visor: GLArea error on realize: {err}");
                return;
            }
            if let Some(surface) = *surface_cell.borrow() {
                unsafe { ghostty_surface_display_realized(surface) };
                sync_surface_size(surface, gl_area);
                return;
            }

            let app = ghostty_app();
            let mut config = unsafe { ghostty_surface_config_new() };
            let clipboard_ctx = Box::into_raw(Box::new(ClipboardContext {
                surface: Cell::new(ptr::null_mut()),
            }));
            config.platform_tag = GHOSTTY_PLATFORM_LINUX;
            config.platform = ghostty_platform_u {
                linux_platform: ghostty_platform_linux_s {
                    reserved: ptr::null_mut(),
                },
            };
            config.userdata = clipboard_ctx.cast();
            config.scale_factor = gl_area.scale_factor().max(1) as f64;
            config.context = GHOSTTY_SURFACE_CONTEXT_WINDOW;

            // Prevent our GTK desktop-GL workaround env var from leaking into
            // GUI apps launched from shells inside the visor.
            let clear_gdk_key = c"GDK_DISABLE";
            let clear_gdk_val = c"";
            let mut env_vars = [ghostty_env_var_s {
                key: clear_gdk_key.as_ptr(),
                value: clear_gdk_val.as_ptr(),
            }];
            config.env_vars = env_vars.as_mut_ptr();
            config.env_var_count = env_vars.len();

            let surface = if let Some(args) = argv.as_ref() {
                let c_args: Vec<CString> = args
                    .iter()
                    .filter_map(|s| CString::new(s.as_str()).ok())
                    .collect();
                let ptrs: Vec<*const c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
                unsafe { ghostty_surface_new_with_argv(app, &config, ptrs.as_ptr(), ptrs.len()) }
            } else {
                unsafe { ghostty_surface_new(app, &config) }
            };

            if surface.is_null() {
                unsafe { drop(Box::from_raw(clipboard_ctx)) };
                eprintln!("ghostty-visor: failed to create Ghostty surface");
                return;
            }

            unsafe { (*clipboard_ctx).surface.set(surface) };

            // Apply per-host subtle background tint natively inside Ghostty!
            if let Some(state) = GHOSTTY.get()
                && tint_strength > 0.001
            {
                let tinted = state.base_background.blend(accent_color, tint_strength);
                let host_cfg = build_ghostty_config(state.opacity, Some(tinted));
                unsafe {
                    ghostty_surface_update_config(surface, host_cfg);
                    ghostty_config_free(host_cfg);
                }
            }

            let mapped = gl_area.is_mapped();
            gl_area.set_auto_render(mapped);
            unsafe {
                ghostty_surface_set_occlusion(surface, mapped);
                ghostty_surface_set_focus(surface, gl_area.is_focus());
            }
            sync_surface_size(surface, gl_area);

            let title_cb = on_title.borrow_mut().take();
            let cb = on_exit.borrow_mut().take();
            SURFACES.with(|map| {
                map.borrow_mut().insert(
                    surface as usize,
                    SurfaceEntry {
                        gl_area: gl_area.clone(),
                        clipboard_ctx,
                        on_title: title_cb,
                        on_exit: cb,
                        exit_reported: Cell::new(false),
                    },
                );
            });

            *surface_cell.borrow_mut() = Some(surface);
        });
    }

    // Map / Unmap: pause GL drawing for hidden hosts, wake immediately when shown.
    {
        let surface_cell = surface_cell.clone();
        gl_area.connect_map(move |gl_area| {
            gl_area.set_auto_render(true);
            if let Some(surface) = *surface_cell.borrow() {
                unsafe {
                    ghostty_surface_set_occlusion(surface, true);
                    ghostty_surface_set_focus(surface, gl_area.is_focus());
                }
                sync_surface_size(surface, gl_area);
                gl_area.queue_render();
            }
        });
    }
    {
        let surface_cell = surface_cell.clone();
        gl_area.connect_unmap(move |gl_area| {
            gl_area.set_auto_render(false);
            if let Some(surface) = *surface_cell.borrow() {
                unsafe {
                    ghostty_surface_set_occlusion(surface, false);
                    ghostty_surface_set_focus(surface, false);
                }
            }
        });
    }

    // Render: invoke Ghostty's OpenGL draw pass.
    {
        let surface_cell = surface_cell.clone();
        gl_area.connect_render(move |_gl_area, _ctx| {
            if let Some(surface) = *surface_cell.borrow() {
                unsafe { ghostty_surface_draw(surface) };
            }
            glib::Propagation::Stop
        });
    }

    // Resize: GTK's `resize` signal gives the exact backing pixel dimensions.
    {
        let surface_cell = surface_cell.clone();
        gl_area.connect_resize(move |gl_area, width, height| {
            if let Some(surface) = *surface_cell.borrow() {
                sync_surface_physical_size(surface, gl_area, width, height);
            }
        });
    }

    // Focus tracking.
    {
        let surface_cell = surface_cell.clone();
        let focus = gtk::EventControllerFocus::new();
        {
            let sc = surface_cell.clone();
            focus.connect_enter(move |_| {
                if let Some(surface) = *sc.borrow() {
                    unsafe { ghostty_surface_set_focus(surface, true) };
                }
            });
        }
        {
            let sc = surface_cell.clone();
            focus.connect_leave(move |_| {
                if let Some(surface) = *sc.borrow() {
                    unsafe { ghostty_surface_set_focus(surface, false) };
                }
            });
        }
        gl_area.add_controller(focus);
    }

    // Keyboard input.
    {
        let key_ctrl = gtk::EventControllerKey::new();
        {
            let sc = surface_cell.clone();
            key_ctrl.connect_key_pressed(move |ctrl, keyval, keycode, modifier| {
                let Some(surface) = *sc.borrow() else {
                    return glib::Propagation::Proceed;
                };
                let current_event = ctrl
                    .current_event()
                    .and_then(|e| e.downcast::<gtk::gdk::KeyEvent>().ok());
                let widget = ctrl.widget();
                let mut translated = translate_key_event(
                    GHOSTTY_ACTION_PRESS,
                    widget.as_ref(),
                    current_event.as_ref(),
                    keyval,
                    keycode,
                    modifier,
                );
                let stack_text = StackKeyText::from_keyval(keyval);
                if let Some(ref st) = stack_text {
                    translated.input.text = st.as_ptr();
                }
                let consumed = unsafe {
                    ghostty_surface_key_with_key(surface, translated.input, translated.resolved_key)
                };
                if consumed {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
        {
            let sc = surface_cell.clone();
            key_ctrl.connect_key_released(move |ctrl, keyval, keycode, modifier| {
                let Some(surface) = *sc.borrow() else {
                    return;
                };
                let current_event = ctrl
                    .current_event()
                    .and_then(|e| e.downcast::<gtk::gdk::KeyEvent>().ok());
                let widget = ctrl.widget();
                let translated = translate_key_event(
                    GHOSTTY_ACTION_RELEASE,
                    widget.as_ref(),
                    current_event.as_ref(),
                    keyval,
                    keycode,
                    modifier,
                );
                unsafe {
                    ghostty_surface_key_with_key(
                        surface,
                        translated.input,
                        translated.resolved_key,
                    );
                }
            });
        }
        gl_area.add_controller(key_ctrl);
    }

    // Mouse clicks & click-to-focus.
    {
        let click = gtk::GestureClick::new();
        click.set_button(0);
        {
            let sc = surface_cell.clone();
            let gl = gl_area.clone();
            click.connect_pressed(move |gesture, _n, x, y| {
                gl.grab_focus();
                let Some(surface) = *sc.borrow() else {
                    return;
                };
                let button = match gesture.current_button() {
                    1 => GHOSTTY_MOUSE_LEFT,
                    2 => GHOSTTY_MOUSE_MIDDLE,
                    3 => GHOSTTY_MOUSE_RIGHT,
                    _ => GHOSTTY_MOUSE_UNKNOWN,
                };
                let mods = translate_mods(gesture.current_event_state());
                unsafe {
                    ghostty_surface_mouse_pos(surface, x, y, mods);
                    ghostty_surface_mouse_button(surface, GHOSTTY_MOUSE_PRESS, button, mods);
                }
            });
        }
        {
            let sc = surface_cell.clone();
            click.connect_released(move |gesture, _n, x, y| {
                let Some(surface) = *sc.borrow() else {
                    return;
                };
                let button = match gesture.current_button() {
                    1 => GHOSTTY_MOUSE_LEFT,
                    2 => GHOSTTY_MOUSE_MIDDLE,
                    3 => GHOSTTY_MOUSE_RIGHT,
                    _ => GHOSTTY_MOUSE_UNKNOWN,
                };
                let mods = translate_mods(gesture.current_event_state());
                unsafe {
                    ghostty_surface_mouse_pos(surface, x, y, mods);
                    ghostty_surface_mouse_button(surface, GHOSTTY_MOUSE_RELEASE, button, mods);
                }
            });
        }
        gl_area.add_controller(click);
    }

    // Mouse motion (for drag selection and mouse-tracking TUI apps).
    {
        let motion = gtk::EventControllerMotion::new();
        let sc = surface_cell.clone();
        motion.connect_motion(move |ctrl, x, y| {
            if let Some(surface) = *sc.borrow() {
                let mods = translate_mods(ctrl.current_event_state());
                unsafe { ghostty_surface_mouse_pos(surface, x, y, mods) };
            }
        });
        gl_area.add_controller(motion);
    }

    // Scroll wheel & Wayland touchpad scrolling.
    {
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let sc = surface_cell.clone();
        let gl = gl_area.clone();
        scroll.connect_scroll(move |ctrl, dx, dy| {
            let Some(surface) = *sc.borrow() else {
                return glib::Propagation::Proceed;
            };
            let (sx, sy, mods) = encode_scroll(dx, dy, gl.scale_factor(), ctrl.unit());
            unsafe { ghostty_surface_mouse_scroll(surface, sx, sy, mods) };
            glib::Propagation::Stop
        });
        gl_area.add_controller(scroll);
    }

    TerminalWidget {
        gl_area,
        surface_cell,
        shutting_down,
    }
}

fn sync_surface_size(surface: ghostty_surface_t, gl_area: &gtk::GLArea) {
    let scale = gl_area.scale_factor().max(1);
    let width = gl_area.width().max(0) * scale;
    let height = gl_area.height().max(0) * scale;
    sync_surface_physical_size(surface, gl_area, width, height);
}

fn sync_surface_physical_size(
    surface: ghostty_surface_t,
    gl_area: &gtk::GLArea,
    width: i32,
    height: i32,
) {
    let scale = gl_area.scale_factor().max(1);
    let width = width.max(0) as u32;
    let height = height.max(0) as u32;
    if width == 0 || height == 0 {
        return;
    }
    let scale_f = scale as f64;
    unsafe {
        ghostty_surface_set_content_scale(surface, scale_f, scale_f);
        ghostty_surface_set_size(surface, width, height);
        if gl_area.is_mapped() {
            ghostty_surface_refresh(surface);
        }
    }
    if gl_area.is_mapped() {
        gl_area.queue_render();
    }
}

// ---------------------------------------------------------------------------
// Ghostty runtime C callbacks
// ---------------------------------------------------------------------------

unsafe extern "C" fn ghostty_wakeup_cb(_userdata: *mut c_void) {
    if WAKEUP_SCHEDULED.swap(true, Ordering::SeqCst) {
        return;
    }
    glib::MainContext::default().invoke(|| {
        WAKEUP_SCHEDULED.store(false, Ordering::SeqCst);
        if let Some(state) = GHOSTTY.get() {
            unsafe { ghostty_app_tick(state.app) };
        }
    });
}

unsafe extern "C" fn ghostty_action_cb(
    _app: ghostty_app_t,
    target: ghostty_target_s,
    action: ghostty_action_s,
) -> bool {
    match action.tag {
        GHOSTTY_ACTION_RENDER => {
            if target.tag == GHOSTTY_TARGET_SURFACE {
                let key = unsafe { target.target.surface } as usize;
                SURFACES.with(|map| {
                    if let Some(entry) = map.borrow().get(&key)
                        && entry.gl_area.is_mapped()
                    {
                        entry.gl_area.queue_render();
                    }
                });
            }
            true
        }
        GHOSTTY_ACTION_SET_TITLE => {
            if target.tag == GHOSTTY_TARGET_SURFACE {
                let key = unsafe { target.target.surface } as usize;
                let title_ptr = unsafe { action.action.set_title.title };
                if !title_ptr.is_null()
                    && let Ok(title) = unsafe { CStr::from_ptr(title_ptr) }.to_str()
                {
                    let title = title.trim().to_string();
                    if !title.is_empty() {
                        glib::idle_add_local_once(move || {
                            SURFACES.with(|map| {
                                if let Some(entry) = map.borrow().get(&key)
                                    && let Some(cb) = &entry.on_title
                                {
                                    cb(&title);
                                }
                            });
                        });
                    }
                }
            }
            true
        }
        GHOSTTY_ACTION_MOUSE_SHAPE => {
            if target.tag == GHOSTTY_TARGET_SURFACE {
                let key = unsafe { target.target.surface } as usize;
                let shape = unsafe { action.action.mouse_shape };
                let cursor_name = match shape {
                    GHOSTTY_MOUSE_SHAPE_TEXT => "text",
                    GHOSTTY_MOUSE_SHAPE_POINTER => "pointer",
                    _ => "default",
                };
                SURFACES.with(|map| {
                    if let Some(entry) = map.borrow().get(&key) {
                        entry.gl_area.set_cursor_from_name(Some(cursor_name));
                    }
                });
            }
            true
        }
        GHOSTTY_ACTION_OPEN_URL => {
            let open_url = unsafe { action.action.open_url };
            if !open_url.url.is_null() && open_url.len > 0 {
                let bytes =
                    unsafe { std::slice::from_raw_parts(open_url.url.cast::<u8>(), open_url.len) };
                if let Ok(url) = std::str::from_utf8(bytes)
                    && (url.starts_with("http://") || url.starts_with("https://"))
                {
                    let _ = Command::new("xdg-open").arg(url).spawn();
                }
            }
            true
        }
        GHOSTTY_ACTION_SHOW_CHILD_EXITED => {
            if target.tag == GHOSTTY_TARGET_SURFACE {
                let exited = unsafe { action.action.child_exited };
                let exit = ChildExit {
                    code: exited.exit_code as i32,
                    runtime: Duration::from_millis(exited.runtime_ms),
                };
                let key = unsafe { target.target.surface } as usize;
                glib::idle_add_local_once(move || {
                    SURFACES.with(|map| {
                        if let Some(entry) = map.borrow().get(&key)
                            && !entry.exit_reported.replace(true)
                            && let Some(cb) = &entry.on_exit
                        {
                            cb(Some(exit));
                        }
                    });
                });
            }
            true
        }
        _ => false,
    }
}

unsafe extern "C" fn ghostty_close_surface_cb(userdata: *mut c_void, _process_alive: bool) {
    if userdata.is_null() {
        return;
    }
    let surface = unsafe { (*(userdata as *const ClipboardContext)).surface.get() };
    if surface.is_null() {
        return;
    }
    let key = surface as usize;
    glib::idle_add_local_once(move || {
        SURFACES.with(|map| {
            if let Some(entry) = map.borrow().get(&key)
                && !entry.exit_reported.replace(true)
                && let Some(cb) = &entry.on_exit
            {
                cb(None);
            }
        });
    });
}

fn clipboard_for_type(display: &gtk::gdk::Display, clipboard_type: c_int) -> gtk::gdk::Clipboard {
    if clipboard_type == GHOSTTY_CLIPBOARD_SELECTION {
        display.primary_clipboard()
    } else {
        display.clipboard()
    }
}

unsafe extern "C" fn ghostty_read_clipboard_cb(
    userdata: *mut c_void,
    clipboard_type: c_int,
    state: *mut c_void,
) -> bool {
    if userdata.is_null() {
        return false;
    }
    let surface = unsafe { (*(userdata as *const ClipboardContext)).surface.get() };
    if surface.is_null() {
        return false;
    }
    let Some(display) = gtk::gdk::Display::default() else {
        return false;
    };
    let clipboard = clipboard_for_type(&display, clipboard_type);
    let surface_key = surface as usize;
    let state_addr = state as usize;
    clipboard.read_text_async(None::<&gtk::gio::Cancellable>, move |result| {
        let alive = SURFACES.with(|map| map.borrow().contains_key(&surface_key));
        if !alive {
            return;
        }
        let text = result
            .ok()
            .flatten()
            .and_then(|s| CString::new(s.as_str()).ok())
            .unwrap_or_default();
        unsafe {
            ghostty_surface_complete_clipboard_request(
                surface_key as ghostty_surface_t,
                text.as_ptr(),
                state_addr as *mut c_void,
                true,
            );
        }
    });
    true
}

unsafe extern "C" fn ghostty_confirm_read_clipboard_cb(
    userdata: *mut c_void,
    text: *const c_char,
    state: *mut c_void,
    _request_type: c_int,
) {
    if userdata.is_null() {
        return;
    }
    let surface = unsafe { (*(userdata as *const ClipboardContext)).surface.get() };
    if surface.is_null() {
        return;
    }
    let ptr = if text.is_null() { c"".as_ptr() } else { text };
    unsafe { ghostty_surface_complete_clipboard_request(surface, ptr, state, true) };
}

unsafe extern "C" fn ghostty_write_clipboard_cb(
    _userdata: *mut c_void,
    clipboard_type: c_int,
    contents: *const ghostty_clipboard_content_s,
    count: usize,
    _confirm: bool,
) {
    if count == 0 || contents.is_null() {
        return;
    }
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    let slice = unsafe { std::slice::from_raw_parts(contents, count) };
    for item in slice {
        if item.data.is_null() {
            continue;
        }
        let is_plain = if item.mime.is_null() {
            true
        } else {
            unsafe { CStr::from_ptr(item.mime) }
                .to_str()
                .map(|m| m.starts_with("text/plain"))
                .unwrap_or(false)
        };
        if is_plain && let Ok(text) = unsafe { CStr::from_ptr(item.data) }.to_str() {
            clipboard_for_type(&display, clipboard_type).set_text(text);
            return;
        }
    }
}
