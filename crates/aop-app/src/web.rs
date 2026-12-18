//! The browser build's start.
//!
//! The desktop's `main` claims the handoff socket, waits for the launcher's
//! splash and starts the assistant's endpoint. A page has none of those: it is
//! one tab, opened by whoever loaded it, with a canvas for its one window. So
//! this starts the same application on gpui's browser platform and opens the
//! same main window, and the rest of the program does not know the difference.

use std::rc::Rc;

use alterion_shell::{applog, fonts, icons, theme};
use gpui::App;
use gpui_platform_web::{WebBackendPreference, WebPlatform};
use wasm_bindgen::prelude::*;

/// What the page can ask for when it starts the application.
#[derive(Default)]
struct Options {
    backend: WebBackendPreference,
}

impl Options {
    fn read(value: &JsValue) -> Options {
        let mut options = Options::default();
        let get = |key: &str| js_sys::Reflect::get(value, &JsValue::from_str(key)).ok();
        if let Some(backend) = get("backend").and_then(|v| v.as_string()) {
            options.backend = match backend.as_str() {
                "webgl" | "webgl2" => WebBackendPreference::WebGl,
                "webgpu" => WebBackendPreference::WebGpu,
                _ => WebBackendPreference::Auto,
            };
        }
        options
    }
}

/// Start the application in this page. Called once, by the host script.
#[wasm_bindgen(js_name = start)]
pub fn start(options: JsValue) {
    gpui_platform::web_init();
    std::panic::set_hook(Box::new(crashed));
    listen_for_drops();
    alterion_shell::identity::init(&crate::identity::IDENTITY);
    applog::start();
    let options = Options::read(&options);
    // The page's disk is read back first, so settings, recent files and
    // recovery snapshots are there before anything asks for them.
    wasm_bindgen_futures::spawn_local(async move {
        alterion_fs::mount().await;
        run(options);
    });
}

fn run(options: Options) {
    // Single threaded: worker threads in a browser need SharedArrayBuffer,
    // which needs the page served with COOP and COEP headers, and a nightly
    // compiler for the atomics. Nothing here needs them.
    let platform = Rc::new(WebPlatform::new_with_backend(false, options.backend));
    gpui::Application::with_platform(platform)
        .with_assets(icons::Assets)
        .run(|cx: &mut App| {
            fonts::register(cx);
            cx.set_global(theme::Theme::new(theme::Palette::Dark));
            crate::open_main_window(cx);
            cx.activate(true);
        });
}

// ------------------------------------------------- a panic, and a file dropped

#[wasm_bindgen(inline_js = r#"
export function show_crash(message) {
    if (document.getElementById("aop-crash")) return;
    const cover = document.createElement("div");
    cover.id = "aop-crash";
    cover.setAttribute("role", "alertdialog");
    cover.style.cssText = "position:fixed;inset:0;z-index:2147483647;display:flex;" +
        "align-items:center;justify-content:center;background:rgba(20,22,26,.82);" +
        "font:14px/1.5 system-ui,sans-serif;color:#1d1f23";
    const card = document.createElement("div");
    card.style.cssText = "background:#fff;border-radius:8px;padding:24px 28px;max-width:560px;" +
        "box-shadow:0 12px 40px rgba(0,0,0,.4)";
    const heading = document.createElement("h2");
    heading.textContent = "Something went wrong";
    heading.style.cssText = "margin:0 0 8px;font-size:18px";
    const text = document.createElement("p");
    text.textContent = "Alterion Open Project stopped and cannot carry on in this tab. " +
        "Reload to start it again: plans saved in the browser are kept, and a plan " +
        "with unsaved changes is offered back from its last recovery snapshot.";
    text.style.margin = "0 0 12px";
    const detail = document.createElement("details");
    const summary = document.createElement("summary");
    summary.textContent = "Details";
    const pre = document.createElement("pre");
    pre.textContent = message;
    pre.style.cssText = "white-space:pre-wrap;font-size:12px;max-height:200px;overflow:auto;" +
        "background:#f3f4f6;padding:8px;border-radius:4px";
    detail.append(summary, pre);
    const reload = document.createElement("button");
    reload.textContent = "Reload";
    reload.style.cssText = "margin-top:16px;padding:6px 18px;border:0;border-radius:4px;" +
        "background:#2e5f64;color:#fff;font:inherit;cursor:pointer";
    reload.onclick = () => location.reload();
    card.append(heading, text, detail, reload);
    cover.append(card);
    document.body.append(cover);
}

