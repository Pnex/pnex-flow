//! The desktop application: the window with the App, its menu, the window of the Node-RED editor,
//! and the life of the runtime (`engine.rs`). The App runs here as native code, so its requests
//! come from Rust: the page has no access to the runtime, and the runtime needs no CORS.

use crate::components::ui;
use crate::engine::{self, Engine, StartError};
use crate::i18n::text;
use crate::pages::editor::UNSAVED;
use crate::pages::editor_path;
use crate::{api, auth, native};
use dioxus::desktop::muda::accelerator::{Accelerator, CMD_OR_CTRL, Code};
use dioxus::desktop::muda::{AboutMetadata, Menu, MenuItem, PredefinedMenuItem, Submenu};
use dioxus::desktop::tao::event::{Event, WindowEvent};
use dioxus::desktop::tao::event_loop::EventLoopWindowTarget;
use dioxus::desktop::tao::window::{Icon, Window};
use dioxus::desktop::wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};
use dioxus::desktop::{
    Config, DesktopContext, LogicalSize, WindowBuilder, WindowCloseBehaviour, WindowConfig, icon_from_memory,
    use_muda_event_handler, use_wry_event_handler, window,
};
use dioxus::prelude::*;
use dioxus_i18n::t;
use std::cell::{Cell, RefCell};
use std::time::Duration;

const NAME: &str = "PNeX Flow";
const ICON: &[u8] = include_bytes!("../icons/128x128.png");
/// `editor::capture` takes the pointer for the element under it.
const HEAD: &str = concat!(
    "<style>",
    include_str!("../assets/tailwind.css"),
    "</style><script>document.addEventListener('pointerdown', (e) => { window.pnexPointerTarget = e.target; }, true);</script>"
);

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
    static EDITOR: RefCell<Option<Editor>> = const { RefCell::new(None) };
    /// What the event loop must do for the Node-RED editor: only it can make a window.
    static ORDER: Cell<Option<Order>> = const { Cell::new(None) };
    /// The Node-RED editor has undeployed changes.
    static EDITOR_UNSAVED: Cell<bool> = const { Cell::new(false) };
}

enum Order {
    Open(String),
    Close,
}

/// The window of the Node-RED editor. The view goes before its window and its context.
struct Editor {
    view: WebView,
    window: Window,
    _context: WebContext,
}

/// The next window can have the same address, so the menu must not keep it.
impl Drop for Editor {
    fn drop(&mut self) {
        let _ = set_menu(&self.window, false);
    }
}

/// Puts the menu on a window, or takes it away. macOS has one menu for all the windows.
#[allow(unused_variables)]
fn set_menu(window: &Window, shown: bool) -> dioxus::desktop::muda::Result<()> {
    MENU.with_borrow(|menu| {
        let Some(menu) = menu else { return Ok(()) };
        #[cfg(target_os = "linux")]
        {
            use dioxus::desktop::tao::platform::unix::WindowExtUnix;
            if shown {
                menu.init_for_gtk_window(window.gtk_window(), window.default_vbox())?;
            } else {
                menu.remove_for_gtk_window(window.gtk_window())?;
            }
        }
        #[cfg(windows)]
        {
            use dioxus::desktop::tao::platform::windows::WindowExtWindows;
            let handle = window.hwnd() as _;
            // SAFETY: the handle is the one of a window that lives.
            unsafe { if shown { menu.init_for_hwnd(handle)? } else { menu.remove_for_hwnd(handle)? } };
        }
        Ok(())
    })
}

pub fn launch(app: fn() -> Element) -> ! {
    let menu = menu();
    MENU.set(Some(menu.clone()));
    let main = WindowConfig::new()
        .with_window(window_builder().with_title(NAME))
        .with_menu(menu)
        .with_custom_head(HEAD.to_owned())
        .with_data_directory(native::dir().join("app"))
        .with_disable_drag_drop_handler(true)
        .with_navigation_handler(|_| false);
    let config = Config::new().with_window_config(main).with_custom_event_handler(|event, target| {
        match event {
            Event::WindowEvent { window_id, event: WindowEvent::CloseRequested, .. } => close_editor(*window_id),
            Event::LoopDestroyed => {
                EDITOR.take();
                ENGINE.take();
            }
            _ => {}
        }
        match ORDER.take() {
            Some(Order::Open(path)) => show_editor(&path, target),
            Some(Order::Close) => {
                EDITOR.take();
                EDITOR_UNSAVED.set(false);
            }
            None => {}
        }
    });
    dioxus::LaunchBuilder::desktop().with_cfg(config).launch(app);
    unreachable!("the event loop ends the program")
}

