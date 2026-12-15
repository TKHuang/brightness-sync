# Build with Forge's experimental x64 Windows backend without changing the default Rust toolchain.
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
    & $forge rustc --locked --target-dir target/forge-dev -- '-Clinker=rust-lld.exe'
    if ($LASTEXITCODE -ne 0) { throw "Forge build failed ($LASTEXITCODE)" }
} finally {
    $env:RUSTUP_TOOLCHAIN = $oldToolchain
    $env:FORGE_EXPERIMENTAL_WINDOWS = $oldFlag
    Pop-Location
}
