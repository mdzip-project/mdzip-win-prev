# mdzip-win-prev
MDZip previewer for Windows file explorer

## Overview

`mdzip-win-prev` is a Windows Shell **preview handler** for `.mdz` (MarkdownZip)
files, and for plain Markdown (`.md`, `.markdown`, `.mdown`, `.mkdn`, `.mkd`, `.mdwn`, `.mdtxt`, `.mdtext`: the extensions PowerToys' Markdown previewer handles). When a file is selected in
Windows File Explorer (or any preview-handler–aware host such as Outlook or
Total Commander), the handler shows it in the preview pane with MDZip's own
read-only reading view, [`@mdzip/editor`](https://www.npmjs.com/package/@mdzip/editor),
the same one MDZip Studio and mdzip.org use. A preview looks and behaves as the
document does in Studio: the same Markdown rendering, front matter table,
Mermaid diagrams, inline SVG links and code highlighting, following the
system's light or dark theme.

- **Document mode** `.mdz`: the entry point is shown.
- **Project mode** `.mdz`: the entry point is shown, and each of the archive's
  documents opens from the file list or a link (they are never merged, MDZip
  spec §5.7.3).
- The toolbar switches between the rendered page (eye) and the Markdown
  source (#), and for an `.mdz` opens the archive's file list (closed at
  first). Zoom, reading width and theme reset with each file.
- A manifest `mode` the spec doesn't define (including wrong casing such as
  `"PROJECT"`) shows a message instead: the spec forbids falling back to
  document mode.
- The Rust build also gives `.mdz` files **thumbnails** (see
  [Thumbnails](#thumbnails)).
- A plain Markdown file's relative images (`pics/a.png`, `../shared/b.png`)
  are shown from its folder.
- Images from the web are never loaded: that would tell their website the
  file was looked at. Each shows as a labeled box, and a bar at the top says
  to open the file in MDZip Studio to see them or save them in an `.mdz`.
  In the Rust build, with Studio installed, those are links that open it there.

## Installation

For most users this handler is **installed automatically by
[MDZip Studio](https://github.com/mdzip-project/mdzip-studio)**. Studio's Windows
installer bundles the built preview handler, and on an **all-users** install it
offers a "Windows Explorer integration" step (enabled by default) that:

- installs the Microsoft .NET 10 Desktop Runtime if it is missing,
- registers the COM handler (CLSID `{CA7A244F-7A83-4B5E-9D7A-9F13EF5E8B3A}`) as
  the `.mdz` shell preview handler and adds it to the Windows Preview Handler
  list, and
- registers the `.mdz` / `.md` file icons and "Open with" entries.

A per-user ("Just me") install does **not** register the handler — Explorer
preview handlers are machine-wide (they live under `HKLM`). Uninstalling MDZip
Studio removes the registration.

Use this repo's scripts directly only for standalone use without Studio, or for
development — see [Manual installation](#manual-installation-standalone--development).

## Architecture

| Component | Description |
|-----------|-------------|
| `PreviewHandlerBase` | The COM plumbing: `IPreviewHandler`, `IInitializeWithFile`, `IOleWindow`, `IObjectWithSite`, `IPreviewHandlerVisuals` |
| `MdzPreviewHandler` | CLSID `{CA7A244F-7A83-4B5E-9D7A-9F13EF5E8B3A}`, for `.mdz` |
| `MarkdownPreviewHandler` | CLSID `{5B4B0C7E-2B53-4E43-9C3E-3F7C1A6D2E91}`, for the Markdown extensions (a class of its own, so plain Markdown never picks up `.mdz` behaviour) |
| `MdzArchiveCheck` | The `.mdz` mode and entry-point checks, with [`mdzip-core`](https://github.com/mdzip-project/mdzip-core) |
| `PreviewContent` | One preview's page, file and assets, and the answer to every request the page makes (UI-free, unit-tested) |
| `Web/` (built from [`web/`](web/)) | The page script: `@mdzip/editor`'s reading view, plus Mermaid, embedded in the DLL; see [Web/README.md](src/mdz.WinPrev/Web/README.md) |
| `PreviewPanel` | WinForms control hosting **WebView2**, with a plain-text fallback |
| `PreviewUiThread`, `WebViewHost` | One STA UI thread and one WebView2 environment per prevhost.exe |

The handler is an `InprocServer32` COM server (`mdz.WinPrev.comhost.dll`) run
in a `prevhost.exe` surrogate (AppID `DllSurrogate`); see
[docs/preview-handler-lessons.md](docs/preview-handler-lessons.md).

**Nothing is written to disk.** Every request the page makes goes through
WebView2's `WebResourceRequested` and is answered from memory by
`PreviewContent`, at two virtual origins that never resolve:

- `https://app.mdzip.invalid/` serves the page's scripts, from the DLL, and the
  file itself, read once. The view reads an `.mdz` in memory, images included.
- `https://preview.mdzip.invalid/` serves the page. For `.md` it sits at the
  file's path, and the origin also serves the file's folder and the folders
  above it, image and media types only.

Anything else gets 404, and any other origin 403.

**Only the preview's own scripts run, and nothing reaches the network.** The
page carries a `Content-Security-Policy` that allows scripts from
`app.mdzip.invalid` only (no inline script, no `eval`), images, styles and
fonts from the two origins or inline, and no other requests; the browser
resolves no host names. The view sanitizes what it renders (DOMPurify, Studio's
policy), so a script inside a document never runs. Navigation is limited to
the page (the view moves between an archive's documents itself); a clicked
`http(s)`/`mailto` link opens in the default browser or mail app. Downloads,
permissions, dev tools, autofill, host objects, web messages and most of the
context menu are off.

WebView2 keeps its profile in `%LOCALAPPDATA%\MDZip\PreviewHandler\WebView2`
(one subfolder per DPI awareness of the host window: `PerMonitor`, `System`, `Unaware`),
never next to the DLL. The handler itself writes no registry keys. If the
WebView2 runtime is missing (some Windows 10 PCs) the pane shows a plain message
saying so.

## Thumbnails

The Rust build (`mdz_win_prev.dll`) has a thumbnail provider for `.mdz`, a COM
class of its own: CLSID `{BCF97231-E9B4-4860-8093-C871C0F4CB6D}`, registered
under `.mdz`'s `ShellEx\{e357fccd-a995-4576-b01f-234630154e96}`. Markdown files
get none, and neither does the .NET build.

A thumbnail matches the one [mdzip-linux-prev](https://github.com/mdzip-project/mdzip-linux-prev)
draws: a page with the document's title and author (for a project, also how
many pages it has) and MDZip's file icon in a corner. When the manifest names a
`cover`, it fills the page, with the title in a strip along the bottom. The
title is the manifest's, else the entry point's first `#` heading, else the
file name. Below 96 pixels the author and page count are left out.

| Cover | How it is drawn |
|-------|-----------------|
| PNG, JPEG, GIF, BMP, TIFF | By Windows (WIC). A photo is turned upright by its EXIF orientation |
| WebP, AVIF, HEIC | By Windows, where its codec for them is installed (Microsoft Store extensions); otherwise the page without the cover |
| SVG | By Direct2D: shapes, gradients, clips and embedded images, but no text. One with a `<style>`, `<mask>`, `<pattern>` or `<filter>` element, which Direct2D can't draw, gives the page without the cover, and so does one that would take too long to draw (shapes reused many times over, a huge path). Dashed lines are drawn solid. Nothing outside the file is loaded |

A cover over 20 MB (SVG: 4 MB) or 100 megapixels is left out. An archive that
is broken, over 128 MB, has a `manifest.json` over 1 MB, or that the preview
refuses for its mode gets no thumbnail, and File Explorer shows the file type's icon; the reason goes to
`%TEMP%\mdz-win-prev.log`, which never names the file and stays under 256 KB
(the one before it is kept as `mdz-win-prev.old.log`).

Windows gives the provider the file as a stream, in a process of its own
(`dllhost.exe`); the archive is read in memory and nothing is extracted.

## Requirements

- Windows 10 or Windows 11 (x64)
- [.NET 10 Desktop Runtime](https://dotnet.microsoft.com/download/dotnet/10.0) (framework-dependent build) — not for the Rust build
- [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) (part of Windows 11)

## Building

```powershell
dotnet build src/mdz.WinPrev/mdz.WinPrev.csproj -c Release
```

The page script in `src/mdz.WinPrev/Web/` is committed, so a build needs no
Node.js. To update `@mdzip/editor` or Mermaid, see
[Web/README.md](src/mdz.WinPrev/Web/README.md).

For the Windows COM host (`mdz.WinPrev.comhost.dll`) used by the registration
scripts, build on Windows:

```powershell
dotnet publish src/mdz.WinPrev/mdz.WinPrev.csproj -c Release -f net10.0-windows -r win-x64 --self-contained false
```

MDZip Studio's own release build produces this same output (via
`scripts/publish-preview-handler.cjs` in the `mdzip-studio` repo) and bundles it
into its installer.

### The Rust build (no .NET)

[`rust/`](rust/) holds a port of the handler to one native DLL,
`mdz_win_prev.dll`, which needs no .NET runtime. It registers as the same two
classes and runs the same page script. It builds with `rustup` alone (no
Visual Studio):

```powershell
.\rust\build.ps1          # release build: rust\target\release\mdz_win_prev.dll
.\rust\build.ps1 test     # unit tests
```

Register it with `.\scripts\install.ps1 -Rust -Markdown` (elevated). See
[rust/README.md](rust/README.md) for how it is built, its WebView2 loader, and
how it compares with the .NET build.

## Manual installation (standalone / development)

Only needed when running the handler without MDZip Studio, or while developing
it. Run the following from an **elevated** (Administrator) PowerShell session:

```powershell
.\scripts\install.ps1 -DllPath "<path-to>\mdz.WinPrev.comhost.dll" -Markdown
```

`-Markdown` also registers the Markdown handler for each of those extensions,
saving the previous handler for each so that `uninstall.ps1` can restore it.
`-CurrentUser` registers in HKCU without Administrator (see the script's help
for its limits: COM only honours Windows' shared preview-host AppID per user).

To register a custom Explorer icon for `.mdz` files, pass an `.ico`, `.exe`, or
`.dll` icon source:

```powershell
.\scripts\install.ps1 -DllPath "<path-to>\mdz.WinPrev.comhost.dll" -IconPath "<path-to>\mdzip.ico"
```

When `-IconPath` is omitted, the installer uses the sibling
`..\mdzip-mark\ico\mdzip-mark-square.ico` icon if it is present.

The script:
1. Registers the CLSID `{CA7A244F-7A83-4B5E-9D7A-9F13EF5E8B3A}` under `HKCR\CLSID`.
2. Adds the preview handler to the `.mdz` file extension shell extension keys.
3. Adds the handler to the Windows Preview Handler list.
4. Registers a shell icon for the active `.mdz` ProgID.
5. With the Rust build, registers the `.mdz` thumbnail provider.
6. Notifies the shell of the change.

You may need to restart Windows Explorer (`taskkill /f /im explorer.exe && start explorer`) for the change to take effect.

### Manual uninstallation

```powershell
.\scripts\uninstall.ps1
```

(When the handler was installed by MDZip Studio, uninstall Studio instead.)

## Development

```powershell
# Build
dotnet build

# Run tests
dotnet test src/mdz.WinPrev.Tests/mdz.WinPrev.Tests.csproj
```

`tools/PreviewHarness` loads the built handler from its `comhost.dll` (no
registry) and drives it the way prevhost.exe does: click files to preview
them, or `--stress N` to switch between them quickly and report handle, memory
and WebView2 process counts, or `--screenshot file.png`.

```powershell
dotnet build tools/PreviewHarness -c Release
tools\PreviewHarness\bin\Release\net10.0-windows\PreviewHarness.exe --comhost publish\mdz.WinPrev.comhost.dll a.mdz b.md
```

## Dependencies

| Package | Purpose |
|---------|---------|
| [`mdzip-core`](https://www.nuget.org/packages/mdzip-core) `1.3.3` | .mdz archive reading, manifest parsing, entry-point resolution |
| [`@mdzip/editor`](https://www.npmjs.com/package/@mdzip/editor) `2.8.0` (npm, bundled into `Web/preview.js`) | The reading view: Markdown rendering, sanitizing, project navigation; see [`web/`](web/) |
| [`mermaid`](https://www.npmjs.com/package/mermaid) (npm, `Web/mermaid.min.js`) | Diagrams, loaded only for a document that has one |
| [`Microsoft.Web.WebView2`](https://www.nuget.org/packages/Microsoft.Web.WebView2) `1.0.3967.48` | The preview surface (WinForms control; the WPF assembly is left out) |

## License

Apache-2.0 — see [LICENSE](LICENSE).