export function listen_for_drops(open) {
    const carriesFiles = (event) =>
        event.dataTransfer && Array.from(event.dataTransfer.types || []).includes("Files");
    window.addEventListener("dragover", (event) => {
        if (carriesFiles(event)) {
            event.preventDefault();
            event.dataTransfer.dropEffect = "copy";
        }
    });
    window.addEventListener("drop", async (event) => {
        const file = event.dataTransfer && event.dataTransfer.files && event.dataTransfer.files[0];
        if (!file) return;
        event.preventDefault();
        open(file.name, new Uint8Array(await file.arrayBuffer()));
    });
}
"#)]
extern "C" {
    fn show_crash(message: &str);
    #[wasm_bindgen(js_name = listen_for_drops)]
    fn listen_for_drops_js(open: &Closure<dyn FnMut(String, js_sys::Uint8Array)>);
}

/// A panic cannot be recovered from in the browser: the build aborts, and
/// whatever was borrowed stays borrowed. So the page is told plainly, the
/// payload goes to the console and to the host, and the way out is a reload.
fn crashed(info: &std::panic::PanicHookInfo<'_>) {
    let message = info.to_string();
    web_sys::console::error_1(&JsValue::from_str(&format!("Alterion Open Project: {message}")));
    show_crash(&message);
    // try_borrow: the panic may have happened with the host borrowed.
    let on_error = HOST.with(|host| host.try_borrow().ok().and_then(|host| host.on_error.clone()));
    if let Some(on_error) = on_error {
        let _ = on_error.call1(&JsValue::NULL, &JsValue::from_str(&message));
    }
}

/// Panic on purpose, so a test can see the notice and the host's onError.
#[wasm_bindgen(js_name = __panicForTesting)]
pub fn panic_for_testing() {
    panic!("a panic asked for by __panicForTesting");
}

/// A file dropped anywhere on the page is opened, as if it had been uploaded
/// and chosen in Open.
fn listen_for_drops() {
    let open = Closure::<dyn FnMut(String, js_sys::Uint8Array)>::new(|name: String, bytes: js_sys::Uint8Array| {
        if let Err(why) = open_plan(name.clone(), bytes.to_vec()) {
            applog::applog!("drop: {name} could not be opened: {why:?}");
        }
    });
    listen_for_drops_js(&open);
    // For the life of the page.
    open.forget();
}

// ---------------------------------------------------------------- the host API
//
// What a page embedding this build can do with it, from JavaScript. The
// wrapper in `web/aop-host.js` turns these into the documented API.

thread_local! {
    static HOST: std::cell::RefCell<Host> = std::cell::RefCell::new(Host::default());
}

/// The application, as the page reaches it.
#[derive(Default)]
struct Host {
    app: Option<gpui::AsyncApp>,
    state: Option<gpui::WeakEntity<crate::state::AppState>>,
    on_save: Option<js_sys::Function>,
    on_ready: Option<js_sys::Function>,
    on_error: Option<js_sys::Function>,
    on_selection: Option<js_sys::Function>,
    /// The selection the page was last told about.
    selection: Vec<usize>,
}

/// Remember the plan's state once the window has made it, and tell the page
/// the application is ready.
pub fn adopt(state: &gpui::Entity<crate::state::AppState>, cx: &mut App) {
    let ready = HOST.with(|host| {
        let mut host = host.borrow_mut();
        host.app = Some(cx.to_async());
        host.state = Some(state.downgrade());
        host.on_ready.clone()
    });
    // Every change to the plan's state notifies; the page hears about the
    // ones that moved the selection.
    cx.observe(state, |state, cx| {
        let selection = state.read(cx).selection.clone();
        let callback = HOST.with(|host| {
            let mut host = host.borrow_mut();
            if host.selection == selection {
                return None;
            }
            host.selection = selection;
            host.on_selection.clone()
        });
        if let Some(callback) = callback {
            // After this update, so a page that asks for the tasks straight
            // away does not find the state mid-change.
            wasm_bindgen_futures::spawn_local(async move {
                let tasks = selected_tasks().unwrap_or_else(|_| "[]".into());
                let _ = callback.call1(&JsValue::NULL, &JsValue::from_str(&tasks));
            });
        }
    })
    .detach();
    if let Some(ready) = ready {
        // After this frame, so the window is there to be talked to.
        cx.defer(move |_| {
            let _ = ready.call0(&JsValue::NULL);
        });
    }
}

