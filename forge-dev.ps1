# Build with Forge's experimental x64 Windows backend without changing the default Rust toolchain.
param([switch]$Release)

$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
$oldToolchain = $env:RUSTUP_TOOLCHAIN
$oldFlag = $env:FORGE_EXPERIMENTAL_WINDOWS
try {
    $env:RUSTUP_TOOLCHAIN = '1.100.1'
    $env:FORGE_EXPERIMENTAL_WINDOWS = '1'
    $forge = Join-Path $PSScriptRoot 'target\forge\bin\forge.exe'
    if (!(Test-Path -LiteralPath $forge)) {
        $forge = (Get-Command forge.exe -CommandType Application).Source
    }
    # MSVC link.exe rejects Forge's Rune unwind data with LNK1223.
    $flags = @('--locked', '--target-dir', 'target/forge-dev')
    if ($Release) {
        # Forge v0.2.1 fails register allocation in rune-headless at opt-level "z".
        $flags += @('--release', '--config', 'profile.release.package.rune-headless.opt-level=1')
    }
    & $forge rustc @flags -- '-Clinker=rust-lld.exe'
    if ($LASTEXITCODE -ne 0) { throw "Forge build failed ($LASTEXITCODE)" }
} finally {
    $env:RUSTUP_TOOLCHAIN = $oldToolchain
    $env:FORGE_EXPERIMENTAL_WINDOWS = $oldFlag
    Pop-Location
}
