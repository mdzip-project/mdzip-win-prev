//! The shell preview-handler COM plumbing shared by the .mdz and .md handlers
//! (`PreviewHandlerBase.cs`, `PreviewHandlers.cs`): `IPreviewHandler`,
//! `IInitializeWithFile`, `IOleWindow`, `IObjectWithSite` and
//! `IPreviewHandlerVisuals`, and their class factory.
//!
//! The handler is an InprocServer32 loaded into prevhost.exe (AppID
//! `DllSurrogate`). Its panel lives on the UI thread and is parented into the
//! window the host gives it. Registration never happens here: install scripts
//! or an installer do it, so the handler makes no machine changes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, COLORREF, E_FAIL, E_POINTER, HWND, RECT, S_FALSE};
use windows::Win32::Graphics::Gdi::LOGFONTW;
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::System::Ole::{IObjectWithSite, IObjectWithSite_Impl, IOleWindow, IOleWindow_Impl};
use windows::Win32::UI::Shell::PropertiesSystem::{IInitializeWithFile, IInitializeWithFile_Impl};
use windows::Win32::UI::Shell::{
    IPreviewHandler, IPreviewHandler_Impl, IPreviewHandlerVisuals, IPreviewHandlerVisuals_Impl,
};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, MSG};
use windows::core::{BOOL, GUID, IUnknown, Interface, PCWSTR, Ref, implement};

use crate::content::{PreviewContent, PreviewError};
use crate::log::log;
use crate::panel::{self, Panel};
use crate::ui_thread;

/// Which file type a handler previews. Do not change the CLSIDs: installers
/// and existing machines depend on them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// .mdz (MarkdownZip): the archive's entry point, its images from the archive in memory.
    Mdz,
    /// Plain Markdown (.md, .markdown, .mdown, .mkdn, .mkd, .mdwn, .mdtxt,
    /// .mdtext), images relative to its folder. A CLSID of its own, so .md
    /// never picks up .mdz behaviour.
    Markdown,
}

pub const MDZ_CLSID: GUID = GUID::from_u128(0xCA7A244F_7A83_4B5E_9D7A_9F13EF5E8B3A);
pub const MARKDOWN_CLSID: GUID = GUID::from_u128(0x5B4B0C7E_2B53_4E43_9C3E_3F7C1A6D2E91);

impl Kind {
    pub fn from_clsid(clsid: &GUID) -> Option<Kind> {
        match *clsid {
            MDZ_CLSID => Some(Kind::Mdz),
            MARKDOWN_CLSID => Some(Kind::Markdown),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Mdz => "MdzPreviewHandler",
            Kind::Markdown => "MarkdownPreviewHandler",
        }
    }

    /// Renders the file. Runs on the COM thread.
    fn content(self, path: &PathBuf) -> Result<PreviewContent, PreviewError> {
        match self {
            Kind::Mdz => PreviewContent::for_mdz(path),
            Kind::Markdown => PreviewContent::for_markdown_file(path),
        }
    }
}

/// An HWND that can be sent to the UI thread.
#[derive(Clone, Copy, Default)]
struct Hwnd(isize);

impl Hwnd {
    fn of(hwnd: HWND) -> Self {
        Hwnd(hwnd.0 as isize)
    }
    fn get(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }
}

/// One preview's panel, which the UI thread creates later: DoPreview queues
/// its creation and returns. The panel is created inside the host's window,
/// and creating a window inside another process's window waits for that
/// process to answer; the host is itself waiting for DoPreview, so waiting
/// here could hang the preview for good. Everything done to the panel later is
/// queued on the same thread, so it runs after the panel exists.
struct Slot {
    id: u64,
    closed: AtomicBool,
    handle: AtomicIsize,
}

thread_local! {
    /// The UI thread's panels, by slot.
    static PANELS: RefCell<HashMap<u64, Rc<Panel>>> = RefCell::new(HashMap::new());
}

impl Slot {
    /// The panel, when it exists and is still in use. UI thread only.
    fn live(&self) -> Option<Rc<Panel>> {
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        PANELS.with(|p| p.borrow().get(&self.id).cloned()).filter(|p| !p.is_closed())
    }

    fn handle(&self) -> HWND {
        Hwnd(self.handle.load(Ordering::Acquire)).get()
    }
}

#[derive(Default)]
struct State {
    file_path: Option<String>,
    parent: Hwnd,
    rect: RECT,
    slot: Option<Arc<Slot>>,
    site: Option<IUnknown>,
}

#[implement(IPreviewHandler, IInitializeWithFile, IOleWindow, IObjectWithSite, IPreviewHandlerVisuals)]
pub struct PreviewHandler {
    kind: Kind,
    state: RefCell<State>,
}

