param(
    [string] $Root = (Join-Path $PSScriptRoot '..'),
    [Parameter(Mandatory)] [string] $OutputPath
)

$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path -LiteralPath $Root).Path
$configuration = Get-Content -LiteralPath (Join-Path $Root 'src-tauri/tauri.conf.json') -Raw | ConvertFrom-Json
$release = Join-Path $Root 'src-tauri/target/x86_64-pc-windows-msvc/release'
$sidecar = Join-Path $release 'hwmon'
$published = Join-Path $Root 'src-tauri/hwmon'
$frontend = Join-Path $Root 'dist'

function Read-PeMachine([string] $Path) {
    $stream = [System.IO.File]::OpenRead($Path)
    $reader = [System.IO.BinaryReader]::new($stream)
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw 'Invalid PE DOS signature' }
        $stream.Position = 0x3c
        $stream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550) { throw 'Invalid PE signature' }
        return $reader.ReadUInt16()
    } finally { $reader.Dispose() }
}

function Read-Artifact($File, [string] $RelativePath, [string] $Origin, [string] $Role) {
    if (($File.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Unexpected reparse point in release inventory: $RelativePath"
    }
    $data = [ordered]@{
        path = $RelativePath
        bytes = $File.Length
        sha256 = (Get-FileHash -LiteralPath $File.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        origin = $Origin
        role = $Role
        authenticode = 'NotApplicable'
    }
    if ($File.Extension -in '.dll', '.exe') {
        $signature = Get-AuthenticodeSignature -LiteralPath $File.FullName
        $data.authenticode = $signature.Status.ToString()
        $data['publisherMetadata'] = $File.VersionInfo.CompanyName
        $data['signer'] = $signature.SignerCertificate?.Subject
        $data['timestampSigner'] = $signature.TimeStamperCertificate?.Subject
        $data['fileVersion'] = $File.VersionInfo.FileVersion
        $data['productVersion'] = $File.VersionInfo.ProductVersion
    }
    return $data
}

$expectedNames = @($configuration.bundle.resources | ForEach-Object { $_ -creplace '^hwmon/', '' })
$entries = @(Get-ChildItem -LiteralPath $sidecar -Force)
if ($expectedNames.Count -ne $entries.Count -or
    @(Compare-Object $expectedNames @($entries.Name) -CaseSensitive).Count -or
    @($entries | Where-Object { $_.PSIsContainer -or ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) }).Count) {
    throw 'Release Sidecar does not match the Tauri resource allowlist'
}

$main = Get-Item -LiteralPath (Join-Path $release 'aurora.exe')
$sidecarExe = Get-Item -LiteralPath (Join-Path $sidecar 'aurora-hwmon.exe')
foreach ($file in $main, $sidecarExe) {
    if ((Read-PeMachine $file.FullName) -ne 0x8664 -or
        ($file.VersionInfo.ProductVersion -split '\+')[0] -ne $configuration.version) {
        throw "Unexpected architecture or product version: $($file.Name)"
    }
}

$mainArtifact = Read-Artifact $main 'aurora.exe' 'Tauri and Rust production build' 'AURORA'
$runtimeArtifact = @(
    foreach ($file in $entries | Sort-Object Name) {
        $own = $file.Name -in 'aurora-hwmon.dll','aurora-hwmon.exe','aurora-hwmon.deps.json','aurora-hwmon.runtimeconfig.json'
        $artifact = if ($own) {
            Read-Artifact $file "hwmon/$($file.Name)" 'AURORA Sidecar project, .NET Release win-x64' 'AURORA'
        } else {
            Read-Artifact $file "hwmon/$($file.Name)" 'Locked NuGet dependency or .NET runtime pack' 'ThirdParty'
        }
        $stagingHash = (Get-FileHash -LiteralPath (Join-Path $published $file.Name)).Hash.ToLowerInvariant()
        if ($artifact.sha256 -ne $stagingHash) { throw "Sidecar copy differs: $($file.Name)" }
        $artifact
    }
)
$webArtifact = @(
    foreach ($file in Get-ChildItem -LiteralPath $frontend -File -Recurse -Force | Sort-Object FullName) {
        $relative = [IO.Path]::GetRelativePath($frontend,$file.FullName).Replace('\','/')
        if ($relative -cnotmatch '^(?:index\.html|assets/[A-Za-z0-9_.-]+\.(?:js|css|svg|webp))$') {
            throw "Unexpected Vite production resource: $relative"
        }
        if ($file.Extension -in '.js','.css' -and (Select-String -LiteralPath $file.FullName -SimpleMatch 'sourceMappingURL=' -Quiet)) {
            throw "Unexpected source map reference: $relative"
        }
        Read-Artifact $file $relative 'Vite production build, embedded in AURORA EXE' 'Frontend'
    }
)
if ('index.html' -cnotin $webArtifact.path -or !($webArtifact.path -cmatch '\.js$')) { throw 'Missing frontend entry' }
$runtime = Get-Content -LiteralPath (Join-Path $sidecar 'aurora-hwmon.runtimeconfig.json') -Raw | ConvertFrom-Json
if ($runtime.runtimeOptions.includedFrameworks.name -notcontains 'Microsoft.NETCore.App') { throw 'Missing self-contained runtime metadata' }
$runtimeBytes = ($runtimeArtifact.bytes | Measure-Object -Sum).Sum
$webBytes = ($webArtifact.bytes | Measure-Object -Sum).Sum
$inventory = [ordered]@{
    productVersion = $configuration.version
    appIdentifier = $configuration.identifier
    target = 'x86_64-pc-windows-msvc'
    ciCommit = $env:GITHUB_SHA
    ciRunId = $env:GITHUB_RUN_ID
    embeddedFrontendBytes = $webBytes
    externalSidecarBytes = $runtimeBytes
    unpackagedBytes = $mainArtifact.bytes + $runtimeBytes
    includedFrameworks = $runtime.runtimeOptions.includedFrameworks
    native = $mainArtifact
    sidecar = $runtimeArtifact
    frontend = $webArtifact
}
$inventory | ConvertTo-Json -Depth 7 | Set-Content -LiteralPath $OutputPath -Encoding utf8
Write-Output "Recorded release inventory for AURORA $($configuration.version)."
