Send-Probe 'devices' {
    $fields = @('PNPDeviceID','Name','PNPClass','Manufacturer','Present','ConfigManagerErrorCode')
    Get-CimInstance -ClassName Win32_PnPEntity -OperationTimeoutSec 4 -Property $fields |
        Where-Object { $null -ne $_.PNPDeviceID -and $_.Present -ne $false } |
        Select-Object -First 2049 -Property $fields
}
Send-Probe 'drivers' {
    $fields = @('DeviceID','DriverVersion','DriverDate','DriverProviderName','IsSigned','Signer')
    Get-CimInstance -ClassName Win32_PnPSignedDriver -OperationTimeoutSec 5 -Property $fields |
        Select-Object -First 2049 DeviceID,DriverVersion,@{n='Date';e={if ($_.DriverDate) { $_.DriverDate.ToString('yyyy-MM-dd') }}},DriverProviderName,IsSigned,Signer
}
