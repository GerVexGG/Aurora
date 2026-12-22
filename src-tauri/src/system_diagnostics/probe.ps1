[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$WarningPreference = 'SilentlyContinue'
$InformationPreference = 'SilentlyContinue'
$PSModuleAutoLoadingPreference = 'None'
foreach ($moduleName in @('Microsoft.PowerShell.Utility','Microsoft.PowerShell.Management','CimCmdlets')) {
    Import-Module ([IO.Path]::Combine($PSHOME,'Modules',$moduleName,($moduleName + '.psd1'))) -ErrorAction SilentlyContinue
}

function Send-Probe([string]$Key, [scriptblock]$Read) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $rows = @()
    $state = 'ok'
    try {
        $rows = @(& $Read)
        if ($rows.Count -eq 0) { $state = 'no_rows' }
    } catch {
        $category = [string]$_.CategoryInfo.Category
        $statusCode = [string]$_.Exception.StatusCode
        $state = switch -Regex ("$category $statusCode") {
            'PermissionDenied|AccessDenied|SecurityError' { 'access_denied'; break }
            'OperationTimeout|TimedOut|Timeout' { 'timeout'; break }
            'ObjectNotFound|NotImplemented|InvalidClass|InvalidNamespace' { 'unsupported'; break }
            default { 'unavailable' }
        }
        $rows = @()
    }
    $payload = @{key=$Key;status=$state;rows=$rows;ms=$watch.ElapsedMilliseconds}
    [Console]::WriteLine((ConvertTo-Json -Compress -Depth 5 -InputObject $payload))
    [Console]::Out.Flush()
}
