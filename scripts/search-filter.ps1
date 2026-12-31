<#
.SYNOPSIS
    Installs, removes or shows the Windows Search filter for .mdz, for testing.

.DESCRIPTION
    Copies rust\target\release\mdz_win_search.dll to Program Files and registers
    it for everyone (HKLM): Windows runs filters in a process that can't see one
    user's settings. Install and Uninstall need an elevated PowerShell.

    -RestartSearch restarts the Windows Search service. Windows then indexes the
    .mdz files it already knew again; without it, that waits for the next restart.

    If another program has a filter for .mdz, Install stops and changes nothing,
    and Uninstall leaves it alone.

.EXAMPLE
    .\scripts\search-filter.ps1 Install -RestartSearch
#>
param(
    [ValidateSet('Install', 'Uninstall', 'Status')][string]$Action = 'Status',
    [string]$Dll = "$PSScriptRoot\..\rust\target\release\mdz_win_search.dll",
    [switch]$RestartSearch
)
$ErrorActionPreference = 'Stop'

# The filter's class (rust\search\src\filter.rs), and the persistent handler
# that ties it to the file type. Do not change them.
$filter = '{7C0F2E5B-4D36-4B0A-9E57-2A6D81C3F94E}'
$handler = '{A3D5E1C2-6B7F-4E08-8C19-5F20B4D7E63A}'
$filterInterface = '{89BCB740-6119-101A-BCB7-00DD010655AF}'
$classes = 'HKLM:\Software\Classes'
$type = "$classes\.mdz\PersistentHandler"
$folder = "$env:ProgramFiles\MDZip Search Filter"

function Get-Default($key) { if (Test-Path -LiteralPath $key) { (Get-Item -LiteralPath $key).GetValue('') } }
function Set-Default($key, $value) {
    # Only when it's missing: New-Item -Force empties a key that is already there.
    if (-not (Test-Path -LiteralPath $key)) { New-Item -Path $key -Force | Out-Null }
    Set-Item -LiteralPath $key -Value $value
}
function Stop-FilterHost {
    # The filter host may have the DLL loaded. Windows starts another when it needs one.
    Get-Process SearchFilterHost -ErrorAction SilentlyContinue |
        Where-Object { $_.Modules.FileName -contains "$folder\mdz_win_search.dll" } | Stop-Process -Force
}

$current = Get-Default $type
if ($Action -eq 'Status') {
    if ($current -eq $handler) { "Installed: $(Get-Default "$classes\CLSID\$filter\InprocServer32")" }
    elseif ($current) { "Another program's filter is set up for .mdz: $current" }
    else { 'Not installed.' }
    return
}

$me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'Run this in an elevated PowerShell.' }

if ($Action -eq 'Install') {
    if ($current -and $current -ne $handler) { throw "Another program's filter is set up for .mdz: $current" }
    New-Item -ItemType Directory -Force $folder | Out-Null
    Stop-FilterHost
    Copy-Item -LiteralPath $Dll -Destination "$folder\mdz_win_search.dll" -Force
    Set-Default "$classes\CLSID\$filter" 'MDZip Search Filter'
    Set-Default "$classes\CLSID\$filter\InprocServer32" "$folder\mdz_win_search.dll"
    Set-ItemProperty -LiteralPath "$classes\CLSID\$filter\InprocServer32" -Name ThreadingModel -Value Both
    Set-Default "$classes\CLSID\$handler" 'MDZip Persistent Handler'
    Set-Default "$classes\CLSID\$handler\PersistentAddinsRegistered\$filterInterface" $filter
    Set-Default $type $handler
    if ($RestartSearch) { Restart-Service WSearch -Force }
    "Installed: $folder\mdz_win_search.dll"
}
else {
    if ($current -eq $handler) { Remove-Item -LiteralPath $type -Recurse }
    foreach ($class in $filter, $handler) {
        if (Test-Path -LiteralPath "$classes\CLSID\$class") { Remove-Item -LiteralPath "$classes\CLSID\$class" -Recurse }
    }
    if ($RestartSearch) { Restart-Service WSearch -Force }
    Stop-FilterHost
    if (Test-Path -LiteralPath $folder) { Remove-Item -LiteralPath $folder -Recurse }
    'Removed.'
}