/// Run `f` on the plan's state, if the application is up.
fn with_state<R>(f: impl FnOnce(&mut crate::state::AppState) -> R) -> Result<R, JsValue> {
    use crate::state::Edit;
    let (app, state) = HOST.with(|host| {
        let host = host.borrow();
        (host.app.clone(), host.state.clone())
    });
    let (Some(app), Some(state)) = (app, state) else {
        return Err(JsValue::from_str("the application has not started"));
    };
    let state = state.upgrade().ok_or_else(|| JsValue::from_str("the plan has closed"))?;
    Ok(app.update(|cx| state.edit(cx, f)))
}

/// A file was written to the page's disk: tell the page.
pub fn saved(path: &std::path::Path) {
    let Some(callback) = HOST.with(|host| host.borrow().on_save.clone()) else { return };
    let Ok(bytes) = alterion_fs::read(path) else { return };
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let detail = js_sys::Object::new();
    let set = |key: &str, value: JsValue| js_sys::Reflect::set(&detail, &key.into(), &value);
    let _ = set("name", name.into());
    let _ = set("path", path.display().to_string().into());
    let _ = set("bytes", js_sys::Uint8Array::from(bytes.as_slice()).into());
    let _ = callback.call1(&JsValue::NULL, &detail);
}

/// Called with no arguments once the main window is up.
#[wasm_bindgen(js_name = onReady)]
pub fn on_ready(callback: js_sys::Function) {
    HOST.with(|host| host.borrow_mut().on_ready = Some(callback));
}

/// Called with `{ name, path, bytes }` whenever a file is saved or exported.
#[wasm_bindgen(js_name = onSave)]
pub fn on_save(callback: js_sys::Function) {
    HOST.with(|host| host.borrow_mut().on_save = Some(callback));
}

/// Called with the panic's message if the application stops. The page has
/// already been covered with a notice offering a reload.
#[wasm_bindgen(js_name = onError)]
pub fn on_error(callback: js_sys::Function) {
    HOST.with(|host| host.borrow_mut().on_error = Some(callback));
}

/// Open a plan the page holds: any format the application opens (`.aprj`,
/// `.mpp`, `.xml`, `.xlsx`, `.csv` and the rest), told apart by `name`. It
/// is put in the page's Documents folder first, so Save writes it back there.
#[wasm_bindgen(js_name = openPlan)]
pub fn open_plan(name: String, bytes: Vec<u8>) -> Result<(), JsValue> {
    let file = std::path::Path::new(&name)
        .file_name()
        .ok_or_else(|| JsValue::from_str("the plan needs a file name"))?
        .to_owned();
    let path = std::path::PathBuf::from(alterion_fs::WEB_HOME).join("Documents").join(file);
    alterion_fs::write(&path, &bytes).map_err(|why| JsValue::from_str(&why.to_string()))?;
    with_state(move |s| s.guard(crate::state::PendingAction::Open(path)))
}

/// The open plan, in the application's own format.
#[wasm_bindgen(js_name = planBytes)]
pub fn plan_bytes() -> Result<Vec<u8>, JsValue> {
    with_state(|s| aop_core::persist::to_bytes(&s.project))?
        .map_err(|why| JsValue::from_str(&why.to_string()))
}

/// The open plan's name, and whether it has changes not yet saved.
#[wasm_bindgen(js_name = planStatus)]
pub fn plan_status() -> Result<JsValue, JsValue> {
    let (name, dirty) = with_state(|s| {
        let name = s.file_path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        (name, s.dirty)
    })?;
    let status = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&status, &"name".into(), &name.map(JsValue::from).unwrap_or(JsValue::NULL));
    let _ = js_sys::Reflect::set(&status, &"dirty".into(), &dirty.into());
    Ok(status.into())
}

/// Save the open plan where it was opened from, as the Save button does.
/// Returns false when it has never been saved, which is when Save would ask
/// where.
#[wasm_bindgen(js_name = save)]
pub fn save() -> Result<bool, JsValue> {
    with_state(|s| s.save())
}

// ------------------------------------------------------- the extension hook
//
// A page adds one ribbon tab of its own, between View and Help, with groups
// of buttons. A button press calls the page back with the button's id. The
// application knows nothing of what the buttons do; the page does that
// through the API above (planBytes, openPlan, save) and its own UI.

#[derive(serde::Deserialize)]
struct TabSpec {
    label: String,
    groups: Vec<GroupSpec>,
}

#[derive(serde::Deserialize)]
struct GroupSpec {
    label: String,
    buttons: Vec<ButtonSpec>,
}

