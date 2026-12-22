Import-Module (Join-Path $PSHOME 'Modules\Microsoft.PowerShell.Diagnostics\Microsoft.PowerShell.Diagnostics.psd1') -ErrorAction Stop

function Read-Recent([string]$log, [string[]]$providers, [int[]]$ids) {
    $providerFilter = ($providers | ForEach-Object { "Provider[@Name='$_']" }) -join ' or '
    $idFilter = ($ids | ForEach-Object { "EventID=$_" }) -join ' or '
    $filter = "*[System[($providerFilter) and ($idFilter) and TimeCreated[timediff(@SystemTime) <= 86400000]]]"
    try {
        Get-WinEvent -LogName $log -FilterXPath $filter -MaxEvents 161 -ErrorAction Stop |
            Select-Object ProviderName,Id,Level,@{n='Time';e={$_.TimeCreated.ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ss.fffZ",[Globalization.CultureInfo]::InvariantCulture)}}
    } catch {
        if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound*') { throw }
        @{empty=$true}
    }
}
Send-Probe 'system_hardware' {
    Read-Recent 'System' @('Microsoft-Windows-WHEA-Logger','disk','stornvme','storahci','storport','Microsoft-Windows-StorPort','Microsoft-Windows-Kernel-Power') @(1,7,11,17,18,19,20,41,46,47,51,129,153,157)
}
Send-Probe 'system_scm' {
    Read-Recent 'System' @('Service Control Manager') @(7000,7001,7002,7003,7009,7011,7022,7023,7024,7031,7034)
}
Send-Probe 'application' {
    Read-Recent 'Application' @('Application Error','Windows Error Reporting') @(1000,1001)
}
Send-Probe 'code_integrity' {
    Read-Recent 'Microsoft-Windows-CodeIntegrity/Operational' @('Microsoft-Windows-CodeIntegrity') @(3033,3034,3076,3077)
}
