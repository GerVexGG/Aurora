Send-Probe 'hardware_ids' {
    Import-Module (Join-Path $PSHOME 'Modules\PnpDevice\PnpDevice.psd1') -ErrorAction Stop
    Get-PnpDeviceProperty -InstanceId $env:AURORA_DIAG_DEVICE -KeyName DEVPKEY_Device_HardwareIds -ErrorAction Stop |
        Where-Object { $_.InstanceId -eq $env:AURORA_DIAG_DEVICE } |
        ForEach-Object { $_.Data | Select-Object -First 32 }
}
