$ErrorActionPreference = 'Stop'
$runtime = Join-Path $PSScriptRoot '../src-tauri/hwmon'
$sidecar = Join-Path $runtime 'aurora-hwmon.exe'
foreach ($component in 'hostfxr.dll', 'hostpolicy.dll', 'coreclr.dll', 'System.Private.CoreLib.dll') {
    if (!(Test-Path -LiteralPath (Join-Path $runtime $component) -PathType Leaf)) {
        throw "Missing bundled .NET component: $component"
    }
}
$startInfo = [Diagnostics.ProcessStartInfo]::new($sidecar)
$startInfo.UseShellExecute = $false
$startInfo.CreateNoWindow = $true
$startInfo.RedirectStandardInput = $true
$startInfo.RedirectStandardOutput = $true
$startInfo.RedirectStandardError = $true
$startInfo.Environment['DOTNET_ROOT_X64'] = Join-Path $runtime 'nonexistent-system-runtime'

$process = [Diagnostics.Process]::Start($startInfo)
try {
    $stderr = $process.StandardError.ReadToEndAsync()
    $firstLine = $process.StandardOutput.ReadLineAsync().WaitAsync([TimeSpan]::FromSeconds(15)).GetAwaiter().GetResult()
    if ([string]::IsNullOrWhiteSpace($firstLine)) {
        $null = $stderr.WaitAsync([TimeSpan]::FromSeconds(3)).GetAwaiter().GetResult()
        throw "Hardware sidecar exited without a snapshot (exit code $($process.ExitCode))"
    }
    $snapshot = ConvertFrom-Json -InputObject $firstLine -AsHashtable
    if ($snapshot.timestamp_ms -le 0 -or !$snapshot.ContainsKey('cpu') -or !$snapshot.ContainsKey('gpus')) {
        throw 'Hardware sidecar did not emit the expected protocol'
    }
    $secondLine = $process.StandardOutput.ReadLineAsync().WaitAsync([TimeSpan]::FromSeconds(10)).GetAwaiter().GetResult()
    $secondSnapshot = ConvertFrom-Json -InputObject $secondLine -AsHashtable
    if (!$secondSnapshot.sidecar_online -or $secondSnapshot.timestamp_ms -le $snapshot.timestamp_ms) {
        throw 'Hardware sidecar stopped emitting fresh snapshots'
    }
    $process.StandardInput.Close()
    if (!$process.WaitForExit(6000) -or $process.ExitCode -ne 0) {
        throw 'Hardware sidecar did not exit cleanly after stdin closed'
    }
    Write-Output 'Hardware sidecar emitted a snapshot and exited cleanly'
} finally {
    if (!$process.HasExited) {
        $process.Kill()
        $process.WaitForExit()
    }
    $process.Dispose()
}