fn window_builder() -> WindowBuilder {
    WindowBuilder::new()
        .with_inner_size(LogicalSize::new(1280.0, 800.0))
        .with_min_inner_size(LogicalSize::new(800.0, 500.0))
        .with_window_icon(icon_from_memory::<Icon>(ICON).ok())
}

fn menu() -> Menu {
    let item = |id: &str, key: &str, code: Option<Code>| {
        MenuItem::with_id(id, text(key), true, code.map(|code| Accelerator::new(CMD_OR_CTRL, code)))
    };
    let about = AboutMetadata {
        name: Some(NAME.to_owned()),
        // CI gives the tag, which can have `-beta.N`.
        version: Some(
            option_env!("PNEX_FLOW_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")).trim_start_matches('v').to_owned(),
        ),
        comments: Some(text("desktop-about-text").to_owned()),
        copyright: Some("Copyright PNeX contributors".to_owned()),
        license: Some("Apache-2.0".to_owned()),
        icon: icon_from_memory(ICON).ok(),
        ..Default::default()
    };
    let main = Submenu::with_items(
        NAME,
        true,
        &[
            &item("app", "desktop-menu-app", None),
            &item("editor", "desktop-menu-editor", None),
            &PredefinedMenuItem::separator(),
            &item("data", "desktop-menu-data", None),
            &item("logs", "desktop-menu-logs", None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::about(Some(text("desktop-menu-about")), Some(about)),
            &item("quit", "desktop-quit", Some(Code::KeyQ)),
        ],
    );
    let menu = Menu::new();
    let added = main.and_then(|main| menu.append(&main));
    // macOS sends the keys of copy and paste to the page only with these items.
    #[cfg(target_os = "macos")]
    let added = added.and_then(|()| {
        menu.append(&Submenu::with_items(
            text("desktop-menu-edit"),
            true,
            &[
                &PredefinedMenuItem::undo(None),
                &PredefinedMenuItem::redo(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::cut(None),
                &PredefinedMenuItem::copy(None),
                &PredefinedMenuItem::paste(None),
                &PredefinedMenuItem::select_all(None),
            ],
        )?)
    });
    added.expect("the menu");
    menu
}

/// Opens the Node-RED editor in its window, at one flow.
pub fn open_editor(flow: Option<&str>) {
    ORDER.set(Some(Order::Open(editor_path(flow))));
    window().request_redraw();
}

fn show_editor(path: &str, target: &EventLoopWindowTarget<impl Sized + 'static>) {
    let url = api::url(path);
    let shown = EDITOR.with_borrow(|editor| {
        let Some(editor) = editor else { return false };
        editor.window.set_minimized(false);
        editor.window.set_focus();
        if let Some((_, flow)) = path.split_once("#flow/") {
            let _ = editor.view.evaluate_script(&format!("window.RED?.workspaces?.show({})", js(flow)));
        }
        true
    });
    if shown {
        return;
    }
    match new_editor(&url, target) {
        Ok(editor) => EDITOR.set(Some(editor)),
        Err(e) => {
            eprintln!("{NAME}: cannot open the window of the editor: {e}");
            let _ = native::open_url(&url);
        }
    }
}

/// The page gets the token of the App one time. It can say `dirty`, `clean`, `close`, and `open` with
/// a web address. Everything out of the runtime opens in the browser of the system.
fn new_editor(
    url: &str,
    target: &EventLoopWindowTarget<impl Sized + 'static>,
) -> Result<Editor, Box<dyn std::error::Error>> {
    let window = window_builder().with_title(format!("{NAME} - {}", text("desktop-editor-title"))).build(target)?;
    let mut context = WebContext::new(Some(native::dir().join("editor")));
    let main = MAIN.with_borrow(Clone::clone);
    let id = window.id();
    let key = auth::key();
    let script = format!(
        "if (location.origin === {origin} && !sessionStorage.getItem('pnex-flow.desktop')) {{
           sessionStorage.setItem('pnex-flow.desktop', '1');
           const token = {token};
           if (token) localStorage.setItem({key}, token);
         }}
         // The OAuth2 login opens an empty page in the click, then gives it the address.
         const open = window.open.bind(window);
         window.open = (url, ...rest) => url ? open(url, ...rest) : {{
           opener: null,
           close() {{}},
           set location(url) {{ window.ipc.postMessage('open ' + url); }},
         }};
         let dirty = false;
         setInterval(() => {{
           const now = !!window.RED?.nodes?.dirty?.();
           if (now !== dirty) window.ipc.postMessage(now ? 'dirty' : 'clean');
           dirty = now;
         }}, 250);",
        origin = js(&api::origin()),
        token = serde_json::to_string(&native::get_item(&key))?,
        key = js(&key),
    );
    let local = |url: &str| url == "about:blank" || is_local(url, &api::origin());
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(url)
        .with_clipboard(true)
        .with_initialization_script_for_main_only(format!("(() => {{ {script} }})();"), true)
        .with_navigation_handler(move |url| {
            // The frames of a page and the downloads have these schemes too.
            if local(&url) || url.starts_with("blob:") || url.starts_with("data:") {
                return true;
            }
            let _ = native::open_url(&url);
            false
        })
        .with_new_window_req_handler(|url, _| {
            let _ = native::open_url(&url);
            NewWindowResponse::Deny
        })
        .with_download_completed_handler(|_, path, done| {
            if let Some(directory) = path.as_deref().and_then(|path| path.parent()).filter(|_| done) {
                native::open_path(directory);
            }
        })
        .with_ipc_handler(move |request| match request.body().as_str() {
            "dirty" => EDITOR_UNSAVED.set(true),
            "clean" => EDITOR_UNSAVED.set(false),
            "close" => {
                ORDER.set(Some(Order::Close));
                // It has no window for this id: it only makes the event loop turn.
                if let Some(main) = &main {
                    main.close_window(id);
                }
            }
            message => {
                if let Some(Err(e)) = message.strip_prefix("open ").map(native::open_url) {
                    eprintln!("{NAME}: {e}");
                }
            }
        });
    set_menu(&window, true)?;
    #[cfg(target_os = "linux")]
    let view = {
        use dioxus::desktop::tao::platform::unix::WindowExtUnix;
        use dioxus::desktop::wry::WebViewBuilderExtUnix;
        builder.build_gtk(window.default_vbox().ok_or("no box in the window")?)?
    };
    #[cfg(not(target_os = "linux"))]
    let view = builder.build(&window)?;
    Ok(Editor { view, window, _context: context })
}

