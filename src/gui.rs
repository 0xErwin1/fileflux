//! GUI startup: logging, the Bolt theme (Bolt's existing dark palette) and
//! the explorer or viewer window inside `gpui_component`'s [`Root`], reusing the
//! startup lifecycle the setup screen proved.

use std::borrow::Cow;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use anyhow::Result;
use fileflux::cli::Target;
use fileflux::dbus::{Primary, Request};
use gpui::{
    App, AppContext as _, AssetSource, Bounds, Global, QuitMode, Task, TitlebarOptions,
    WindowBounds, WindowHandle, WindowId, WindowOptions, px, size,
};
use gpui_component::Root;

use crate::explorer::persist::Startup;
use crate::explorer::{Explorer, bind_keys};
use crate::theme;
use crate::viewer;

/// How often the app-level pump looks for a forwarded request when no
/// explorer window is open to take it.
const REQUEST_STEP: Duration = Duration::from_millis(50);

/// How long quitting gets before the process exits anyway: tearing the last
/// window down joins its watcher, device and bus threads on this thread, and
/// one that never returns must not leave the process behind.
const EXIT_GRACE: Duration = Duration::from_secs(3);

/// The exit status of a window that closed and a process that had to be let
/// go after [`EXIT_GRACE`]: closing the last window is not a failure.
const EXIT_OK: i32 = 0;

/// Initializes logging; call once, before anything logs.
pub(crate) fn init_logging() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
}

