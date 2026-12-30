# mdz_win_prev.dll: the preview handler in Rust

A port of the C# handler in [`src/mdz.WinPrev`](../src/mdz.WinPrev) to one
native DLL that needs no .NET runtime. It registers as the same two COM
classes and behaves the same way; the page script it runs is the same
`src/mdz.WinPrev/Web/preview.js` (and `mermaid.min.js`), embedded unchanged with
`include_bytes!`.

| C# | Rust |
|----|------|
| `PreviewHandlerBase.cs`, `PreviewHandlers.cs` | `src/handler.rs`, `src/lib.rs` (`DllGetClassObject`, `DllCanUnloadNow`) |
| `PreviewUiThread.cs` | `src/ui_thread.rs` |
| `PreviewPanel.cs` | `src/panel.rs` |
| `WebViewHost.cs` | `src/webview_host.rs`, `src/loader.rs` |
| `Preview/PreviewContent.cs`, `AssetSources.cs`, `WebAssets.cs` | `src/content.rs` |
| `Preview/MediaTypes.cs`, `NavigationPolicy.cs` | `src/media_types.rs`, `src/navigation.rs` |
| `MdzArchiveCheck.cs` | `src/archive_check.rs` ([`mdzip-core`](https://crates.io/crates/mdzip-core) for Rust) |
| `HtmlDocument.cs`, `Log.cs` | `src/html.rs`, `src/log.rs` |

`src/thumbnail.rs` and `src/thumbnail_draw.rs` have no C# counterpart: the
`.mdz` thumbnail provider, a third COM class (see
[Thumbnails](../README.md#thumbnails)). It draws with Direct2D, DirectWrite and
WIC, in software; `src/svg_check.rs` first checks that an SVG cover can be
drawn, and soon. It follows mdzip-linux-prev's `mdzip-thumbnailer`: change
the two together. `assets/mdz.ico` is MDZip Studio's `.mdz` file icon.

The unit tests (`cargo test`) cover what `src/mdz.WinPrev.Tests` covers:
request routing, the CSP, navigation and the archive checks. They also cover
the thumbnails, down to the drawn pixels.

## Building

```powershell
.\rust\build.ps1            # cargo build --release
.\rust\build.ps1 test       # cargo test
```

The DLL is `rust\target\release\mdz_win_prev.dll` (x64). It imports only
Windows' own DLLs: no `WebView2Loader.dll`, no C runtime to install.

The crate builds with Rust's **GNU** toolchain (`stable-x86_64-pc-windows-gnu`),
which brings its own linker, so a build needs only `rustup`, no Visual Studio.
`build.ps1` names it with `cargo +stable-x86_64-pc-windows-gnu` and installs it
if it's missing; it isn't in a `rust-toolchain.toml`, because newer
rustup releases refuse a target tuple in a toolchain file's channel. Two
things make that work:

- `build.ps1` puts the toolchain's own `dlltool.exe` on PATH.
- [`vendor/windows-link`](vendor/windows-link) is windows-link 0.2.1 with one
  change, on windows-gnu only: upstream imports every Windows function with
  `raw-dylib`, which rustc turns into import libraries with `dlltool`, and
  dlltool needs a GNU assembler that Rust's MinGW toolchain doesn't ship. The
  copy declares the functions without a library, and [`build.rs`](build.rs)
  names the libraries this DLL uses. A new Windows API from a DLL not in that
  list fails to link with "undefined reference": add its library there. So
  does a function that a listed DLL only forwards to another one
  (`SHCreateStreamOnFileEx`, say): `build.rs` turns off ld's auto-import, which
  would link it but abort the process when it loads.

With Visual Studio's C++ build tools installed, the MSVC toolchain works as
well (`cargo +stable-x86_64-pc-windows-msvc build --release`); the vendored
copy is then upstream's code and `build.rs` does nothing.

**The WebView2 loader is in Rust** (`src/loader.rs`). Microsoft's
`WebView2LoaderStatic.lib` needs the MSVC C runtime, and the DLL form would be
a second file. The loader's job is small: find the installed runtime under
EdgeUpdate's `ClientState\{channel}\EBWebView` registry value and call
`CreateWebViewEnvironmentWithOptionsInternal` in its
`EmbeddedBrowserWebView.dll`, as jchv's OpenWebView2Loader and Wails'
go-webview2 do. Every app's own copy of Microsoft's loader calls the runtime
that way, so runtimes keep accepting it. It leaves out the loader's developer
overrides (`WEBVIEW2_*` environment variables, the `LoaderOverride` and
WebView2 policy registry values) and a caller-chosen browser folder.

## Registering

From an elevated PowerShell, as for the .NET build (see the main
[README](../README.md#manual-installation-standalone--development)):

```powershell
.\scripts\install.ps1 -Rust -Markdown
```

`-Rust` takes `mdz_win_prev.dll` next to the script, or else
`rust\target\release\mdz_win_prev.dll`; `-DllPath` names another. It writes the
same keys as for the .NET build (same CLSIDs, AppIDs, `DllSurrogate =
Prevhost.exe`), so it replaces that registration, and `uninstall.ps1` removes
either. It also registers the thumbnail provider. Afterwards end the processes
that loaded an older DLL, `prevhost.exe` and thumbnails' `dllhost.exe`:
`taskkill /F /FI "MODULES eq mdz_win_prev.dll"`.

## Testing

```powershell
dotnet build tools/PreviewHarness -c Release -o <dir>
<dir>\PreviewHarness.exe --dll rust\target\release\mdz_win_prev.dll --screenshot shot.png <file>
<dir>\PreviewHarness.exe --dll rust\target\release\mdz_win_prev.dll --stress 40 --interval 40 <files...>
cargo run --release --example coldstart -- <handler.dll> <file>   # from rust\, after build.ps1's PATH
```

```powershell
cargo run --release --example thumbnail -- <mdz_win_prev.dll> <file.mdz> <out folder> 48 96 256
```

`thumbnail` writes the thumbnails the DLL gives for a file as PNGs, with
nothing registered. `coldstart` times one cold preview in a fresh native process, for either
build's DLL. The log is `%TEMP%\mdz-win-prev.log`; the Rust build's lines say
`[rust]`.

## Compared with the .NET build (December 2026)

Measured on one Windows 11 (26300) PC, WebView2 159.

| | .NET (`publish\fd`) | Rust |
|---|---|---|
| Files shipped | 9 files, 8.5 MB, plus the .NET 10 Desktop Runtime | 1 file, 7.6 MB (7.1 MB is the two page scripts) |
| Cold start: `DoPreview` returns | ~2.8 s (starting .NET on the host's thread) | ~6 ms |
| Cold start: WebView2 controller ready | ~3.3 s | ~0.5 s |
| Harness, 600 previews: handles per preview / private memory | ~1.6 / 27–31 MB | ~1.3 / 16 MB |