/// `url` is a page of the runtime. `http://127.0.0.1:1888.example.com` is not.
fn is_local(url: &str, origin: &str) -> bool {
    url.strip_prefix(origin).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
}

fn js(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// The user closes the window of the Node-RED editor. With undeployed changes, its page asks first.
fn close_editor(id: dioxus::desktop::tao::window::WindowId) {
    EDITOR.with_borrow(|editor| {
        let Some(editor) = editor.as_ref().filter(|editor| editor.window.id() == id) else { return };
        if !EDITOR_UNSAVED.get() {
            ORDER.set(Some(Order::Close));
            return;
        }
        let script = format!(
            "(() => {{
               if (window.pnexAsks) return;
               window.pnexAsks = true;
               const note = RED.notify({text}, {{ type: 'warning', modal: true, fixed: true, buttons: [
                 {{ text: {stay}, click: () => {{ window.pnexAsks = false; note.close(); }} }},
                 {{ text: {close}, class: 'primary', click: () => window.ipc.postMessage('close') }},
               ] }});
             }})();",
            text = js(text("desktop-unsaved-text")),
            stay = js(text("desktop-stay")),
            close = js(text("desktop-close-anyway")),
        );
        let _ = editor.view.evaluate_script(&script);
    });
}

thread_local! {
    static MAIN: RefCell<Option<DesktopContext>> = const { RefCell::new(None) };
}

#[derive(Clone, PartialEq)]
enum Phase {
    Starting,
    Ready,
    Failed(String),
}

