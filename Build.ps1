[CmdletBinding()]
param(
    [string] $OutputDirectory,
    [string] $RustDll,
    [string] $ManagedRoot,
    [string] $AcadR25Dir = $env:AcadR25Dir,
    [string] $AcadR26Dir = $env:AcadR26Dir
)
$ErrorActionPreference = 'Stop'
$env:DOTNET_NOLOGO = '1'
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'

function Get-BuilderPath([string] $Value) {
    $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Value)
}
function Invoke-BuilderDotNet([string[]] $Values) {
    & dotnet @Values
    if ($LASTEXITCODE -ne 0) { throw "dotnet exited with $LASTEXITCODE." }
}
function New-BuilderFolder([string] $Name) {
    [System.IO.Directory]::CreateDirectory($Name).FullName
}

$plugin = Join-Path $PSScriptRoot 'autocad'
$engine = Join-Path $PSScriptRoot 'engine'
if (!$OutputDirectory) { $OutputDirectory = Join-Path $PSScriptRoot ('out\' + (Get-Date -Format 'yyyyMMdd-HHmmss')) }
$out = Get-BuilderPath $OutputDirectory
if ((Test-Path -LiteralPath $out) -and (Get-ChildItem -LiteralPath $out -Force | Select-Object -First 1)) {
    throw "Choose an empty output directory. Existing files were not changed."
}
$out = New-BuilderFolder $out
if ($AcadR25Dir) { $env:AcadR25Dir = Get-BuilderPath $AcadR25Dir }
if ($AcadR26Dir) { $env:AcadR26Dir = Get-BuilderPath $AcadR26Dir }

if (!$RustDll) {
    Push-Location -LiteralPath $engine
    try {
        $env:CARGO_TARGET_DIR = Join-Path $out 'cargo'
        & cargo build --release --locked -p statical_builder_core
        if ($LASTEXITCODE -ne 0) { throw 'Rust build failed.' }
        $RustDll = Join-Path $env:CARGO_TARGET_DIR 'release\statical_builder_core.dll'
    }
    finally { Pop-Location }
}
$native = (Resolve-Path -LiteralPath $RustDll).Path
$precompiled = [bool]$ManagedRoot
if (!$precompiled) { $ManagedRoot = Join-Path $out 'managed' }
$managed = Get-BuilderPath $ManagedRoot
$bundle = New-BuilderFolder (Join-Path $out 'StaticalBuilder.bundle')
$contents = New-BuilderFolder (Join-Path $bundle 'Contents')
Copy-Item -LiteralPath (Join-Path $plugin 'PackageContents.xml') -Destination $bundle
Copy-Item -LiteralPath $native -Destination (Join-Path $contents 'statical_builder_core.dll')
foreach ($series in 22,23,24,25,26) {
    $framework = if ($series -eq 26) {'net10.0-windows'} elseif ($series -eq 25) {'net8.0-windows'} else {'net48'}
    $artifacts = Join-Path $managed "R$series"
    if (!$precompiled) {
        $arguments = @('build', (Join-Path $plugin 'StaticalBuilder.UI\StaticalBuilder.UI.csproj'),
            '-c','Release','-f',$framework,"-p:TargetFrameworks=$framework",'--artifacts-path',$artifacts)
        if ($series -lt 25) { $arguments += "-p:AcadFx=$series.0.0" }
        Invoke-BuilderDotNet $arguments
    }
    $destination = New-BuilderFolder (Join-Path $contents "R$series")
    foreach ($assembly in 'StaticalBuilder','StaticalBuilder.UI') {
        $location = Join-Path $artifacts "bin\$assembly\release_$framework"
        Copy-Item -LiteralPath (Join-Path $location "$assembly.dll") -Destination $destination
    }
    if ($series -lt 25) {
        foreach ($extra in 'Microsoft.Bcl.AsyncInterfaces','System.Buffers','System.Memory','System.Numerics.Vectors',
            'System.Runtime.CompilerServices.Unsafe','System.Text.Encodings.Web','System.Text.Json',
            'System.Threading.Tasks.Extensions','System.ValueTuple') {
            Copy-Item -LiteralPath (Join-Path $location "$extra.dll") -Destination $destination
        }
    }
}

$licenses = New-BuilderFolder (Join-Path $bundle 'Licenses')
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'LICENSE') -Destination (Join-Path $licenses 'GPL-3.0.txt')
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'NOTICE.md') -Destination $bundle
foreach ($item in 'opencadcodec','opencadgraph','opencadkernel','opencadkernel\crates\opencadkernel-constraints') {
    $name = Split-Path -Leaf $item
    Copy-Item -LiteralPath (Join-Path $engine "vendor\$item\LICENSE") -Destination (Join-Path $licenses "$name.txt")
}
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'ThirdParty') -Destination $licenses -Recurse

$testOutput = Join-Path $out 'test-build'
Invoke-BuilderDotNet @('build', (Join-Path $PSScriptRoot 'tests\BuilderChecks\BuilderChecks.csproj'),
    '-c','Release','--artifacts-path',$testOutput)
Invoke-BuilderDotNet @((Join-Path $testOutput 'bin\BuilderChecks\release\BuilderChecks.dll'),$bundle)

$items = Get-ChildItem -LiteralPath $bundle -Recurse -File | Sort-Object FullName
$entries = foreach ($file in $items) {
    $rel = $file.FullName.Substring($bundle.Length + 1).Replace('\','/')
    (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash + '  ' + $rel
}
[System.IO.File]::WriteAllLines((Join-Path $bundle 'SHA256SUMS.txt'),[string[]]$entries,[System.Text.UTF8Encoding]::new($false))
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$payload = Join-Path $out 'payload.zip'
$portable = Join-Path $out 'XMindWorks-Statical-AutoCAD-1.2.0.zip'
[System.IO.Compression.ZipFile]::CreateFromDirectory($bundle,$payload,[System.IO.Compression.CompressionLevel]::Optimal,$false)
[System.IO.Compression.ZipFile]::CreateFromDirectory($bundle,$portable,[System.IO.Compression.CompressionLevel]::Optimal,$true)
$setupBuild = Join-Path $out 'setup-build'
$icon = Join-Path $plugin 'StaticalBuilder.Setup\StaticalBuilder.ico'
Invoke-BuilderDotNet @('build', (Join-Path $plugin 'StaticalBuilder.Setup\StaticalBuilder.Setup.csproj'),
    '-c','Release','--artifacts-path',$setupBuild,"-p:BuilderPayload=$payload","-p:BuilderIcon=$icon",'-p:DebugType=none')
Copy-Item -LiteralPath (Join-Path $setupBuild 'bin\StaticalBuilder.Setup\release\XMindWorks-Statical-Setup.exe') -Destination (Join-Path $out 'XMindWorks-Statical-Setup-1.2.0.exe')
Write-Host "XMindWorks Statical ready in $out"
