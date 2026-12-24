# Preview Handler Lessons Learned

This note captures the architecture that is currently working and the failure
patterns to avoid in future iterations. Windows Explorer preview handlers are
sensitive to COM registration, process hosting, HWND parenting, apartment state,
and UI message loops; changing several of those at once makes failures hard to
diagnose.

## Known Working Architecture

The current `mdz.WinPrev` implementation works with this shape:

- .NET COM hosting generates `mdz.WinPrev.comhost.dll`.
- The handler is registered as an `InprocServer32` COM server.
- The handler uses an `AppID` with `DllSurrogate = Prevhost.exe`, so Explorer
  loads it through the preview-host surrogate instead of directly in Explorer.
- The COM class implements the core preview handler interfaces directly:
  `IPreviewHandler`, `IInitializeWithFile`, `IOleWindow`, `IObjectWithSite`, and
  `IPreviewHandlerVisuals`.
- The preview UI lives on a dedicated STA WinForms thread with its own
  `Application.Run` message loop. Since the WebView2 migration (#2) it is one
  thread per prevhost.exe (`PreviewUiThread`), not one per preview, so the
  WebView2 environment and browser process are created once and each preview
  only creates a controller.
- The preview HWND is parented into the Explorer-provided preview window.
- Rendered Markdown is displayed with WebView2, initialized after the panel's
  handle exists, on the UI thread (`PreviewPanel`).
- Assets are served from memory through `WebResourceRequested` on a virtual
  origin; nothing is extracted to disk (`PreviewContent`).

The migration changed only the preview surface and asset loading; COM
registration, the surrogate and the interfaces stayed as they were.

## Avoid Repeating

Do not switch the handler wholesale to a `LocalServer32` out-of-process COM EXE
unless there is a specific reason and a dedicated test plan. Earlier attempts
used that model and introduced extra failure modes around class factory
registration, COM lifetime, and cross-process HWND parenting.

Do not mix registration models. A project should not have source code or scripts
that register `LocalServer32` while an installer registers `InprocServer32` for
the same CLSID. That makes activation behavior ambiguous and can leave Explorer
loading a different binary path than expected.

Do not initialize WebView2 before a real WinForms handle and STA message pump are
established. Earlier attempts initialized WebView2 from the control constructor;
that can push async continuations onto the wrong context and has been associated
with DPI/thread-context failures.

Do not call cross-process `SetParent` synchronously from a `LocalServer32`
preview handler. In that model, Explorer may be blocked waiting for the COM call
to return while the preview server sends window messages back to Explorer's UI
thread, which can deadlock.

Do not change the COM CLSID casually. Once a handler is registered, stale CLSID
keys and preview-handler associations are easy to leave behind and hard to spot.

Do not debug Explorer preview failures without logging to a low-friction path
such as `%TEMP%`. Preview handler activation often fails silently from the user
interface.

## WebView2 Migration Guidance

PowerToys' Markdown previewer uses WebView2, and matching that direction is a
reasonable long-term goal. The safest migration path is to change only the
preview surface first:

- Keep the current `comhost.dll` / `InprocServer32` / `Prevhost.exe` registration
  model.
- Keep the dedicated STA WinForms UI thread.
- Keep the existing preview handler COM interfaces and file initialization path.
- Replace only `PreviewPanel`'s display implementation with a WebView2-backed
  control.
- Initialize WebView2 after the WinForms control handle exists and on the STA UI
  thread.
- Give WebView2 a stable user data folder under `%TEMP%` or another writable
  low-friction location.
- Disable unnecessary browser features for preview use, especially script,
  devtools, dialogs, host objects, password save, and autofill.
- Intercept or block external navigation. If opening links is desired, allow only
  explicit user-initiated `http` and `https` links and launch them externally.
- Keep a fallback text/error view so a missing or broken WebView2 runtime does
  not make the whole preview handler appear dead.

After a WebView2 panel works under the existing COM architecture, asset loading
can be revisited. The current temp-folder extraction is simple and reliable; a
custom virtual host or request-interception scheme should be treated as a
separate follow-up change.

## Learned in the WebView2 migration (December 2026)

- `NavigateToString` is limited to 2 MB; serving the page itself through
  `WebResourceRequested` has no limit and lets it carry a CSP header.
- Unloading during WebView2 initialization is normal when the user clicks
  through files: `EnsureCoreWebView2Async` then throws a `COMException`; check a
  "closed" flag after every await and treat that as expected.
- Each WebView2 controller leaves about one kernel handle behind after it is
  disposed (measured with `tools/PreviewHarness --stress`: ~1.15 handles per
  preview, memory flat, no stray browser processes). Reusing one controller
  across previews would avoid it if it ever matters.
- The WebView2 NuGet package references its WPF assembly unconditionally; the
  project removes it (WindowsBase version conflict, and dead weight).
- COM ignores an `AppID` (and so `DllSurrogate`) registered under HKCU, and an
  HKCU-only CLSID came back "class not registered" for out-of-process
  activation in testing. Per-user registration must point at Windows' own
  preview-host AppID `{6d2b5079-2f0b-48dd-ab7f-97cec514d30b}`, as PowerToys does,
  and that prevhost is shared with other handlers; a process can load only one
  .NET runtime. Machine-wide registration with our own AppID avoids both.
  In Explorer on Windows 11 (build 26300) even that per-user route never
  activated our handlers ("This file can't be previewed"); only machine-wide
  registration worked.
- One AppID per CLSID. `prevhost.exe {AppID}` serves only the class its AppID
  names: with `.md`'s class on `.mdz`'s AppID, activating `.md` hung until
  Explorer gave up ("This file can't be previewed"). Each class now has an
  AppID equal to its CLSID, so `.mdz` and `.md` previews run in separate
  prevhost processes (two .NET runtimes, two WebView2 browser processes).
- Explorer only uses handlers named in the `PreviewHandlers` approved list
  (HKLM, or HKCU for a per-user install).
- With PowerToys' Markdown preview turned on, Explorer kept sending `.md` and
  `.markdown` to it even when `.md\ShellEx` (and `AssocQueryString`) named our
  handler, in fresh Explorer processes. Turn PowerToys' Markdown preview off to
  test ours; Studio's installer should expect PowerToys users to keep theirs.
- DPI. prevhost.exe declares no DPI awareness and can't take one on once
  running, while Explorer's pane is per-monitor aware; with a 150% primary
  monitor the page filled 2/3 of the pane, or less. What fixed it, all needed:
  - each panel is created with its host window's DPI awareness, straight inside
    that window (`CreateParams.Parent`), not in WinForms' parking window, which
    sits at the system DPI and made WinForms rescale the panel when it moved;
  - sizes are set with `SetWindowPos` and read with `GetClientRect` inside the
    window's own DPI context (`PreviewUiThread.InDpiContextOf`): WinForms
    resets the thread's DPI context on every message it dispatches, and its
    `SetBounds` rescales in a DPI-unaware process;
  - WebView2 is hosted through `CoreWebView2Controller` (raw-pixel `Bounds`,
    `RasterizationScale` from `GetDpiForWindow`), not the WinForms control.
  Plain per-monitor awareness for the whole thread broke hosts that aren't
  per-monitor aware: Windows won't parent a window under one of a different
  awareness, and the preview stayed blank.
- WebView2 shares one browser process per user data folder across processes,
  and refuses a controller (0x8007139F) to a host whose DPI awareness differs
  from the ones already using it. The folder is split by DPI awareness.
- Explorer's shared preview host ("Microsoft Preview Creator",
  `prevhost.exe {914FEED8-...}`) and each Explorer process remember the handler
  they found for a file type; restart them after changing registrations.