/// The App in its window. The pages stay under an error of the runtime: their changes are not lost.
#[component]
pub fn Desktop(children: Element) -> Element {
    let mut phase = use_signal(|| Phase::Starting);
    let mut started = use_signal(|| false);
    let mut asks_quit = use_signal(|| false);
    use_hook(|| MAIN.set(Some(window())));
    use_drop(|| {
        MAIN.take();
    });
    let mut life = use_future(move || async move {
        phase.set(Phase::Starting);
        ENGINE.take();
        match Engine::start().await {
            Ok(engine) => ENGINE.set(Some(engine)),
            Err(error) => {
                let config = native::home().join("pnex-flow.toml").display().to_string();
                phase.set(Phase::Failed(match error {
                    StartError::Running(port) => t!("desktop-error-running", port: port.to_string()),
                    StartError::PortUsed(port) => t!("desktop-error-port", port: port.to_string(), config: config),
                    StartError::Other(detail) => detail,
                }));
                return;
            }
        }
        loop {
            if ENGINE.with_borrow_mut(|engine| engine.as_mut().is_none_or(Engine::ended)) {
                phase.set(Phase::Failed(engine::log_end()));
                return;
            }
            let starting = *phase.peek() == Phase::Starting;
            if starting && engine::ready().await {
                started.set(true);
                phase.set(Phase::Ready);
            }
            tokio::time::sleep(Duration::from_millis(if starting { 100 } else { 1000 })).await;
        }
    });
    let unsaved = || *UNSAVED.peek() || EDITOR_UNSAVED.get();
    let quit = || {
        window().set_close_behavior(WindowCloseBehaviour::WindowCloses);
        window().close();
    };
    let show = || {
        window().set_visible(true);
        window().set_minimized(false);
        window().set_focus();
    };
    use_wry_event_handler(move |event, _| {
        let Event::WindowEvent { window_id, event: WindowEvent::CloseRequested, .. } = event else { return };
        if *window_id != window().id() || asks_quit() || !unsaved() {
            return;
        }
        // The event loop cannot refuse to close. It can hide the window, which comes back with the question.
        window().set_close_behavior(WindowCloseBehaviour::WindowHides);
        let place = window().outer_position();
        spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            show();
            if let Ok(place) = place {
                window().set_outer_position(place);
            }
            window().set_close_behavior(WindowCloseBehaviour::WindowCloses);
            asks_quit.set(true);
        });
    });
    use_muda_event_handler(move |event| match event.id().0.as_str() {
        "app" => show(),
        "editor" if *phase.peek() == Phase::Ready => open_editor(None),
        "data" => native::open_path(&native::home()),
        "logs" => native::open_path(&engine::log_path()),
        "quit" if unsaved() => {
            show();
            asks_quit.set(true);
        }
        "quit" => quit(),
        _ => {}
    });
    rsx! {
        if started() {
            div { inert: (phase() != Phase::Ready || asks_quit()).then_some(true), {children} }
        }
        match phase() {
            Phase::Ready => rsx! {},
            Phase::Starting => rsx! {
                div { class: "fixed inset-0 z-50 flex items-center justify-center bg-ground font-sans text-slate",
                    p { role: "status", {t!("desktop-starting")} }
                }
            },
            Phase::Failed(detail) => rsx! {
                Dialog { title: t!("desktop-error-title"),
                    p { class: "max-h-64 overflow-auto whitespace-pre-wrap break-words font-mono text-sm select-text", "{detail}" }
                    p { class: "text-sm text-slate select-text",
                        {t!("desktop-error-log", path: engine::log_path().display().to_string())}
                    }
                    div { class: "flex flex-wrap justify-end gap-2",
                        button { class: ui::BTN_SECONDARY, onclick: move |_| quit(), {t!("desktop-quit")} }
                        button {
                            class: ui::BTN_SECONDARY,
                            onclick: move |_| native::open_path(&engine::log_path()),
                            {t!("desktop-menu-logs")}
                        }
                        button { class: ui::BTN_PRIMARY, onclick: move |_| life.restart(), {t!("desktop-retry")} }
                    }
                }
            },
        }
        if asks_quit() {
            Dialog { title: t!("desktop-unsaved-title"),
                p { class: "text-sm text-slate", {t!("desktop-unsaved-text")} }
                div { class: "flex justify-end gap-2",
                    button {
                        class: ui::BTN_SECONDARY,
                        onmounted: move |e| async move {
                            let _ = e.set_focus(true).await;
                        },
                        onclick: move |_| asks_quit.set(false),
                        {t!("desktop-stay")}
                    }
                    button { class: ui::BTN_DANGER_SOLID, onclick: move |_| quit(), {t!("desktop-quit-anyway")} }
                }
            }
        }
    }
}

#[component]
fn Dialog(title: String, children: Element) -> Element {
    rsx! {
        div { class: "fixed inset-0 z-50 flex items-center justify-center bg-ground/80 p-4 font-sans text-ink",
            div {
                class: "{ui::PANEL} flex w-full max-w-xl flex-col gap-4 p-6 shadow-xl",
                role: "alertdialog",
                aria_modal: "true",
                aria_label: "{title}",
                h2 { class: "text-lg font-semibold", "{title}" }
                {children}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_runtime_is_local() {
        let origin = "http://127.0.0.1:1888";
        for url in ["http://127.0.0.1:1888", "http://127.0.0.1:1888/?editor", "http://127.0.0.1:1888#flow/1"] {
            assert!(is_local(url, origin), "{url}");
        }
        for url in [
            "http://127.0.0.1:18880/",
            "http://127.0.0.1:1888.example.com/",
            "http://127.0.0.1:1888@example.com/",
            "https://example.com/",
        ] {
            assert!(!is_local(url, origin), "{url}");
        }
    }

    #[test]
    fn the_menu_has_its_texts() {
        for key in ["app", "editor", "data", "logs", "about", "edit"].map(|key| format!("desktop-menu-{key}")) {
            assert!(!text(&key).is_empty());
        }
        for key in ["about-text", "quit", "editor-title", "unsaved-text", "stay", "close-anyway"] {
            assert!(!text(&format!("desktop-{key}")).is_empty());
        }
    }
}
