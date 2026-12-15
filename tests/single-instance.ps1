# Run on a clean Windows runner without an existing Brightness Sync instance.
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'
$first = Start-Process -FilePath $Exe -PassThru -WindowStyle Hidden
try {
    Start-Sleep -Seconds 2
    if ($first.HasExited) { throw "First launch exited early ($($first.ExitCode))" }
    $second = Start-Process -FilePath $Exe -PassThru -WindowStyle Hidden
    try {
        if (!$second.WaitForExit(5000) -or $second.ExitCode -ne 0 -or $first.HasExited) {
            throw 'Expected only the original tray process to remain running'
        }
    } finally {
        if (!$second.HasExited) { $second.Kill(); $second.WaitForExit() }
    }
} finally {
    if (!$first.HasExited) { $first.Kill(); $first.WaitForExit() }
}
