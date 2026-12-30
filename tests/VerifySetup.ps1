param(
    [Parameter(Mandatory=$true)][string]$Setup,
    [Parameter(Mandatory=$true)][string]$TestDirectory
)
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path -LiteralPath $Setup).Path
$path = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($TestDirectory)
if (Test-Path -LiteralPath $path) { throw 'Use a fresh folder for the installation test.' }
$place = [System.IO.Directory]::CreateDirectory($path).FullName
$bundle = Join-Path $place 'StaticalBuilder.bundle'

function Invoke-SetupTrial([string[]]$Switches, [int]$Expected) {
    $options = @('--silent','--target',('"' + $place + '"')) + $Switches
    $process = Start-Process -FilePath $exe -ArgumentList $options -WindowStyle Hidden -PassThru -Wait
    if ($process.ExitCode -ne $Expected) { throw "Unexpected installer exit $($process.ExitCode), expected $Expected" }
}

function Test-BuilderInstalledFiles {
    $names = @()
    foreach ($line in (Get-Content -LiteralPath (Join-Path $bundle 'SHA256SUMS.txt'))) {
        $relative = $line.Substring(66)
        if ($relative.Contains('..') -or [IO.Path]::IsPathRooted($relative)) { throw 'Invalid relative path.' }
        $dest = Join-Path $bundle $relative
        if ((Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash -ne $line.Substring(0,64)) {
            throw "File differs from package $relative"
        }
        $names += $relative
    }
    if ((Get-ChildItem -LiteralPath $bundle -Recurse -File).Count -ne $names.Count+1) {throw 'Unexpected files'}
    Write-Output "$($names.Count) installed files match the embedded manifest."
}

# A legacy bundle with a sentinel represents an unrelated installation in this throwaway directory.
$legacy = [IO.Directory]::CreateDirectory((Join-Path $place 'ExtremeCAD.Structure.bundle')).FullName
$other = Join-Path $legacy 'test-sentinel.txt'
[IO.File]::WriteAllText($other, 'do not touch')
Invoke-SetupTrial -Switches @() -Expected 0
Test-BuilderInstalledFiles
Invoke-SetupTrial -Switches @() -Expected 0
Test-BuilderInstalledFiles
$foreign = Join-Path $bundle 'test-user-file.txt'
[System.IO.File]::WriteAllText($foreign,'keep me')
Invoke-SetupTrial -Switches @('--uninstall') -Expected 1
if ([IO.File]::ReadAllText($foreign) -ne 'keep me') { throw 'Unmanaged file lost.' }
Write-Output 'Removal with a foreign file refused.'
Remove-Item -LiteralPath $foreign
Invoke-SetupTrial -Switches @('--uninstall') -Expected 0
if (Test-Path -LiteralPath $bundle) { throw 'Removal failed.' }
if ([IO.File]::ReadAllText($other) -ne 'do not touch') {throw 'The other product was touched.'}
Write-Output 'Uninstalled from the test location. The separate legacy directory was unchanged.'
Invoke-SetupTrial -Switches @() -Expected 0
Test-BuilderInstalledFiles
Write-Output 'The test copy is ready for isolated host verification.'
