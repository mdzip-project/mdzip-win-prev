<#
.SYNOPSIS
    Unregisters the MDZip File Explorer preview handlers and thumbnail provider installed by install.ps1.

.DESCRIPTION
    Removes the .mdz and Markdown registrations, and puts back the Markdown
    preview handlers that install.ps1 saved. Pass -CurrentUser to undo a
    -CurrentUser install (HKCU); otherwise HKLM is cleaned and Administrator is needed.

    Only entries that still point at the MDZip CLSIDs are removed.

.EXAMPLE
    .\uninstall.ps1 -CurrentUser
#>
[CmdletBinding(SupportsShouldProcess)]
param(
    [switch] $CurrentUser
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$MDZ_CLSID      = '{CA7A244F-7A83-4B5E-9D7A-9F13EF5E8B3A}'
$MD_CLSID       = '{5B4B0C7E-2B53-4E43-9C3E-3F7C1A6D2E91}'
$THUMB_CLSID    = '{BCF97231-E9B4-4860-8093-C871C0F4CB6D}'
# Every Markdown extension install.ps1 registers (it also took .md and
# .markdown before it took the others).
$MD_EXTENSIONS  = @('.md', '.markdown', '.mdown', '.mkdn', '.mkd', '.mdwn', '.mdtxt', '.mdtext')
$PREVIEW_IID    = '{8895b1c6-b41f-4c1c-a562-0d564250836f}'
$THUMB_IID      = '{e357fccd-a995-4576-b01f-234630154e96}'
$DEFAULT_PROGID = 'MDZip.Document'

$hive    = if ($CurrentUser) { 'HKEY_CURRENT_USER' } else { 'HKEY_LOCAL_MACHINE' }
$classes = "Registry::$hive\Software\Classes"
$backup  = "Registry::$hive\Software\MDZip\WinPrev\PreviousPreviewHandlers"

if (-not $CurrentUser) {
    $principal = [Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()
    if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        Write-Error 'Machine-wide uninstall must be run as Administrator (or pass -CurrentUser).'
    }
}

function Get-Default([string] $Key) {
    if (Test-Path $Key) { (Get-ItemProperty -Path $Key -Name '(Default)' -ErrorAction SilentlyContinue).'(Default)' } else { $null }
}

function Remove-KeyIfOurs([string] $Key, [string[]] $Values) {
    if ((Get-Default $Key) -in $Values -and $PSCmdlet.ShouldProcess($Key, 'Remove registry key')) {
        Remove-Item -Path $Key -Recurse
        Write-Host "Removed $Key"
    }
}

function Remove-Key([string] $Key) {
    if ((Test-Path $Key) -and $PSCmdlet.ShouldProcess($Key, 'Remove registry key')) {
        Remove-Item -Path $Key -Recurse
        Write-Host "Removed $Key"
    }
}

# Preview-handler list (HKLM, or HKCU for -CurrentUser)
$listKey = "Registry::$hive\SOFTWARE\Microsoft\Windows\CurrentVersion\PreviewHandlers"
foreach ($clsid in $MDZ_CLSID, $MD_CLSID) {
    if ((Get-ItemProperty -Path $listKey -Name $clsid -ErrorAction SilentlyContinue) -and $PSCmdlet.ShouldProcess($listKey, "Remove $clsid")) {
        Remove-ItemProperty -Path $listKey -Name $clsid
    }
}

# .mdz
Remove-KeyIfOurs "$classes\.mdz\ShellEx\$PREVIEW_IID" @($MDZ_CLSID)
Remove-KeyIfOurs "$classes\.mdz\ShellEx\$THUMB_IID" @($THUMB_CLSID)
if (-not $CurrentUser) {
    $progId = Get-Default "$classes\.mdz"
    if ([string]::IsNullOrWhiteSpace($progId)) { $progId = $DEFAULT_PROGID }
    Remove-KeyIfOurs "$classes\$progId\ShellEx\$PREVIEW_IID" @($MDZ_CLSID)
    Remove-KeyIfOurs "$classes\$progId\ShellEx\$THUMB_IID" @($THUMB_CLSID)
    $ours = "$classes\$DEFAULT_PROGID"
    if ((Get-ItemProperty -Path $ours -Name 'TypeOverlay' -ErrorAction SilentlyContinue) -and $PSCmdlet.ShouldProcess($ours, 'Remove TypeOverlay')) {
        Remove-ItemProperty -Path $ours -Name 'TypeOverlay'
    }
    $icon = Get-Default "$classes\$progId\DefaultIcon"
    if ($icon -like '*mdz.WinPrev*' -or $icon -like '*mdzip-mark*') { Remove-Key "$classes\$progId\DefaultIcon" }
}

# Markdown: restore what install.ps1 replaced
foreach ($ext in $MD_EXTENSIONS) {
    $shellExKey = "$classes\$ext\ShellEx\$PREVIEW_IID"
    if ((Get-Default $shellExKey) -ne $MD_CLSID) { continue }
    $saved = Get-ItemProperty -Path $backup -Name $ext -ErrorAction SilentlyContinue
    $previous = if ($saved) { $saved.$ext } else { $null }
    if ($previous) {
        if ($PSCmdlet.ShouldProcess($shellExKey, "Restore $previous")) {
            Set-ItemProperty -Path $shellExKey -Name '(Default)' -Value $previous
            Remove-ItemProperty -Path $backup -Name $ext
            Write-Host "Restored $ext preview handler $previous"
        }
    }
    else {
        Remove-Key $shellExKey
    }
}
if ((Test-Path $backup) -and -not (Get-Item $backup).Property) { Remove-Key "Registry::$hive\Software\MDZip\WinPrev" }

# Per-user installs may leave empty ShellEx / extension keys behind
if ($CurrentUser) {
    foreach ($ext in @('.mdz') + $MD_EXTENSIONS) {
        foreach ($key in "$classes\$ext\ShellEx", "$classes\$ext") {
            if ((Test-Path $key) -and -not (Get-ChildItem $key) -and -not (Get-Item $key).Property) { Remove-Key $key }
        }
    }
}

# COM classes and AppID
Remove-Key "$classes\CLSID\$MDZ_CLSID"
Remove-Key "$classes\CLSID\$MD_CLSID"
Remove-Key "$classes\CLSID\$THUMB_CLSID"
# Our own AppIDs, one per class (per-user installs use Windows' preview-host AppID, which stays)
Remove-Key "$classes\AppID\$MDZ_CLSID"
Remove-Key "$classes\AppID\$MD_CLSID"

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

Write-Host "`nUninstall complete." -ForegroundColor Green
