Send-Probe 'media' {
    $fields = @('FriendlyName','MediaType','Size')
    Get-CimInstance -Namespace root\Microsoft\Windows\Storage -ClassName MSFT_PhysicalDisk -OperationTimeoutSec 3 -Property $fields |
        Select-Object -First 65 -Property $fields
}
