<#
.SYNOPSIS
    Builds (or tests) the Rust preview handler with Rust's GNU toolchain.

.DESCRIPTION
    Puts the toolchain's own dlltool on PATH (the windows crate's build needs
    it) and runs cargo. Any arguments go to cargo; the default is a release build.
    The DLL lands in rust\target\release\mdz_win_prev.dll.

.EXAMPLE
    .\rust\build.ps1

.EXAMPLE
    .\rust\build.ps1 test
#>
# Continue: cargo reports progress on stderr, which Windows PowerShell would treat as an error.
$ErrorActionPreference = 'Continue'
Push-Location $PSScriptRoot
try {
    $sysroot = (rustc --print sysroot).Trim()
    $env:PATH = "$sysroot\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;$env:PATH"
    $cargoArgs = if ($args.Count) { @($args) } else { @('build', '--release') }
    cargo @($cargoArgs)
    exit $LASTEXITCODE
}
finally {
    Pop-Location
}
