$ErrorActionPreference = 'Stop'
$exitCode = 1
$timedOut = $false
$stdout = [IO.MemoryStream]::new()
$stderr = [IO.MemoryStream]::new()
$truncated = @($false, $false)
$process = $null
$directory = $null
$scriptPath = $null

try {
    $source = [IO.File]::OpenRead($inputPath)
    try {
        if ($source.Length -ne $expectedLength) { throw 'The script size changed before launch.' }
        $bytes = [byte[]]::new($expectedLength)
        $offset = 0
        while ($offset -lt $bytes.Length) {
            $read = $source.Read($bytes, $offset, $bytes.Length - $offset)
            if ($read -eq 0) { throw 'The script ended early.' }
            $offset += $read
        }
        if ($source.ReadByte() -ne -1) { throw 'The script size changed before launch.' }
    } finally { $source.Dispose() }
    $hasher = [Security.Cryptography.SHA256]::Create()
    try { $actual = [BitConverter]::ToString($hasher.ComputeHash($bytes)).Replace('-', '') }
    finally { $hasher.Dispose() }
    if ($actual -ne $expectedHash) {
        throw 'The script changed before the elevation was approved.'
    }

    # The trusted parent comes from a Windows known folder, not a profile setting.
    # Assign the administrator group as owner when creating the directory and file.
    $admin = [Security.Principal.SecurityIdentifier]::new($ownerSid)
    $system = [Security.Principal.SecurityIdentifier]::new('S-1-5-18')
    $acl = [Security.AccessControl.DirectorySecurity]::new()
    $acl.SetAccessRuleProtection($true, $false)
    $acl.SetOwner($admin)
    foreach ($sid in @($admin, $system)) {
        $rule = [Security.AccessControl.FileSystemAccessRule]::new(
            $sid, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')
        $acl.AddAccessRule($rule)
    }
    $candidate = [IO.Path]::Combine($trustedParent, 'AURORA-Script-' + [Guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($candidate, $acl)
    $directory = $candidate
    $scriptPath = [IO.Path]::Combine($directory, 'script.' + $extension)
    $fileAcl = [Security.AccessControl.FileSecurity]::new()
    $fileAcl.SetAccessRuleProtection($true, $false)
    $fileAcl.SetOwner($admin)
    foreach ($sid in @($admin, $system)) {
        $rule = [Security.AccessControl.FileSystemAccessRule]::new($sid, 'FullControl', 'Allow')
        $fileAcl.AddAccessRule($rule)
    }
    $file = [IO.FileStream]::new(
        $scriptPath, [IO.FileMode]::CreateNew, [Security.AccessControl.FileSystemRights]::WriteData,
        [IO.FileShare]::None, 4096, [IO.FileOptions]::None, $fileAcl)
    try { $file.Write($bytes, 0, $bytes.Length) }
    finally { $file.Dispose() }

    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.FileName = $interpreter
    $info.WorkingDirectory = $directory
    $info.Arguments = switch ($extension) {
        'cmd' { '/d /s /c ""' + $scriptPath + '""' }
        'vbs' { '//NoLogo //U "' + $scriptPath + '"' }
        default { '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + $scriptPath + '"' }
    }
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $process = [Diagnostics.Process]::Start($info)
    $streams = @($process.StandardOutput.BaseStream, $process.StandardError.BaseStream)
    $buffers = @([byte[]]::new(4096), [byte[]]::new(4096))
    $captures = @($stdout, $stderr)
    $reads = @($null, $null)
    for ($i = 0; $i -lt 2; $i++) { $reads[$i] = $streams[$i].ReadAsync($buffers[$i], 0, 4096) }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $exitObservedAt = $null
    while ($true) {
        for ($i = 0; $i -lt 2; $i++) {
            $read = $reads[$i]
            if ($null -eq $read -or -not $read.IsCompleted) { continue }
            $count = $read.GetAwaiter().GetResult()
            if ($count -eq 0) { $reads[$i] = $null; continue }
            $take = [int][Math]::Min($count, $captureLimit - $captures[$i].Length)
            if ($take -gt 0) { $captures[$i].Write($buffers[$i], 0, $take) }
            if ($count -gt $take) { $truncated[$i] = $true }
            $reads[$i] = $streams[$i].ReadAsync($buffers[$i], 0, 4096)
        }
        if ($process.HasExited) {
            $exitCode = $process.ExitCode
            if ($null -eq $exitObservedAt) { $exitObservedAt = $clock.ElapsedMilliseconds }
            if (($null -eq $reads[0] -and $null -eq $reads[1]) -or $clock.ElapsedMilliseconds - $exitObservedAt -ge 700) {
                for ($i = 0; $i -lt 2; $i++) { if ($null -ne $reads[$i]) { $truncated[$i] = $true } }
                break
            }
        } elseif ($clock.ElapsedMilliseconds -ge $timeoutMs) {
            $timedOut = $true
            $exitCode = 124
            break
        }
        if (($null -eq $reads[0] -or -not $reads[0].IsCompleted) -and
            ($null -eq $reads[1] -or -not $reads[1].IsCompleted)) { [Threading.Thread]::Sleep(6) }
    }
} catch {
    $failed = [Text.Encoding]::UTF8.GetBytes($_.Exception.Message)
    $take = [int][Math]::Min($failed.Length, $captureLimit - $stderr.Length)
    $stderr.Write($failed, 0, $take)
    $truncated[1] = $truncated[1] -or ($take -lt $failed.Length)
} finally {
    if ($null -ne $process) {
        try {
            if (-not $process.HasExited) {
                $stop = [Diagnostics.ProcessStartInfo]::new($taskkill)
                $stop.UseShellExecute = $false
                $stop.CreateNoWindow = $true
                $stop.Arguments = '/F /T /PID ' + $process.Id
                $killer = [Diagnostics.Process]::Start($stop)
                try { [void]$killer.WaitForExit(3000) } finally { $killer.Dispose() }
                if (-not $process.HasExited) { $process.Kill() }
            }
        } catch {}
        $process.Dispose()
    }
    if ($null -ne $scriptPath) { try { [IO.File]::Delete($scriptPath) } catch {} }
    if ($null -ne $directory) { try { [IO.Directory]::Delete($directory) } catch {} }

    # Send a bounded response through the local pipe. No privileged writes to user paths.
    $pipe = [IO.Pipes.NamedPipeClientStream]::new(
        '.', $resultPipe, [IO.Pipes.PipeDirection]::Out, [IO.Pipes.PipeOptions]::None,
        [Security.Principal.TokenImpersonationLevel]::Identification)
    try {
        $pipe.Connect(3000)
        $writer = [IO.StreamWriter]::new($pipe, [Text.UTF8Encoding]::new($false))
        $writer.WriteLine([string]$exitCode)
        $writer.WriteLine([string]$timedOut)
        $writer.WriteLine([string]$truncated[0])
        $writer.WriteLine([string]$truncated[1])
        $writer.WriteLine([Convert]::ToBase64String($stdout.ToArray()))
        $writer.WriteLine([Convert]::ToBase64String($stderr.ToArray()))
        $writer.Flush()
    } finally { $pipe.Dispose() }
}
exit $exitCode
