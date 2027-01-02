//! The preview surface (`PreviewPanel.cs`): a window that hosts a WebView2
//! controller showing one [`PreviewContent`], answering every request itself
//! from memory, with navigation, downloads and the network shut off. Falls
//! back to a plain text message when the WebView2 runtime is missing or fails.
//! UI thread only.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use url::Url;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    ContextMenuRequestedEventHandler, CreateCoreWebView2ControllerCompletedHandler, DownloadStartingEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, PermissionRequestedEventHandler,
    ProcessFailedEventHandler, WebResourceRequestedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DT_LEFT,
    DT_NOPREFIX, DT_TOP, DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, FF_DONTCARE, FW_NORMAL, FillRect, HDC, HFONT,
    InvalidateRect, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{SHCreateMemStream, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_STYLE, GetClientRect,
    GetWindowLongPtrW, IDC_ARROW, LoadCursorW, RegisterClassW, SW_SHOW, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER,
    SetParent, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_DPICHANGED_AFTERPARENT,
    WM_ERASEBKGND, WM_MOVE, WM_NCDESTROY, WM_PAINT, WM_SETFOCUS, WM_SIZE, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN,
    WS_EX_NOPARENTNOTIFY, WS_POPUP, WS_VISIBLE,
};
use windows::core::{BOOL, HSTRING, Interface, PWSTR, w};

use crate::content::PreviewContent;
use crate::log::log;
use crate::navigation::{self, Decision};
use crate::{module_instance, studio, ui_thread, webview_host};

/// The context menu entries kept; everything else (reload, inspect, save as...) goes.
const MENU_ITEMS_KEPT: [&str; 4] = ["copy", "selectAll", "copyImage", "copyLinkLocation"];

const CLASS_NAME: windows::core::PCWSTR = w!("MDZipPreviewPanel");

thread_local! {
    /// Each panel by its window, for the window procedure.
    static PANELS: RefCell<HashMap<isize, Rc<Panel>>> = RefCell::new(HashMap::new());
}

pub struct Panel {
    hwnd: HWND,
    background: COLORREF,
    foreground: COLORREF,
    background_rgb: (u8, u8, u8),
    controller: RefCell<Option<ICoreWebView2Controller>>,
    fallback: RefCell<Option<String>>,
    content: RefCell<Option<Rc<PreviewContent>>>,
    font: Cell<(HFONT, u32)>,
    initializing: Cell<bool>,
    ready: Cell<bool>,
    closed: Cell<bool>,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

impl Panel {
    /// Creates the window straight inside the host's (`parent`), when known:
    /// a window made elsewhere and moved into a host window at another DPI
    /// could be rescaled. Call after [`ui_thread::match_dpi_awareness`].
    pub fn create(parent: HWND) -> windows::core::Result<Rc<Panel>> {
        let instance = module_instance();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        unsafe { RegisterClassW(&wc) }; // fails harmlessly once registered

        let style = if parent.is_invalid() { WS_POPUP } else { WS_CHILD | WS_VISIBLE };
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOPARENTNOTIFY,
                CLASS_NAME,
                w!(""),
                style | WS_CLIPCHILDREN,
                0,
                0,
                0,
                0,
                (!parent.is_invalid()).then_some(parent),
                None,
                Some(instance),
                None,
            )
        }?;

        let dark = webview_host::system_uses_dark_theme();
        let (bg, fg) = if dark { ((0x1e, 0x1e, 0x1e), (0xd4, 0xd4, 0xd4)) } else { ((0xff, 0xff, 0xff), (0x1a, 0x1a, 0x1a)) };
        let panel = Rc::new(Panel {
            hwnd,
            background: rgb(bg.0, bg.1, bg.2),
            foreground: rgb(fg.0, fg.1, fg.2),
            background_rgb: bg,
            controller: RefCell::new(None),
            fallback: RefCell::new(None),
            content: RefCell::new(None),
            font: Cell::new((HFONT::default(), 0)),
            initializing: Cell::new(false),
            ready: Cell::new(false),
            closed: Cell::new(false),
        });
        PANELS.with(|p| p.borrow_mut().insert(hwnd.0 as isize, panel.clone()));
        Ok(panel)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_closed(&self) -> bool {
        self.closed.get()
    }

