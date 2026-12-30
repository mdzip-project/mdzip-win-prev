<#
.SYNOPSIS
    Registers the MDZip File Explorer preview handlers (.mdz, and optionally Markdown: .md and the like)
    and, with the Rust build, .mdz thumbnails.

.DESCRIPTION
    Writes the registry entries the Windows Shell needs to load the handler as a
    preview handler (InprocServer32 in a prevhost.exe surrogate). The handler is
    either the .NET build (mdz.WinPrev.comhost.dll, needs the .NET 10 Desktop
    Runtime) or, with -Rust, the native build (mdz_win_prev.dll, from rust/).
    Both register as the same classes, so installing one replaces the other:

      .mdz                CLSID {CA7A244F-7A83-4B5E-9D7A-9F13EF5E8B3A}  (MdzPreviewHandler)
      .md, .markdown, .mdown, .mkdn, .mkd, .mdwn, .mdtxt, .mdtext
                          CLSID {5B4B0C7E-2B53-4E43-9C3E-3F7C1A6D2E91}  (MarkdownPreviewHandler)

    The Rust build also has a thumbnail provider for .mdz, registered with it
    (the .NET build has none, and leaves one already registered alone):

      .mdz                CLSID {BCF97231-E9B4-4860-8093-C871C0F4CB6D}  (ThumbnailProvider)

    It needs no AppID: Windows runs thumbnail providers in its own surrogate,
    dllhost.exe.

    Machine-wide, each class has an AppID of its own, equal to its CLSID, so each
    runs in a prevhost.exe of its own. They can't share one: "prevhost.exe {AppID}"
    serves only the class its AppID names, and activating a second class on the
    same AppID hangs until Explorer gives up ("This file can't be previewed").

    COM ignores an AppID registered in HKCU when it starts a surrogate, so a
    -CurrentUser install uses Windows' own preview-host AppID
    {6d2b5079-2f0b-48dd-ab7f-97cec514d30b}, as per-user PowerToys does. That
    prevhost.exe is shared with other per-user preview handlers, and a process can
    load only one .NET runtime: fine for development, not for shipping. (The Rust
    build loads no runtime, so that limit doesn't apply to it.)

    -CurrentUser registers for the current user only (HKCU, no Administrator),
    which overrides a machine-wide registration (such as MDZip Studio's) for that
    user until uninstall.ps1 -CurrentUser removes it. Use it for development.
    Without it, registration is machine-wide (HKLM) and needs Administrator.

    Before taking over a Markdown extension, the current preview handler for each is
    saved (HKCU or HKLM\Software\MDZip\WinPrev\PreviousPreviewHandlers) so that
    uninstall.ps1 can put it back.

.PARAMETER DllPath
    Path to the handler DLL: mdz.WinPrev.comhost.dll, or with -Rust
    mdz_win_prev.dll. Defaults to the one next to this script; with -Rust, to
    ..\rust\target\release\mdz_win_prev.dll when there is none there.

.PARAMETER Rust
    Register the native Rust build (mdz_win_prev.dll) instead of the .NET one.
    It needs no .NET runtime. See rust/README.md for building it.

.PARAMETER IconPath
    Optional .ico/.exe/.dll icon for .mdz files ("file,index" allowed). Defaults to
    ..\..\mdzip-mark\ico\mdzip-mark-square.ico when present, else the DLL.

.PARAMETER Markdown
    Also register the handler for the Markdown extensions (.md, .markdown, .mdown,
    .mkdn, .mkd, .mdwn, .mdtxt, .mdtext).

.PARAMETER CurrentUser
    Register in HKCU for this user only.

.EXAMPLE
    .\install.ps1 -DllPath "C:\tools\mdz.WinPrev.comhost.dll" -Markdown

.EXAMPLE
    .\install.ps1 -DllPath ".\publish\mdz.WinPrev.comhost.dll" -Markdown -CurrentUser

.EXAMPLE
    .\install.ps1 -Rust -Markdown
#>
[CmdletBinding(SupportsShouldProcess)]
param(
    [string] $DllPath,
    [string] $IconPath,
    [switch] $Markdown,
    [switch] $CurrentUser,
    [switch] $Rust
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# ---------------------------------------------------------------------------
# Constants
# ---------------------------------------------------------------------------

$MDZ_CLSID      = '{CA7A244F-7A83-4B5E-9D7A-9F13EF5E8B3A}'
$MD_CLSID       = '{5B4B0C7E-2B53-4E43-9C3E-3F7C1A6D2E91}'
$THUMB_CLSID    = '{BCF97231-E9B4-4860-8093-C871C0F4CB6D}'
$SHARED_APPID   = '{6d2b5079-2f0b-48dd-ab7f-97cec514d30b}'  # Windows' preview host, for -CurrentUser
$PREVIEW_IID    = '{8895b1c6-b41f-4c1c-a562-0d564250836f}'
$THUMB_IID      = '{e357fccd-a995-4576-b01f-234630154e96}'
$MDZ_NAME       = 'MDZip Preview Handler'
$MD_NAME        = 'MDZip Markdown Preview Handler'
$THUMB_NAME     = 'MDZip Thumbnail Provider'
$DEFAULT_PROGID = 'MDZip.Document'
# The Markdown extensions PowerToys' Markdown previewer handles, so turning
# that off for ours leaves none of them without a preview.
$MD_EXTENSIONS  = @('.md', '.markdown', '.mdown', '.mkdn', '.mkd', '.mdwn', '.mdtxt', '.mdtext')

$hive    = if ($CurrentUser) { 'HKEY_CURRENT_USER' } else { 'HKEY_LOCAL_MACHINE' }
$classes = "Registry::$hive\Software\Classes"
$backup  = "Registry::$hive\Software\MDZip\WinPrev\PreviousPreviewHandlers"

# ---------------------------------------------------------------------------
# Locate DLL and icon
# ---------------------------------------------------------------------------

if (-not $DllPath) {
    if ($Rust) {
        $DllPath = Join-Path $PSScriptRoot 'mdz_win_prev.dll'
        if (-not (Test-Path $DllPath)) {
            $DllPath = Join-Path $PSScriptRoot '..\rust\target\release\mdz_win_prev.dll'
        }
    }
    else {
        $DllPath = Join-Path $PSScriptRoot 'mdz.WinPrev.comhost.dll'
    }
}
if (-not (Test-Path $DllPath)) {
    if ($Rust) {
        Write-Error "DLL not found: $DllPath`nBuild first: .\rust\build.ps1 (see rust/README.md)"
    }
    else {
        Write-Error "DLL not found: $DllPath`nPublish first: dotnet publish src/mdz.WinPrev/mdz.WinPrev.csproj -c Release -f net10.0-windows -r win-x64 --self-contained false -o publish"
    }
}
$DllPath = (Resolve-Path $DllPath).Path
Write-Host "DLL path: $DllPath"
$isRustDll = [IO.Path]::GetFileName($DllPath) -ieq 'mdz_win_prev.dll'
if ($Rust -and -not $isRustDll) {
    Write-Warning "-Rust given, but $([IO.Path]::GetFileName($DllPath)) isn't mdz_win_prev.dll."
}
elseif (-not $Rust -and $isRustDll) {
    Write-Warning 'This is the Rust build; pass -Rust next time to say so.'
}

if (-not $IconPath) {
    $siblingIconPath = Join-Path $PSScriptRoot '..\..\mdzip-mark\ico\mdzip-mark-square.ico'
    $IconPath = if (Test-Path $siblingIconPath) { (Resolve-Path $siblingIconPath).Path } else { "$DllPath,0" }
}
elseif ($IconPath -notmatch ',\s*-?\d+\s*$') {
    if (-not (Test-Path $IconPath)) { Write-Error "Icon not found: $IconPath" }
    $IconPath = (Resolve-Path $IconPath).Path
}
else {
    $iconFilePath = $IconPath -replace ',\s*-?\d+\s*$', ''
    if (-not (Test-Path $iconFilePath)) { Write-Error "Icon not found: $iconFilePath" }
    $iconIndex = [regex]::Match($IconPath, ',\s*(-?\d+)\s*$').Groups[1].Value
    $IconPath = "$((Resolve-Path $iconFilePath).Path),$iconIndex"
}
Write-Host "Icon path: $IconPath"

if (-not $CurrentUser) {
    $principal = [Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()
    if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        Write-Error 'Machine-wide registration must be run as Administrator (or pass -CurrentUser).'
    }
}

function Set-Default([string] $Key, [string] $Value) {
    if (-not (Test-Path $Key)) { New-Item -Path $Key -Force | Out-Null }
    Set-ItemProperty -Path $Key -Name '(Default)' -Value $Value
}

function Register-Class([string] $Clsid, [string] $Name) {
    $clsidKey = "$classes\CLSID\$Clsid"
    if ($PSCmdlet.ShouldProcess($clsidKey, 'Register COM class')) {
        Set-Default $clsidKey $Name
        $appId = if ($CurrentUser) { $SHARED_APPID } else { $Clsid }
        Set-ItemProperty -Path $clsidKey -Name 'AppID' -Value $appId
        New-ItemProperty -Path $clsidKey -Name 'DisableLowILProcessIsolation' -Value 1 -PropertyType DWord -Force | Out-Null
        Set-Default "$clsidKey\InprocServer32" $DllPath
        Set-ItemProperty -Path "$clsidKey\InprocServer32" -Name 'ThreadingModel' -Value 'Apartment'
    }
    # Machine-wide: an AppID per class (see .DESCRIPTION). COM ignores one in HKCU.
    if (-not $CurrentUser -and $PSCmdlet.ShouldProcess("$classes\AppID\$Clsid", 'Register AppID')) {
        Set-Default "$classes\AppID\$Clsid" $Name
        Set-ItemProperty -Path "$classes\AppID\$Clsid" -Name 'DllSurrogate' -Value 'Prevhost.exe'
    }
}

# ---------------------------------------------------------------------------
# COM classes and the shared prevhost.exe surrogate
# ---------------------------------------------------------------------------

Write-Host "Registering $MDZ_CLSID ($MDZ_NAME)..."
Register-Class $MDZ_CLSID $MDZ_NAME

# ---------------------------------------------------------------------------
# .mdz
# ---------------------------------------------------------------------------

Write-Host 'Registering .mdz...'
if ($PSCmdlet.ShouldProcess("$classes\.mdz", 'Register preview handler')) {
    $extKey = "$classes\.mdz"
    # Per-user: only the ShellEx entry, so the user's .mdz association is untouched.
    if (-not $CurrentUser -and -not (Test-Path $extKey)) {
        New-Item -Path $extKey -Force | Out-Null
        Set-ItemProperty -Path $extKey -Name '(Default)'     -Value $DEFAULT_PROGID
        Set-ItemProperty -Path $extKey -Name 'Content Type'  -Value 'application/vnd.mdzip'
        Set-ItemProperty -Path $extKey -Name 'PerceivedType' -Value 'document'
    }
    Set-Default "$extKey\ShellEx\$PREVIEW_IID" $MDZ_CLSID

    # Machine-wide installs also add the preview to the .mdz ProgID. The icon
    # only on our own ProgID: another app's (SoloMD.mdz, say) keeps its icon.
    if (-not $CurrentUser) {
        $progId = (Get-ItemProperty -Path $extKey -Name '(Default)' -ErrorAction SilentlyContinue).'(Default)'
        if ([string]::IsNullOrWhiteSpace($progId)) { $progId = $DEFAULT_PROGID }
        $progIdKey = "$classes\$progId"
        if (-not (Test-Path $progIdKey)) { Set-Default $progIdKey 'MDZip Document' }
        if ($progId -eq $DEFAULT_PROGID) { Set-Default "$progIdKey\DefaultIcon" $IconPath }
        Set-Default "$progIdKey\ShellEx\$PREVIEW_IID" $MDZ_CLSID
    }
}

# ---------------------------------------------------------------------------
# .mdz thumbnails (Rust build only)
# ---------------------------------------------------------------------------

if ($isRustDll) {
    Write-Host "Registering $THUMB_CLSID ($THUMB_NAME)..."
    $clsidKey = "$classes\CLSID\$THUMB_CLSID"
    if ($PSCmdlet.ShouldProcess($clsidKey, 'Register COM class')) {
        Set-Default $clsidKey $THUMB_NAME
        Set-Default "$clsidKey\InprocServer32" $DllPath
        Set-ItemProperty -Path "$clsidKey\InprocServer32" -Name 'ThreadingModel' -Value 'Apartment'
    }
    if ($PSCmdlet.ShouldProcess("$classes\.mdz", 'Register thumbnail provider')) {
        Set-Default "$classes\.mdz\ShellEx\$THUMB_IID" $THUMB_CLSID
        # As for the preview, also on the .mdz ProgID.
        if (-not $CurrentUser) {
            Set-Default "$progIdKey\ShellEx\$THUMB_IID" $THUMB_CLSID
            # Empty: no icon of the default app stamped over the thumbnail's own.
            if ($progId -eq $DEFAULT_PROGID) { Set-ItemProperty -Path $progIdKey -Name 'TypeOverlay' -Value '' }
        }
    }
}

# ---------------------------------------------------------------------------
# Markdown: a CLSID of its own, on each extension (not .mdz's ProgID)
# ---------------------------------------------------------------------------

if ($Markdown) {
    Write-Host "Registering $MD_CLSID ($MD_NAME)..."
    Register-Class $MD_CLSID $MD_NAME

    foreach ($ext in $MD_EXTENSIONS) {
        $shellExKey = "$classes\$ext\ShellEx\$PREVIEW_IID"
        if ($PSCmdlet.ShouldProcess($shellExKey, 'Register preview handler')) {
            $previous = if (Test-Path $shellExKey) { (Get-ItemProperty -Path $shellExKey).'(default)' } else { $null }
            if ($previous -and $previous -ne $MD_CLSID) {
                if (-not (Test-Path $backup)) { New-Item -Path $backup -Force | Out-Null }
                Set-ItemProperty -Path $backup -Name $ext -Value $previous
                Write-Host "  $ext previously used $previous (saved for uninstall)"
            }
            Set-Default $shellExKey $MD_CLSID
        }
    }
}

# ---------------------------------------------------------------------------
# Preview-handler list. Explorer only uses handlers named here; a per-user
# install needs the HKCU list (as per-user PowerToys does).
# ---------------------------------------------------------------------------

$listKey = "Registry::$hive\SOFTWARE\Microsoft\Windows\CurrentVersion\PreviewHandlers"
if ($PSCmdlet.ShouldProcess($listKey, 'Add handlers')) {
    if (-not (Test-Path $listKey)) { New-Item -Path $listKey -Force | Out-Null }
    Set-ItemProperty -Path $listKey -Name $MDZ_CLSID -Value $MDZ_NAME
    if ($Markdown) { Set-ItemProperty -Path $listKey -Name $MD_CLSID -Value $MD_NAME }
}

# ---------------------------------------------------------------------------
# Notify the shell
# ---------------------------------------------------------------------------

if ($PSCmdlet.ShouldProcess('Shell', 'Notify change')) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class Shell32 {
    [DllImport("shell32.dll")]
    public static extern void SHChangeNotify(int wEventId, uint uFlags, IntPtr dwItem1, IntPtr dwItem2);
}
'@
    [Shell32]::SHChangeNotify(0x08000000, 0, [IntPtr]::Zero, [IntPtr]::Zero)
}

Write-Host "`nInstallation complete. Close and reopen File Explorer windows (or end prevhost.exe) to load the new handler." -ForegroundColor Green
