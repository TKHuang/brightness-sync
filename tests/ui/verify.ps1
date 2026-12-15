$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..\..')
try {
    cargo build --locked --features rune/devtools
    if ($LASTEXITCODE) { throw 'UI build failed' }

    $exe = '.\target\debug\brightness-sync.exe'
    # The pair and empty scenes use synthetic monitors and never press Apply.
    & $exe --settings --scene pair --script tests/ui/adjust.json --at 0.8 --scale 1 --snap target/pair.png --tree target/pair.json
    if ($LASTEXITCODE) { throw 'Could not render the adjustment sequence' }
    $tree = Get-Content target/pair.json -Raw -Encoding UTF8
    $version = (Get-Item $exe).VersionInfo.ProductVersion
    if (!$version) { throw 'Missing EXE version' }
    foreach ($expected in "v$version", '+45%', '100% target', 'Unsaved changes') {
        if (!$tree.Contains($expected)) { throw "Missing $expected in the rendered tree" }
    }
    if ($tree -notmatch '(?s)"key": "Start with Windows"[^}]*"checked"') {
        throw 'The startup switch did not toggle'
    }

    & $exe --settings --scene empty --size 460x420 --scale 1 --snap target/no-displays.png --tree target/no-displays.json
    if ($LASTEXITCODE) { throw 'Could not render the empty state' }
    $tree = Get-Content target/no-displays.json -Raw -Encoding UTF8
    if (!$tree.Contains('No displays found') -or !$tree.Contains('Save & Hide')) {
        throw 'Missing empty state or footer'
    }
    Write-Output 'Rune UI checks passed.'
} finally {
    Pop-Location
}