#[derive(serde::Deserialize)]
struct ButtonSpec {
    id: String,
    label: String,
    #[serde(default = "default_icon")]
    icon: String,
    #[serde(default)]
    small: bool,
    #[serde(default = "enabled")]
    enabled: bool,
}

fn default_icon() -> String {
    "add".into()
}

fn enabled() -> bool {
    true
}

/// The page's tab, with every string the ribbon keeps by `&'static str`
/// made static once, when the tab is set. A page sets its tab once or a few
/// times, so what this keeps is small and bounded by what it sends.
struct HostTab {
    label: &'static str,
    groups: Vec<(&'static str, Vec<(&'static str, &'static str, &'static str, bool, bool)>)>,
}

thread_local! {
    static HOST_TAB: std::cell::RefCell<Option<HostTab>> = const { std::cell::RefCell::new(None) };
    static ON_COMMAND: std::cell::RefCell<Option<js_sys::Function>> = const { std::cell::RefCell::new(None) };
}

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

const WITH_HOST: [crate::state::RibbonTab; 7] = {
    use crate::state::RibbonTab;
    [
        RibbonTab::Task,
        RibbonTab::Resource,
        RibbonTab::Report,
        RibbonTab::Project,
        RibbonTab::View,
        RibbonTab::Host,
        RibbonTab::Help,
    ]
};

/// The ribbon's tabs: the application's, and the page's when it has one.
pub fn ribbon_tabs() -> &'static [crate::state::RibbonTab] {
    if HOST_TAB.with(|tab| tab.borrow().is_some()) {
        &WITH_HOST
    } else {
        &crate::state::RibbonTab::ORDER
    }
}

pub fn host_tab_label() -> &'static str {
    HOST_TAB.with(|tab| tab.borrow().as_ref().map(|tab| tab.label)).unwrap_or("")
}

/// The page's groups, drawn with the same pieces as every other tab.
pub fn host_groups(
    kit: &alterion_shell::ribbon::Kit<crate::ribbon::Ribbon>,
    cx: &mut App,
) -> Vec<gpui::AnyElement> {
    let groups = HOST_TAB.with(|tab| {
        tab.borrow().as_ref().map(|tab| tab.groups.clone()).unwrap_or_default()
    });
    groups
        .into_iter()
        .map(|(title, buttons)| {
            let children = buttons
                .into_iter()
                .map(|(id, caption, icon, small, enabled)| {
                    let press = move |_: &_, _: &mut gpui::Window, _: &mut App| command(id);
                    if small {
                        kit.small(id, icon, caption, enabled, press, cx)
                    } else {
                        kit.big(id, icon, caption, enabled, press, cx)
                    }
                })
                .collect();
            kit.group(title, children)
        })
        .collect()
}

fn command(id: &str) {
    let Some(callback) = ON_COMMAND.with(|c| c.borrow().clone()) else { return };
    // After the click has been handled, so a page that answers by calling
    // back into the application does not find it mid-update.
    let id = JsValue::from_str(id);
    wasm_bindgen_futures::spawn_local(async move {
        let _ = callback.call1(&JsValue::NULL, &id);
    });
}

/// Add the page's own ribbon tab, or replace it:
/// `{ label, groups: [{ label, buttons: [{ id, label, icon?, small?, enabled? }] }] }`.
/// `icon` is one of the application's icon names. Pass `null` to remove it.
#[wasm_bindgen(js_name = setRibbonTab)]
pub fn set_ribbon_tab(spec: JsValue) -> Result<(), JsValue> {
    let tab = if spec.is_null() || spec.is_undefined() {
        None
    } else {
        let text: String = js_sys::JSON::stringify(&spec)?.into();
        let spec: TabSpec =
            serde_json::from_str(&text).map_err(|why| JsValue::from_str(&why.to_string()))?;
        Some(HostTab {
            label: leak(spec.label),
            groups: spec
                .groups
                .into_iter()
                .map(|group| {
                    let buttons = group
                        .buttons
                        .into_iter()
                        .map(|b| (leak(b.id), leak(b.label), leak(b.icon), b.small, b.enabled))
                        .collect();
                    (leak(group.label), buttons)
                })
                .collect(),
        })
    };
    let removed = tab.is_none();
    HOST_TAB.with(|slot| *slot.borrow_mut() = tab);
    // Redraw, and leave the page's tab if it has just gone.
    let _ = with_state(move |s| {
        if removed && s.tab == crate::state::RibbonTab::Host {
            s.tab = crate::state::RibbonTab::Task;
        }
    });
    Ok(())
}