impl PreviewHandler {
    pub fn new(kind: Kind) -> Self {
        log!("{} constructed", kind.name());
        PreviewHandler { kind, state: RefCell::new(State::default()) }
    }

    /// Queues the panel's creation, if it isn't already, without waiting for it.
    fn ensure_panel_created(&self) -> Arc<Slot> {
        if let Some(slot) = self.state.borrow().slot.clone() {
            return slot;
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let slot = Arc::new(Slot { id: NEXT.fetch_add(1, Ordering::Relaxed), closed: AtomicBool::new(false), handle: AtomicIsize::new(0) });
        let parent = {
            let mut state = self.state.borrow_mut();
            state.slot = Some(slot.clone());
            state.parent
        };
        log!("Creating panel in hwnd={}", parent.0);
        let job_slot = slot.clone();
        ui_thread::post(move || {
            let slot = job_slot;
            if slot.closed.load(Ordering::Acquire) {
                return;
            }
            let started = Instant::now();
            // The panel's windows (and the WebView2 ones created inside it
            // later) take the DPI awareness of the window they will live in.
            ui_thread::match_dpi_awareness(parent.get());
            let panel = match Panel::create(parent.get()) {
                Ok(panel) => panel,
                Err(e) => {
                    // Explorer would never know; without this a blank pane leaves no trace.
                    log!("Panel creation failed: {e}");
                    return;
                }
            };
            slot.handle.store(Hwnd::of(panel.hwnd()).0, Ordering::Release);
            PANELS.with(|p| p.borrow_mut().insert(slot.id, panel.clone()));
            log!("PreviewPanel handle={} ({} ms)", Hwnd::of(panel.hwnd()).0, started.elapsed().as_millis());
            if slot.closed.load(Ordering::Acquire) {
                return; // unloaded meanwhile: the queued dispose takes it
            }
            if !parent.get().is_invalid() {
                panel.attach(parent.get());
            }
        });
        // Sized with the latest rectangle, after the panel is created.
        self.update_panel_bounds();
        slot
    }

    fn update_panel_bounds(&self) {
        let (slot, rect, parent) = {
            let state = self.state.borrow();
            let Some(slot) = state.slot.clone() else { return };
            (slot, state.rect, state.parent)
        };
        ui_thread::post(move || {
            let Some(panel) = slot.live() else { return };
            let mut rect = rect;
            let parent = parent.get();
            if (rect.right - rect.left <= 0 || rect.bottom - rect.top <= 0) && !parent.is_invalid() {
                ui_thread::in_dpi_context_of(parent, || {
                    let mut parent_rect = RECT::default();
                    if unsafe { GetClientRect(parent, &mut parent_rect) }.is_ok() {
                        rect = parent_rect;
                    }
                });
            }
            // Raw pixels, as the host gave them, set in the panel's own DPI context.
            panel::set_bounds(panel.hwnd(), rect);
        });
    }

    fn dispose_panel(&self) {
        let Some(slot) = self.state.borrow_mut().slot.take() else { return };
        slot.closed.store(true, Ordering::Release);

        // Waits briefly so the old page is gone before the next file's
        // appears, without blocking Explorer if the UI thread is busy.
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let signal = gate.clone();
        ui_thread::post(move || {
            if let Some(panel) = PANELS.with(|p| p.borrow_mut().remove(&slot.id)) {
                panel.dispose();
            }
            let (done, cv) = &*signal;
            if let Ok(mut done) = done.lock() {
                *done = true;
            }
            cv.notify_all();
        });
        let (done, cv) = &*gate;
        if let Ok(guard) = done.lock() {
            if let Ok((_, timeout)) = cv.wait_timeout_while(guard, Duration::from_secs(2), |done| !*done) {
                if timeout.timed_out() {
                    log!("Panel dispose still running after 2s");
                }
            }
        }
    }
}

fn format_rect(r: &RECT) -> String {
    format!("{},{},{},{}", r.left, r.top, r.right, r.bottom)
}

impl IInitializeWithFile_Impl for PreviewHandler_Impl {
    fn Initialize(&self, pszfilepath: &PCWSTR, grfmode: u32) -> windows::core::Result<()> {
        let path = unsafe { pszfilepath.to_string() }.unwrap_or_default();
        log!("Initialize file='{path}' mode={grfmode}");
        self.state.borrow_mut().file_path = Some(path);
        Ok(())
    }
}

impl IPreviewHandler_Impl for PreviewHandler_Impl {
    fn SetWindow(&self, hwnd: HWND, prc: *const RECT) -> windows::core::Result<()> {
        let rect = if prc.is_null() { RECT::default() } else { unsafe { *prc } };
        log!("SetWindow hwnd={} rect={}", hwnd.0 as isize, format_rect(&rect));
        let slot = {
            let mut state = self.state.borrow_mut();
            state.parent = Hwnd::of(hwnd);
            state.rect = rect;
            state.slot.clone()
        };
        if let Some(slot) = slot {
            if !hwnd.is_invalid() {
                let parent = Hwnd::of(hwnd);
                ui_thread::post(move || {
                    if let Some(panel) = slot.live() {
                        panel.attach(parent.get());
                    }
                });
            }
        }
        self.update_panel_bounds();
        Ok(())
    }

