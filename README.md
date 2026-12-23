# mdzip-win-prev
MDZip previewer for Windows file explorer

## Overview

`mdzip-win-prev` is a Windows Shell **preview handler** for `.mdz` (MarkdownZip)
files, and for plain Markdown (`.md`, `.markdown`, `.mdown`, `.mkdn`, `.mkd`, `.mdwn`, `.mdtxt`, `.mdtext`: the extensions PowerToys' Markdown previewer handles). When a file is selected in
Windows File Explorer (or any preview-handler–aware host such as Outlook or
Total Commander), the handler renders the Markdown and shows it in the preview
pane, following the system's light or dark theme.

- **Document mode** `.mdz`: the entry point is shown.
- **Project mode** `.mdz`: the entry point is shown with a list of the
  archive's documents above it; each opens as a page of its own (they are never
  merged, MDZip spec §5.7.3). An archive with no entry point opens on the list.
- A manifest `mode` the spec doesn't define (including wrong casing such as
  `"PROJECT"`) shows a message instead: the spec forbids falling back to
  document mode.
- YAML front matter (a leading `---` block) is not rendered.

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
| `MdzRenderer`, `MarkdownFileRenderer` | Markdown to HTML with [Markdig](https://github.com/xoofx/markdig); `.mdz` reading with [`mdzip-core`](https://github.com/mdzip-project/mdzip-core) |
| `PreviewContent` | One preview's page and assets, and the answer to every request the page makes (UI-free, unit-tested) |
| `PreviewPanel` | WinForms control hosting **WebView2**, with a plain-text fallback |
| `PreviewUiThread`, `WebViewHost` | One STA UI thread and one WebView2 environment per prevhost.exe |

The handler is an `InprocServer32` COM server (`mdz.WinPrev.comhost.dll`) run
in a `prevhost.exe` surrogate (AppID `DllSurrogate`); see
[docs/preview-handler-lessons.md](docs/preview-handler-lessons.md).

**Nothing is written to disk.** The page is served from memory at a virtual
origin, `https://preview.mdzip.invalid/`, at the entry point's own path, so its
relative links resolve as in the archive. Every request the page makes goes
through WebView2's `WebResourceRequested` and is answered by `PreviewContent`:
images, styles, fonts and media from the open archive (or, for `.md`, from the
file's folder and the folders above it, image and media types only); anything
else gets 404, and any other origin 403.

**Nothing runs and nothing reaches the network.** WebView2 scripts are off, the
page carries a `Content-Security-Policy` (`default-src 'none'`, `script-src
'none'`, assets from the preview origin only), and the browser resolves no host
names. Navigation is limited to the page, and to the archive's other Markdown
files when the user clicks a link to one; a clicked `http(s)`/`mailto` link
opens in the default browser or mail app. Downloads, permissions, dev tools,
autofill and most of the context menu are off.

WebView2 keeps its profile in `%LOCALAPPDATA%\MDZip\PreviewHandler\WebView2`
(one subfolder per DPI awareness of the host window: `PerMonitor`, `System`, `Unaware`),
never next to the DLL. The handler itself writes no registry keys. If the
WebView2 runtime is missing (some Windows 10 PCs) the pane shows a plain message
saying so.

## Requirements

- Windows 10 or Windows 11 (x64)
- [.NET 10 Desktop Runtime](https://dotnet.microsoft.com/download/dotnet/10.0) (framework-dependent build)
- [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) (part of Windows 11)

## Building

```powershell
dotnet build src/mdz.WinPrev/mdz.WinPrev.csproj -c Release
```

For the Windows COM host (`mdz.WinPrev.comhost.dll`) used by the registration
scripts, build on Windows:

```powershell
dotnet publish src/mdz.WinPrev/mdz.WinPrev.csproj -c Release -f net10.0-windows -r win-x64 --self-contained false
```

MDZip Studio's own release build produces this same output (via
`scripts/publish-preview-handler.cjs` in the `mdzip-studio` repo) and bundles it
into its installer.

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
5. Notifies the shell of the change.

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
| [`Markdig`](https://www.nuget.org/packages/Markdig) `0.40.0` | Markdown-to-HTML rendering with advanced extensions (tables, code highlighting anchors, …) and YAML front matter |
| [`Microsoft.Web.WebView2`](https://www.nuget.org/packages/Microsoft.Web.WebView2) `1.0.3967.48` | The preview surface (WinForms control; the WPF assembly is left out) |

## License

Apache-2.0 — see [LICENSE](LICENSE).
