Send-Probe 'pnp' {
    $present = 0
    $disabled = 0
    $missing = 0
    $other = 0
    $rows = 0
    $unknown = 0
    $capped = $false
    $fields = @('Present','ConfigManagerErrorCode')
    foreach ($row in Get-CimInstance -ClassName Win32_PnPEntity -OperationTimeoutSec 3 -Property $fields | Select-Object -First 2049) {
        if (++$rows -gt 2048) { $capped = $true; break }
        if ($null -eq $row.Present) { $unknown++; continue }
        if ($row.Present -eq $false) { continue }
        $present++
        if ($null -eq $row.ConfigManagerErrorCode) { $unknown++; continue }
        if ($row.ConfigManagerErrorCode -eq 22) { $disabled++ }
        elseif ($row.ConfigManagerErrorCode -eq 28) { $missing++ }
        elseif ($null -ne $row.ConfigManagerErrorCode -and $row.ConfigManagerErrorCode -ne 0) { $other++ }
    }
    @{Present=$present;Disabled=$disabled;Missing=$missing;Other=$other;Unknown=$unknown;Capped=$capped}
}