    /// Puts the panel in the host's window, and shows it.
    pub fn attach(&self, parent: HWND) {
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE) as u32;
            if style & WS_POPUP.0 != 0 {
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, ((style & !WS_POPUP.0) | WS_CHILD.0) as isize);
            }
        }
        set_parent(self.hwnd, parent);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
        }
    }

    /// Shows `content`, which the panel then owns.
    pub fn show(self: &Rc<Self>, content: PreviewContent) {
        if self.closed.get() {
            return;
        }
        *self.content.borrow_mut() = Some(Rc::new(content));
        if self.ready.get() {
            self.navigate();
        } else if self.fallback.borrow().is_none() && !self.initializing.get() {
            self.start_webview();
        }
    }

    /// Shows a message: in the page when WebView2 works, else as plain text.
    pub fn show_message(self: &Rc<Self>, heading: &str, detail: &str) {
        if self.fallback.borrow().is_some() {
            self.show_fallback(&format!("{heading}\r\n\r\n{detail}"));
        } else {
            self.show(PreviewContent::for_message(heading, detail));
        }
    }

    pub fn focus(&self) {
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(self.hwnd));
        }
    }

    fn start_webview(self: &Rc<Self>) {
        self.initializing.set(true);
        if webview_host::runtime_version().is_none() {
            log!("WebView2 runtime not found");
            self.initializing.set(false);
            self.show_fallback(
                "Preview unavailable\r\n\r\nFile Explorer previews of Markdown and MDZip files need the Microsoft Edge WebView2 Runtime, \
                 which isn't installed on this PC. It comes with Windows 11; on Windows 10 you can get it \
                 from Microsoft at https://developer.microsoft.com/microsoft-edge/webview2/.",
            );
            return;
        }
        let weak = Rc::downgrade(self);
        webview_host::get_environment(
            ui_thread::dpi_awareness_of(self.hwnd),
            Box::new(move |env| {
                let Some(panel) = weak.upgrade() else { return };
                match env {
                    Ok(env) if !panel.closed.get() => panel.create_controller(env),
                    Ok(_) => panel.initializing.set(false),
                    Err(e) => panel.fail(&e),
                }
            }),
        );
    }

    fn create_controller(self: &Rc<Self>, env: ICoreWebView2Environment) {
        let weak = Rc::downgrade(self);
        let env_for_requests = env.clone();
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, controller| {
            let Some(panel) = weak.upgrade() else {
                if let Some(c) = controller {
                    let _ = unsafe { c.Close() };
                }
                return Ok(());
            };
            match (result, controller) {
                (Ok(()), Some(controller)) => {
                    if panel.closed.get() {
                        let _ = unsafe { controller.Close() };
                        panel.initializing.set(false);
                        return Ok(());
                    }
                    if let Err(e) = panel.set_up(controller, &env_for_requests) {
                        panel.fail(&e);
                    }
                }
                (Err(e), _) if panel.closed.get() => {
                    log!("WebView2 initialization ended by unload: {e}");
                    panel.initializing.set(false);
                }
                (Err(e), _) => panel.fail(&e),
                (Ok(()), None) => panel.fail(&windows::core::Error::new(windows::Win32::Foundation::E_FAIL, "No controller.")),
            }
            Ok(())
        }));
        // In the panel's DPI context: the controller takes the thread's.
        let created = ui_thread::in_dpi_context_of(self.hwnd, || unsafe { env.CreateCoreWebView2Controller(self.hwnd, &handler) });
        if let Err(e) = created {
            self.fail(&e);
        }
    }

    fn set_up(self: &Rc<Self>, controller: ICoreWebView2Controller, env: &ICoreWebView2Environment) -> windows::core::Result<()> {
        *self.controller.borrow_mut() = Some(controller.clone());
        unsafe {
            if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
                let (r, g, b) = self.background_rgb;
                c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: r, G: g, B: b })?;
            }
            // Render at the panel's own DPI, not whatever the thread's context says.
            if let Ok(c3) = controller.cast::<ICoreWebView2Controller3>() {
                c3.SetShouldDetectMonitorScaleChanges(false)?;
                c3.SetRasterizationScale(self.rasterization_scale())?;
            }
        }
        self.update_bounds();
        unsafe { controller.SetIsVisible(true)? };
        let core = unsafe { controller.CoreWebView2()? };
        self.configure(&core, env)?;
        self.ready.set(true);
        self.initializing.set(false);
        log!("WebView2 controller ready");
        self.navigate();
        Ok(())
    }

    fn fail(self: &Rc<Self>, e: &windows::core::Error) {
        self.initializing.set(false);
        if self.closed.get() {
            log!("WebView2 initialization ended by unload: {e}");
            return;
        }
        log!("WebView2 initialization failed: {e}");
        self.close_controller();
        self.show_fallback(&format!(
            "Preview unavailable\r\n\r\nThe Microsoft Edge WebView2 Runtime could not start: {}",
            e.message()
        ));
    }

    fn configure(self: &Rc<Self>, core: &ICoreWebView2, env: &ICoreWebView2Environment) -> windows::core::Result<()> {
        unsafe {
            let settings = core.Settings()?;
            // Only the preview's own scripts run: the page's CSP allows no
            // others and the view sanitizes what it renders.
            settings.SetIsScriptEnabled(true)?;
            settings.SetAreDefaultScriptDialogsEnabled(false)?;
            settings.SetIsWebMessageEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetAreDevToolsEnabled(false)?;
            settings.SetIsStatusBarEnabled(false)?;
            settings.SetIsBuiltInErrorPageEnabled(false)?;
            if let Ok(s) = settings.cast::<ICoreWebView2Settings4>() {
                s.SetIsPasswordAutosaveEnabled(false)?;
                s.SetIsGeneralAutofillEnabled(false)?;
            }
            if let Ok(s) = settings.cast::<ICoreWebView2Settings6>() {
                s.SetIsSwipeNavigationEnabled(false)?;
            }
            if let Ok(s) = settings.cast::<ICoreWebView2Settings3>() {
                s.SetAreBrowserAcceleratorKeysEnabled(false)?;
            }
            if let Ok(s) = settings.cast::<ICoreWebView2Settings8>() {
                s.SetIsReputationCheckingRequired(false)?;
            }

            let mut token = 0i64;

            // Every request, whatever its origin, is answered here: the page
            // and its assets from memory, anything else refused.
            core.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
            let weak = Rc::downgrade(self);
            let env = env.clone();
            core.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut uri = PWSTR::null();
                    args.Request()?.Uri(&mut uri)?;
                    let uri = take_pwstr(uri);
                    let content = weak.upgrade().and_then(|p| p.content.borrow().clone());
                    let not_found = crate::content::Response::not_found();
                    let response = match &content {
                        Some(content) => content.handle_str(&uri),
                        None => not_found,
                    };
                    if response.status == 403 {
                        log!("Blocked a request for something other than the file and its contents");
                    }
                    let stream = SHCreateMemStream(Some(&response.body));
                    let reply = env.CreateWebResourceResponse(
                        stream.as_ref(),
                        response.status as i32,
                        &HSTRING::from(response.reason),
                        &HSTRING::from(response.header_block()),
                    )?;
                    args.SetResponse(&reply)?;
                    Ok(())
                })),
                &mut token,
            )?;

            let weak = Rc::downgrade(self);
            core.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut uri = PWSTR::null();
                    args.Uri(&mut uri)?;
                    let url = Url::parse(&take_pwstr(uri)).ok();
                    let mut user = BOOL(0);
                    args.IsUserInitiated(&mut user)?;
                    let is_document = match (&url, weak.upgrade()) {
                        (Some(url), Some(panel)) => panel.content.borrow().as_ref().is_some_and(|c| c.is_document(url)),
                        _ => false,
                    };
                    let decision = navigation::decide(url.as_ref(), is_document, user.as_bool());
                    if decision != Decision::Allow {
                        args.SetCancel(true)?;
                        if decision == Decision::OpenExternally {
                            if let Some(url) = &url {
                                open_externally(url);
                            }
                        }
                        if matches!(decision, Decision::OpenInStudio | Decision::SaveWebImagesInStudio) {
                            if let Some(panel) = weak.upgrade() {
                                if let Some(file) = panel.content.borrow().as_ref().and_then(|c| c.source_path()) {
                                    studio::open(file, decision == Decision::SaveWebImagesInStudio);
                                }
                            }
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;

            core.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetHandled(true)?;
                    let mut uri = PWSTR::null();
                    args.Uri(&mut uri)?;
                    let url = Url::parse(&take_pwstr(uri)).ok();
                    let mut user = BOOL(0);
                    args.IsUserInitiated(&mut user)?;
                    if navigation::decide(url.as_ref(), false, user.as_bool()) == Decision::OpenExternally {
                        if let Some(url) = &url {
                            open_externally(url);
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;

            if let Ok(core4) = core.cast::<ICoreWebView2_4>() {
                core4.add_DownloadStarting(
                    &DownloadStartingEventHandler::create(Box::new(|_, args| {
                        if let Some(args) = args {
                            args.SetCancel(true)?;
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            }

            core.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;

            if let Ok(core11) = core.cast::<ICoreWebView2_11>() {
                core11.add_ContextMenuRequested(
                    &ContextMenuRequestedEventHandler::create(Box::new(|_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let items = args.MenuItems()?;
                        let mut count = 0u32;
                        items.Count(&mut count)?;
                        for i in (0..count).rev() {
                            let mut name = PWSTR::null();
                            items.GetValueAtIndex(i)?.Name(&mut name)?;
                            let name = take_pwstr(name);
                            if !MENU_ITEMS_KEPT.contains(&name.as_str()) {
                                items.RemoveValueAtIndex(i)?;
                            }
                        }
                        items.Count(&mut count)?;
                        if count == 0 {
                            args.SetHandled(true)?;
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            }

            let weak = Rc::downgrade(self);
            core.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    args.ProcessFailedKind(&mut kind)?;
                    let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
                    if let Ok(args2) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                        let _ = args2.Reason(&mut reason);
                    }
                    log!("WebView2 process failed kind={} reason={}", kind.0, reason.0);
                    let Some(panel) = weak.upgrade() else { return Ok(()) };
                    if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                        webview_host::reset();
                        panel.ready.set(false);
                        panel.show_fallback(
                            "Preview unavailable\r\n\r\nThe preview stopped unexpectedly. Select the file again to retry.",
                        );
                    } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED && panel.ready.get() {
                        panel.navigate();
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        Ok(())
    }

    fn core(&self) -> Option<ICoreWebView2> {
        let controller = self.controller.borrow().clone()?;
        unsafe { controller.CoreWebView2() }.ok()
    }

    fn navigate(&self) {
        let url = self.content.borrow().as_ref().map(|c| HSTRING::from(c.document_url()));
        if let (Some(core), Some(url)) = (self.core(), url) {
            if let Err(e) = unsafe { core.Navigate(&url) } {
                log!("Navigate failed: {e}");
            }
        }
    }

    fn close_controller(&self) {
        let controller = self.controller.borrow_mut().take();
        if let Some(controller) = controller {
            if let Err(e) = unsafe { controller.Close() } {
                log!("Closing the WebView2 controller failed: {e}");
            }
        }
    }

    /// Sizes the WebView2 to this window, in raw pixels; repaints the fallback text.
    fn update_bounds(&self) {
        let client = ui_thread::in_dpi_context_of(self.hwnd, || {
            let mut rect = RECT::default();
            unsafe { GetClientRect(self.hwnd, &mut rect) }.ok().map(|_| rect)
        });
        let Some(client) = client else { return };
        let controller = self.controller.borrow().clone();
        if let Some(controller) = controller {
            let bounds = RECT { left: 0, top: 0, right: client.right.max(0), bottom: client.bottom.max(0) };
            let _ = ui_thread::in_dpi_context_of(self.hwnd, || unsafe { controller.SetBounds(bounds) });
        }
        if self.fallback.borrow().is_some() {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    /// The panel's DPI as a WebView2 rasterization scale.
    fn rasterization_scale(&self) -> f64 {
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 }
    }

    fn show_fallback(&self, text: &str) {
        if self.closed.get() {
            return;
        }
        self.close_controller();
        *self.fallback.borrow_mut() = Some(text.to_owned());
        self.update_bounds();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    /// The fallback text's font: Segoe UI 10pt at the window's DPI.
    fn font(&self) -> HFONT {
        let dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96);
        let (font, for_dpi) = self.font.get();
        if !font.is_invalid() && for_dpi == dpi {
            return font;
        }
        if !font.is_invalid() {
            unsafe {
                let _ = DeleteObject(font.into());
            }
        }
        let height = -((10 * dpi as i32 + 36) / 72);
        let font = unsafe {
            CreateFontW(
                height,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                FF_DONTCARE.0 as u32,
                w!("Segoe UI"),
            )
        };
        self.font.set((font, dpi));
        font
    }

    fn paint(&self) {
        let mut ps = PAINTSTRUCT::default();
        let hdc: HDC = unsafe { BeginPaint(self.hwnd, &mut ps) };
        self.fill_background(hdc);
        if let Some(text) = self.fallback.borrow().as_ref() {
            let mut rect = RECT::default();
            unsafe {
                let _ = GetClientRect(self.hwnd, &mut rect);
            }
            let pad = (24 * unsafe { GetDpiForWindow(self.hwnd) }.max(96) / 96) as i32;
            rect.left += pad;
            rect.top += pad;
            rect.right -= pad;
            rect.bottom -= pad;
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            unsafe {
                let old = SelectObject(hdc, self.font().into());
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, self.foreground);
                DrawTextW(hdc, &mut wide, &mut rect, DT_LEFT | DT_TOP | DT_WORDBREAK | DT_NOPREFIX);
                SelectObject(hdc, old);
            }
        }
        unsafe {
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    fn fill_background(&self, hdc: HDC) {
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
            let brush = CreateSolidBrush(self.background);
            FillRect(hdc, &rect, brush);
            let _ = DeleteObject(brush.into());
        }
    }

    /// Closes the WebView2 and destroys the window.
    pub fn dispose(&self) {
        self.closed.set(true);
        self.close_controller();
        self.content.borrow_mut().take();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
        let (font, _) = self.font.replace((HFONT::default(), 0));
        if !font.is_invalid() {
            unsafe {
                let _ = DeleteObject(font.into());
            }
        }
    }

    fn on_message(self: &Rc<Self>, msg: u32, wparam: WPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => self.update_bounds(),
            WM_DPICHANGED_AFTERPARENT => {
                let controller = self.controller.borrow().clone();
                if let Some(c3) = controller.and_then(|c| c.cast::<ICoreWebView2Controller3>().ok()) {
                    let _ = unsafe { c3.SetRasterizationScale(self.rasterization_scale()) };
                }
                self.update_bounds();
            }
            WM_MOVE => {
                let controller = self.controller.borrow().clone();
                if let Some(c) = controller {
                    let _ = unsafe { c.NotifyParentWindowPositionChanged() };
                }
            }
            WM_SETFOCUS => {
                let controller = self.controller.borrow().clone();
                if let Some(c) = controller {
                    let _ = unsafe { c.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
                }
            }
            WM_ERASEBKGND => {
                self.fill_background(HDC(wparam.0 as _));
                return Some(LRESULT(1));
            }
            WM_PAINT => {
                self.paint();
                return Some(LRESULT(0));
            }
            _ => {}
        }
        None
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCDESTROY {
        PANELS.with(|p| p.borrow_mut().remove(&(hwnd.0 as isize)));
    } else if let Some(panel) = PANELS.with(|p| p.borrow().get(&(hwnd.0 as isize)).cloned()) {
        if let Some(result) = panel.on_message(msg, wparam) {
            return result;
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Parents a window, logging a failure (for example a DPI awareness mismatch).
pub fn set_parent(child: HWND, parent: HWND) {
    if let Err(e) = unsafe { SetParent(child, Some(parent)) } {
        if e.code().is_err() {
            log!("SetParent failed: {e}");
        }
    }
}

/// Moves and sizes a window in raw pixels, in its own DPI context.
pub fn set_bounds(hwnd: HWND, rect: RECT) {
    ui_thread::in_dpi_context_of(hwnd, || unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            rect.left,
            rect.top,
            (rect.right - rect.left).max(0),
            (rect.bottom - rect.top).max(0),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    });
}

fn open_externally(url: &Url) {
    let result = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url.as_str()), None, None, SW_SHOWNORMAL) };
    if result.0 as isize <= 32 {
        log!("Opening link failed: {}", result.0 as isize);
    }
}