/// Installs the Bolt theme and opens the explorer
/// window at the resolved directory (home when none) or the image viewer,
/// running until the last window closes.
pub(crate) fn open(
    target: Target,
    desktop: Option<fileflux::dbus::Primary>,
) -> std::process::ExitCode {
    let desktop = desktop.map(Rc::new);

    let startup_error: Rc<RefCell<Option<anyhow::Error>>> = Rc::default();

    let window_name = match &target {
        Target::Explorer(_) => "explorer",
        Target::Viewer(_) => "viewer",
    };
    let target = Rc::new(target);
    let error_slot = Rc::clone(&startup_error);
    let requests = desktop.clone();
    gpui_platform::application()
        .with_assets(assets())
        .run(move |cx: &mut App| {
            // Closing the last window ends the process, whatever closed it.
            // Said here rather than left to the platform's default, and
            // backed by [`quit`], so no close path can leave it running.
            cx.set_quit_mode(QuitMode::LastWindowClosed);
            cx.set_global(ExplorerWindows::default());
            cx.on_window_closed(|cx, window_id| {
                cx.default_global::<ExplorerWindows>().forget(window_id);
                if cx.windows().is_empty() {
                    quit(cx);
                }
            })
            .detach();

            if let Some(desktop) = &desktop {
                cx.set_global(crate::explorer::desktop::DesktopLink(Rc::clone(desktop)));
            }
            let opened = match &*target {
                Target::Explorer(start) => open_explorer_window(start.clone(), None, cx),
                Target::Viewer(launch) => viewer::open_window(launch, cx),
            };
            let error_slot = Rc::clone(&error_slot);
            let requests = requests.clone();
            cx.spawn(async move |cx: &mut gpui::AsyncApp| {
                if let Err(error) = opened.await {
                    error_slot.replace(Some(error));
                    cx.update(|cx| cx.quit());
                    return;
                }
                // A forwarded launch must end with a window even when this
                // process has none: the app-level pump opens one, since only a
                // window's own pump could take the request otherwise.
                if let Some(requests) = requests {
                    cx.update(|cx| pump_requests(requests, cx));
                }
            })
            .detach();
        });

    match startup_error.take() {
        None => std::process::ExitCode::SUCCESS,
        Some(error) => {
            eprintln!("fileflux: failed to open the {window_name} window: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// The explorer windows of this process: a forwarded request with none of them
/// open has nowhere to land, so the app-level pump opens one.
#[derive(Debug, Default)]
struct ExplorerWindows(Vec<WindowId>);

impl Global for ExplorerWindows {}

impl ExplorerWindows {
    fn opened(&mut self, window: WindowId) {
        self.0.push(window);
    }

    fn forget(&mut self, window: WindowId) {
        self.0.retain(|id| *id != window);
    }

    fn none(&self) -> bool {
        self.0.is_empty()
    }
}

/// Marks that the theme is installed and the explorer's keys are bound: a
/// second explorer window — one the app-level pump opens — installs neither
/// again.
#[derive(Debug)]
struct ExplorerDefaults;

impl Global for ExplorerDefaults {}

/// Drains forwarded requests while no explorer window is open. A window's own
/// [`pump_desktop`](Explorer::pump_desktop) takes them otherwise, so a request
/// that finds no window opens one here for its first target.
fn pump_requests(primary: Rc<Primary>, cx: &App) {
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        loop {
            cx.background_executor().timer(REQUEST_STEP).await;
            // Awaited here so the next step cannot open a second window while
            // this one is still pending.
            if show_without_window(&primary, cx).await {
                log::info!("a forwarded launch opened a window");
            }
        }
    })
    .detach();
}

/// Takes the next request when no explorer window can, and opens a window on
/// it. `true` when one was opened. A request that cannot be shown stays
/// unanswered on purpose: its launcher then opens an instance of its own.
async fn show_without_window(primary: &Primary, cx: &mut gpui::AsyncApp) -> bool {
    if !cx.update(|cx| cx.default_global::<ExplorerWindows>().none()) {
        return false;
    }
    let Some(pending) = primary.try_recv() else {
        return false;
    };
    let request = pending.request().clone();
    let start = request.start().map(Path::to_path_buf);
    let opening = cx.update(|cx| open_explorer_window(start, Some(request), cx));
    let handle = match opening.await {
        Ok(handle) => handle,
        Err(error) => {
            log::error!("cannot open a window for the forwarded launch: {error:#}");
            return false;
        }
    };
    // The launch is answered once the window drew: a window that never became
    // visible is no answer, and dropping `pending` unanswered lets the
    // launching process open its own instance instead.
    let drawn = handle.update(cx, |_root, window, _cx| {
        window.on_next_frame(move |_, _| pending.shown());
    });
    match &drawn {
        Ok(()) => true,
        Err(error) => {
            log::warn!("the window opened for a forwarded launch closed at once: {error:#}");
            false
        }
    }
}

/// Quits after the last window closed, and makes sure the process follows:
/// everything the window owned — its watcher, device and bus threads, its
/// clipboard handover — is torn down on this thread after the quit signal, so
/// a teardown that does not return would leave a process with no window that
/// still answers to the single-instance name and swallows every later launch.
fn quit(cx: &mut App) {
    cx.quit();
    if let Err(error) = exit_after(EXIT_GRACE, || std::process::exit(EXIT_OK)) {
        log::warn!("no exit watchdog thread: {error}");
    }
}

/// Runs `exit` on its own thread after `grace`: [`quit`] uses it so the process
/// never outlives its last window by more than that.
fn exit_after(grace: Duration, exit: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("fileflux-exit".into())
        .spawn(move || {
            std::thread::sleep(grace);
            exit();
        })
        .map(drop)
}

/// The Lucide icons gpui-component bundles plus the installed icon theme's
/// files: relative paths keep coming from the bundled catalog, and a path
/// starting with `/` — an icon `core::icons` resolved on disk — is read
/// from the filesystem, which is what lets a theme SVG render through
/// `svg().path(...)`. Pass it to `application().with_assets`; without it,
/// icons paint nothing.
fn assets() -> impl gpui::AssetSource {
    ThemeAssets
}

/// The asset source behind [`assets`]: everything the bundled Lucide
/// catalog serves, with absolute paths read from disk on top.
#[derive(Clone, Copy, Debug, Default)]
struct ThemeAssets;

impl AssetSource for ThemeAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.starts_with('/') {
            return match std::fs::read(path) {
                Ok(bytes) => Ok(Some(Cow::Owned(bytes))),
                Err(error) => {
                    log::debug!("cannot read the theme icon {path}: {error}");
                    Ok(None)
                }
            };
        }
        gpui_kit_assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<gpui::SharedString>> {
        gpui_kit_assets::AllAssets.list(path)
    }
}

/// Installs the theme, binds the explorer's keys and opens the explorer
/// window wrapped in gpui-component's [`Root`]. `request` is a forwarded
/// launch the window was opened for: it is shown on top of `start`.
fn open_explorer_window(
    start: Option<PathBuf>,
    request: Option<Request>,
    cx: &mut App,
) -> Task<Result<WindowHandle<Root>>> {
    if !cx.has_global::<ExplorerDefaults>() {
        theme::install(theme::STARTUP_PALETTE, cx);
        bind_keys(cx);
        cx.set_global(ExplorerDefaults);
    }

    // The settings and session files are small: read them here, before the
    // window opens, so its size and the first tabs are the saved ones. A
    // path on the command line wins over the saved session.
    let startup = Startup::load(start.as_deref());
    let window_size = (
        startup.preferences.window_width as f32,
        startup.preferences.window_height as f32,
    );
    let bounds = Bounds::centered(None, size(px(window_size.0), px(window_size.1)), cx);
    let options = WindowOptions {
        app_id: Some("fileflux".into()),
        titlebar: Some(TitlebarOptions {
            title: Some(
                fileflux::core::admin::window_title(
                    &theme::brand().name,
                    fileflux::core::owner_helper::is_root(),
                )
                .into(),
            ),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        ..Default::default()
    };

    cx.open_window(options, move |window, cx| {
        // Registered before the open is awaited, so a forwarded launch sees
        // this window as soon as it exists. Nothing in the open can fail after
        // this closure runs.
        cx.default_global::<ExplorerWindows>()
            .opened(window.window_handle().window_id());
        // A development build can be driven by `gpui-mcp`; a release build
        // compiles this to nothing.
        crate::ui_automation::install(window, cx);
        let explorer = cx.new(|cx| Explorer::new(start, startup, window, cx));
        // A window opened for a forwarded launch shows its folder and its
        // selection before it takes the focus.
        if let Some(request) = request {
            explorer.update(cx, |explorer, cx| {
                explorer.show_request_on_start(request, window, cx);
            });
        }
        explorer.update(cx, |explorer, cx| {
            explorer.initial_focus().focus(window, cx);
        });
        // Closing the window saves what the debounce has not yet written.
        let closing = explorer.clone();
        window.on_window_should_close(cx, move |window, cx| {
            closing.update(cx, |explorer, _cx| explorer.flush_persistence(window));
            true
        });
        cx.new(|cx| Root::new(explorer, window, cx))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The watchdog [`quit`] arms runs its exit on its own thread once the
    /// grace is over: a teardown that hangs still ends the process.
    #[test]
    fn the_exit_watchdog_runs_its_exit_after_the_grace() -> TestResult {
        let (fired, watched) = std::sync::mpsc::channel();
        exit_after(Duration::from_millis(20), move || {
            if let Err(error) = fired.send(()) {
                eprintln!("the watchdog fired but the test left: {error}");
            }
        })?;
        assert_eq!(
            watched.recv_timeout(Duration::from_secs(5)),
            Ok(()),
            "the watchdog exits after the grace"
        );
        Ok(())
    }

    /// Absolute paths are read from disk — an icon the theme resolved — a
    /// missing one is no asset rather than an error, and relative paths keep
    /// delegating to the bundled Lucide catalog: its icons still arrive and
    /// its own missing-asset error for unknown names is kept.
    #[test]
    fn theme_assets_read_absolute_paths_and_delegate_the_rest() -> TestResult {
        let scratch =
            std::env::temp_dir().join(format!("fileflux-theme-assets-test-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&scratch));
        std::fs::create_dir_all(&scratch)?;
        let icon = scratch.join("application-x-blender.svg");
        std::fs::write(&icon, b"<svg/>")?;

        let loaded = ThemeAssets.load(&icon.to_string_lossy())?;
        assert_eq!(loaded, Some(Cow::Borrowed(b"<svg/>".as_slice())));
        assert_eq!(
            ThemeAssets.load(&scratch.join("missing.svg").to_string_lossy())?,
            None,
            "an unreadable absolute path is no asset, not an error"
        );

        let bundled = gpui_kit_assets::IconName::File.path();
        assert!(
            ThemeAssets.load(&bundled)?.is_some(),
            "the bundled Lucide catalog still serves its icons"
        );
        assert!(
            ThemeAssets.load("icons/no-such-icon.svg").is_err(),
            "the catalog's own error for unknown names is kept"
        );

        drop(std::fs::remove_dir_all(&scratch));
        Ok(())
    }
}