/// Called with a button's id when one on the page's tab is pressed.
#[wasm_bindgen(js_name = onCommand)]
pub fn on_command(callback: js_sys::Function) {
    ON_COMMAND.with(|c| *c.borrow_mut() = Some(callback));
}

/// The selected tasks, as the plan file stores them, for a page's side panel.
#[wasm_bindgen(js_name = selectedTasks)]
pub fn selected_tasks() -> Result<String, JsValue> {
    with_state(|s| {
        let picked: Vec<_> = s.selection.iter().filter_map(|&row| s.project.tasks.get(row)).collect();
        serde_json::to_string(&picked).unwrap_or_else(|_| "[]".into())
    })
}

/// Called with the selected tasks, as JSON in the form `selectedTasks`
/// returns, whenever the selection changes.
#[wasm_bindgen(js_name = onSelection)]
pub fn on_selection(callback: js_sys::Function) {
    HOST.with(|host| host.borrow_mut().on_selection = Some(callback));
}

/// Who the page has signed in, for `setSession`.
#[derive(serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Profile {
    subject: String,
    name: String,
    email: String,
    picture: Option<String>,
    /// Seconds the token is good for. An hour when the page does not say.
    expires_in: Option<i64>,
    /// The identity provider the token is from, when it is not the one in
    /// Options.
    issuer: Option<String>,
}

/// Sign the application in with a token the page already holds, so a person
/// signed in to the host is signed in here too. `profile` is
/// `{ subject, name, email, picture?, expiresIn?, issuer? }`.
///
/// The token is not renewed here and not kept across reloads: call this
/// again with a fresh one before `expiresIn` runs out, and after a reload.
/// `setSession(null)` signs out here without revoking anything, since the
/// page owns the token.
#[wasm_bindgen(js_name = setSession)]
pub fn set_session(token: Option<String>, profile: JsValue) -> Result<(), JsValue> {
    let Some(token) = token.filter(|token| !token.trim().is_empty()) else {
        return with_state(|s| {
            s.session = None;
            s.account = None;
            s.device = None;
            s.stop_live(None);
            s.status = "Signed out".into();
        });
    };
    let profile: Profile = if profile.is_null() || profile.is_undefined() {
        Profile::default()
    } else {
        let text: String = js_sys::JSON::stringify(&profile)?.into();
        serde_json::from_str(&text).map_err(|why| JsValue::from_str(&why.to_string()))?
    };
    with_state(move |s| {
        let issuer = profile.issuer.clone().unwrap_or_else(|| s.idp_issuer.trim().to_string());
        let name = if profile.name.trim().is_empty() {
            profile.email.split('@').next().unwrap_or_default().to_string()
        } else {
            profile.name.clone()
        };
        let account = alterion_shell::cloud::Account {
            subject: profile.subject,
            name,
            email: profile.email,
            picture: profile.picture,
        };
        let session = alterion_shell::cloud::Session::from_host(
            &issuer,
            s.idp_client_id.trim(),
            token,
            profile.expires_in.unwrap_or(3600),
            account,
        );
        s.sign_in_landed(Ok(session));
    })
}

/// The templates a plan can start from, as `[{ id, name, tasks }]`.
#[wasm_bindgen(js_name = templates)]
pub fn templates() -> String {
    let list: Vec<serde_json::Value> = aop_core::templates::all()
        .iter()
        .map(|t| serde_json::json!({ "id": t.id, "name": t.name, "tasks": t.task_count() }))
        .collect();
    serde_json::Value::Array(list).to_string()
}

/// Start a new plan from a template, as File > New does.
#[wasm_bindgen(js_name = newFromTemplate)]
pub fn new_from_template(id: String) -> Result<(), JsValue> {
    with_state(move |s| s.new_from_template(&id))
}

// ------------------------------------------------------------ for the tests
//
// What `web/qa.py` drives the application through: the ribbon's commands by
// id, the tab, and a summary of what is on screen. Not part of the host API.

fn qa_tab(label: &str) -> Option<crate::state::RibbonTab> {
    use crate::state::RibbonTab;
    let mut all = ribbon_tabs().to_vec();
    all.push(RibbonTab::Format);
    all.into_iter().find(|tab| match tab {
        RibbonTab::Host => host_tab_label() == label,
        other => other.label() == label,
    })
}