    fn SetRect(&self, prc: *const RECT) -> windows::core::Result<()> {
        if prc.is_null() {
            return Err(E_POINTER.into());
        }
        self.state.borrow_mut().rect = unsafe { *prc };
        self.update_panel_bounds();
        Ok(())
    }

    fn DoPreview(&self) -> windows::core::Result<()> {
        let path = self.state.borrow().file_path.clone();
        log!("DoPreview file='{}'", path.as_deref().unwrap_or("<null>"));
        let Some(path) = path.filter(|p| !p.is_empty()) else { return Ok(()) };

        let slot = self.ensure_panel_created();
        let result = self.kind.content(&PathBuf::from(&path));
        if let Err(PreviewError::Failed(e)) = &result {
            log!("Render failed: {e}");
        }
        ui_thread::post(move || {
            let Some(panel) = slot.live() else { return };
            match result {
                Ok(content) => panel.show(content),
                Err(PreviewError::UnsupportedMode(detail)) => panel.show_message("Unsupported archive mode", &detail),
                Err(PreviewError::Failed(e)) => {
                    panel.show_message("Preview unavailable", &format!("The file could not be previewed: {e}"))
                }
            }
        });
        Ok(())
    }

    fn Unload(&self) -> windows::core::Result<()> {
        log!("Unload");
        self.dispose_panel();
        self.state.borrow_mut().file_path = None;
        Ok(())
    }

    fn SetFocus(&self) -> windows::core::Result<()> {
        if let Some(slot) = self.state.borrow().slot.clone() {
            ui_thread::post(move || {
                if let Some(panel) = slot.live() {
                    panel.focus();
                }
            });
        }
        Ok(())
    }

    fn QueryFocus(&self) -> windows::core::Result<HWND> {
        Ok(self.state.borrow().slot.as_ref().map(|s| s.handle()).unwrap_or_default())
    }

    fn TranslateAccelerator(&self, _pmsg: *const MSG) -> windows::core::Result<()> {
        // S_FALSE: not handled; let the host have it.
        Err(S_FALSE.into())
    }
}

impl IOleWindow_Impl for PreviewHandler_Impl {
    fn GetWindow(&self) -> windows::core::Result<HWND> {
        Ok(self.state.borrow().slot.as_ref().map(|s| s.handle()).unwrap_or_default())
    }

    fn ContextSensitiveHelp(&self, _fentermode: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

impl IObjectWithSite_Impl for PreviewHandler_Impl {
    fn SetSite(&self, punksite: Ref<IUnknown>) -> windows::core::Result<()> {
        self.state.borrow_mut().site = punksite.cloned();
        Ok(())
    }

    fn GetSite(&self, riid: *const GUID, ppvsite: *mut *mut c_void) -> windows::core::Result<()> {
        if ppvsite.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppvsite = std::ptr::null_mut() };
        let site = self.state.borrow().site.clone();
        match site {
            None => Err(E_FAIL.into()),
            Some(site) => unsafe { site.query(riid, ppvsite) }.ok(),
        }
    }
}

// The page follows the system theme itself (prefers-color-scheme), so the
// host's colours and font aren't needed.
impl IPreviewHandlerVisuals_Impl for PreviewHandler_Impl {
    fn SetBackgroundColor(&self, _color: COLORREF) -> windows::core::Result<()> {
        Ok(())
    }

    fn SetFont(&self, _plf: *const LOGFONTW) -> windows::core::Result<()> {
        Ok(())
    }

    fn SetTextColor(&self, _color: COLORREF) -> windows::core::Result<()> {
        Ok(())
    }
}

#[implement(IClassFactory)]
pub struct Factory(pub Kind);

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, punkouter: Ref<IUnknown>, riid: *const GUID, ppvobject: *mut *mut c_void) -> windows::core::Result<()> {
        if ppvobject.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppvobject = std::ptr::null_mut() };
        if punkouter.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let handler: IUnknown = PreviewHandler::new(self.0).into();
        unsafe { handler.query(riid, ppvobject) }.ok()
    }

    fn LockServer(&self, _flock: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

// Keep the interfaces referenced, so a rename upstream fails the build here.
#[allow(dead_code)]
const _INTERFACES: [GUID; 5] =
    [IPreviewHandler::IID, IInitializeWithFile::IID, IOleWindow::IID, IObjectWithSite::IID, IPreviewHandlerVisuals::IID];
