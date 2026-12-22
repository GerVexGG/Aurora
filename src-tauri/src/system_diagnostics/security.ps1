Send-Probe 'secure_boot' {
    Import-Module (Join-Path $PSHOME 'Modules\SecureBoot\SecureBoot.psd1') -ErrorAction Stop
    @{Enabled=[bool](Confirm-SecureBootUEFI -ErrorAction Stop)}
}
Send-Probe 'device_guard' {
    $fields = @('VirtualizationBasedSecurityStatus','SecurityServicesRunning','SecurityServicesConfigured','AvailableSecurityProperties','CodeIntegrityPolicyEnforcementStatus','UsermodeCodeIntegrityPolicyEnforcementStatus')
    Get-CimInstance -Namespace root\Microsoft\Windows\DeviceGuard -ClassName Win32_DeviceGuard -OperationTimeoutSec 3 -Property $fields |
        Select-Object -First 1 -Property $fields
}
Send-Probe 'firewall' {
    Import-Module (Join-Path $PSHOME 'Modules\NetSecurity\NetSecurity.psd1') -ErrorAction Stop
    Get-NetFirewallProfile -PolicyStore ActiveStore -ErrorAction Stop |
        Select-Object -First 8 Name,@{n='EnabledState';e={[string]$_.Enabled}}
}
Send-Probe 'antivirus' {
    Get-CimInstance -Namespace root\SecurityCenter2 -ClassName AntiVirusProduct -OperationTimeoutSec 3 -Property displayName |
        Select-Object -First 32 displayName
}
Send-Probe 'bitlocker' {
    Get-CimInstance -Namespace root\CIMV2\Security\MicrosoftVolumeEncryption -ClassName Win32_EncryptableVolume -OperationTimeoutSec 3 -Property DriveLetter,ProtectionStatus |
        Where-Object { [string]$_.DriveLetter -match '^[A-Za-z]:$' } |
        Select-Object -First 26 DriveLetter,ProtectionStatus
}
Send-Probe 'tpm_ready' {
    $tpm = Get-CimInstance -Namespace root\CIMV2\Security\MicrosoftTpm -ClassName Win32_Tpm -OperationTimeoutSec 3 -Property SpecVersion,IsEnabled_InitialValue,IsActivated_InitialValue |
        Select-Object -First 1
    if ($null -ne $tpm) {
        $result = Invoke-CimMethod -InputObject $tpm -MethodName IsReady -OperationTimeoutSec 3
        if ($result.ReturnValue -eq 0) { @{Ready=[bool]$result.IsReady} }
    }
}