/// Show a ribbon tab by its label, and forget the commands drawn before.
#[wasm_bindgen(js_name = __qaSetTab)]
pub fn qa_set_tab(label: String) -> Result<bool, JsValue> {
    let Some(tab) = qa_tab(&label) else { return Ok(false) };
    alterion_shell::ribbon::probe::clear();
    with_state(move |s| {
        s.backstage = None;
        // Collapse Ribbon is one of the commands a run goes through, and a
        // collapsed ribbon draws no buttons to find.
        s.ribbon_collapsed = false;
        s.tab = tab;
    })?;
    Ok(true)
}

/// The commands the visible tab drew: `[[id, caption, enabled], ...]`.
#[wasm_bindgen(js_name = __qaCommands)]
pub fn qa_commands() -> String {
    serde_json::to_string(&alterion_shell::ribbon::probe::commands()).unwrap_or_else(|_| "[]".into())
}

/// Run one of them, as a click would. False when it was not drawn.
#[wasm_bindgen(js_name = __qaRun)]
pub fn qa_run(id: String) -> Result<bool, JsValue> {
    let Some(run) = alterion_shell::ribbon::probe::find(&id) else { return Ok(false) };
    let app = HOST.with(|host| host.borrow().app.clone()).ok_or("the application has not started")?;
    app.update(|cx| {
        let Some(window) = cx.windows().first().copied() else { return Ok(false) };
        window
            .update(cx, |_, window, cx| run(window, cx))
            .map(|_| true)
            .map_err(|why| JsValue::from_str(&why.to_string()))
    })
}

/// What is on screen, as JSON: tab, view, dialog, backstage page, status.
#[wasm_bindgen(js_name = __qaState)]
pub fn qa_state() -> Result<String, JsValue> {
    with_state(|s| {
        serde_json::json!({
            "tab": format!("{:?}", s.tab),
            "view": format!("{:?}", s.view),
            "dialog": s.dialog.as_ref().map(|d| format!("{d:?}")),
            "backstage": s.backstage.as_ref().map(|b| format!("{b:?}")),
            "status": s.status,
            "message": s.cloud_message.clone().or_else(|| s.backstage_message.clone()),
            "tasks": s.project.tasks.len(),
            "dirty": s.dirty,
        })
        .to_string()
    })
}

/// Close whatever dialog or backstage page is open.
#[wasm_bindgen(js_name = __qaClose)]
pub fn qa_close() -> Result<(), JsValue> {
    with_state(|s| {
        s.dialog = None;
        s.backstage = None;
    })
}

/// Select these rows, as clicking them would.
#[wasm_bindgen(js_name = __qaSelect)]
pub fn qa_select(rows: Vec<u32>) -> Result<(), JsValue> {
    with_state(move |s| s.selection = rows.into_iter().map(|row| row as usize).collect())
}

/// Export the open plan as `name` (its extension picks the format) into the
/// page's Documents folder, through the Export page's writer. Returns the
/// path written to; the host's onSave hears of it as for any export.
#[wasm_bindgen(js_name = __qaExport)]
pub fn qa_export(name: String) -> Result<String, JsValue> {
    let path = std::path::PathBuf::from(alterion_fs::WEB_HOME).join("Documents").join(&name);
    let extension = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let (app, state) = HOST.with(|host| {
        let host = host.borrow();
        (host.app.clone(), host.state.clone())
    });
    let (Some(app), Some(state)) = (app, state.and_then(|s| s.upgrade())) else {
        return Err("the application has not started".into());
    };
    let target = path.clone();
    let known = app.update(|cx| crate::backstage::export_for_tests(&state, &extension, target, cx));
    if !known {
        return Err(JsValue::from_str(&format!("no export writes .{extension}")));
    }
    Ok(path.display().to_string())
}

/// A file on the page's disk, for a test to read back what an export wrote.
#[wasm_bindgen(js_name = __qaRead)]
pub fn qa_read(path: String) -> Result<Vec<u8>, JsValue> {
    alterion_fs::read(&path).map_err(|why| JsValue::from_str(&why.to_string()))
}

/// Download one of the spelling dictionaries (`en_GB`, `fr_FR`, ...) the way
/// Options does, checksum and all, and resolve to the bytes kept.
#[wasm_bindgen(js_name = __qaDictionary)]
pub async fn qa_dictionary(code: String) -> Result<usize, JsValue> {
    let entry = crate::dictionary::CATALOGUE
        .iter()
        .find(|entry| entry.code == code)
        .ok_or_else(|| JsValue::from_str("no such dictionary"))?;
    crate::dictionary::download(entry).await.map_err(|why| JsValue::from_str(&why))
}
