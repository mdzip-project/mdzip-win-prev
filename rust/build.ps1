<#
.SYNOPSIS
    Builds (or tests) the Rust preview handler with Rust's GNU toolchain,
    installing it with rustup if it's missing.

.DESCRIPTION
    Puts the toolchain's own dlltool on PATH (the windows crate's build needs
    it), links with the toolchain's own MinGW files even where another MinGW
    is installed, and runs cargo. Any arguments go to cargo; the default is a release build.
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
    # The GNU toolchain brings its own linker, so no Visual Studio is needed.
    # It's named here rather than in a rust-toolchain.toml: newer rustup
    # releases refuse a target tuple in a toolchain file's channel.
    $toolchain = 'stable-x86_64-pc-windows-gnu'
    if (-not ((rustup toolchain list) -match "^$([regex]::Escape($toolchain))\b")) {
        rustup toolchain install $toolchain --profile minimal --no-self-update
        if ($LASTEXITCODE) { exit $LASTEXITCODE }
    }
    $sysroot = (rustc "+$toolchain" --print sysroot).Trim()
    $env:PATH = "$sysroot\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;$env:PATH"
    # Always link with the toolchain's own MinGW files. Left to guess, rustc
    # uses a system MinGW's when it finds one (GitHub's Windows runners have
    # one), and the link then fails with "cannot find crt2.o".
    $env:RUSTFLAGS = "$env:RUSTFLAGS -C link-self-contained=yes".Trim()
    $cargoArgs = if ($args.Count) { @($args) } else { @('build', '--release') }
    cargo "+$toolchain" @($cargoArgs)
    exit $LASTEXITCODE
}
finally {
    Pop-Location
}