- A prevhost.exe that already loaded a CLSID keeps serving that DLL until it
  exits, even after the registration points elsewhere: end it (or close the
  Explorer windows) after re-registering.
- comhost cannot load a self-contained runtime (`NETSDK1128`). A self-contained
  build (needed for MSIX) needs a native loader that starts the bundled runtime
  through hostfxr itself.

## Learned in the Rust port (December 2026)

`rust/` is the same handler as one native DLL (see `rust/README.md`).

- In the C# build, `DoPreview` took about 2.8 s on a cold prevhost: the .NET
  runtime starts on the host's COM thread, so Explorer waits for it. The
  Rust build returns from `DoPreview` in a few milliseconds and has a WebView2
  controller in about 0.5 s.
- Microsoft's `WebView2LoaderStatic.lib` is MSVC-only: it needs the MSVC C
  runtime (`__security_cookie`, thread-safe statics), so a GNU-toolchain build
  can't link it. The loader's work (find the runtime in EdgeUpdate's
  `ClientState` key, call `CreateWebViewEnvironmentWithOptionsInternal` in
  `EmbeddedBrowserWebView.dll`) is done in Rust instead, as other open-source
  loaders do.
- The `windows` crate's `raw-dylib` imports need `dlltool` and a GNU
  assembler on windows-gnu; Rust's MinGW toolchain ships dlltool but no
  assembler. A vendored `windows-link` declares the functions without a
  library on that target, and `build.rs` names the libraries.
- Without WinForms there's nothing resetting the thread's DPI context between
  messages, but sizes are still set inside each window's own DPI context, as
  the C# build does, since panels of different awareness share the thread.

## Useful References

- Current working COM registration: `scripts/install.ps1`
- COM handlers and STA UI thread: `src/mdz.WinPrev/PreviewHandlerBase.cs`, `PreviewHandlers.cs`, `PreviewUiThread.cs`
- WebView2 host: `src/mdz.WinPrev/PreviewPanel.cs`
- Request routing and navigation policy: `src/mdz.WinPrev/Preview/`
- Test harness: `tools/PreviewHarness` (`--comhost` or `--dll`: either build's DLL)
- Rust build: `rust/` (`rust/README.md`)
- Rendering: the page script built from `web/` (MDZip's reading view, `@mdzip/editor`), embedded from `src/mdz.WinPrev/Web/`
- Prior failed/experimental attempts (both moved to the workspace archive):
  - `../archive/mdzip-win-preview`
  - `../archive/mdz-win-preview` — the LocalServer32 + WebView2 attempt; it
    changed the COM hosting model and the rendering surface at the same
    time, which is exactly the multi-variable failure mode this document
    warns against
