Send-Probe 'os' {
    Get-CimInstance -ClassName Win32_OperatingSystem -OperationTimeoutSec 3 -Property Caption,Version,BuildNumber,OSArchitecture |
        Select-Object -First 1 Caption,Version,BuildNumber,OSArchitecture
}
Send-Probe 'cpu' {
    $fields = @('Name','Manufacturer','Architecture','NumberOfCores','NumberOfLogicalProcessors','L2CacheSize','L3CacheSize','MaxClockSpeed','VirtualizationFirmwareEnabled','VMMonitorModeExtensions','SecondLevelAddressTranslationExtensions')
    Get-CimInstance -ClassName Win32_Processor -OperationTimeoutSec 3 -Property $fields | Select-Object -First 16 -Property $fields
}
Send-Probe 'hypervisor' {
    Get-CimInstance -ClassName Win32_ComputerSystem -OperationTimeoutSec 3 -Property HypervisorPresent |
        Select-Object -First 1 HypervisorPresent
}
Send-Probe 'gpu' {
    $fields = @('Name','AdapterCompatibility','DriverVersion','DriverDate')
    Get-CimInstance -ClassName Win32_VideoController -OperationTimeoutSec 3 -Property $fields |
        Select-Object -First 33 Name,AdapterCompatibility,DriverVersion,@{n='Date';e={if ($_.DriverDate) { $_.DriverDate.ToString('yyyy-MM-dd') }}}
}
Send-Probe 'disks' {
    $fields = @('Number','FriendlyName','BusType','Size','FirmwareVersion','HealthStatus')
    Get-CimInstance -Namespace root\Microsoft\Windows\Storage -ClassName MSFT_Disk -OperationTimeoutSec 3 -Property $fields |
        Select-Object -First 65 -Property $fields
}
