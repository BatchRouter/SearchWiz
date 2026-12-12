[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Version,
    [Parameter(Mandatory)] [string] $BinaryDir,
    [Parameter(Mandatory)] [string] $NoticesDir,
    [Parameter(Mandatory)] [string] $OutputDir,
    [Parameter(Mandatory)] [string] $Compiler
)

$ErrorActionPreference = 'Stop'
$out = New-Item -ItemType Directory -Force -Path $OutputDir
$binaries = (Resolve-Path -LiteralPath $BinaryDir).Path
$notices = (Resolve-Path -LiteralPath $NoticesDir).Path
$license = Join-Path $PSScriptRoot '../../LICENSE'

& $Compiler "/DVersion=$Version" "/DBinaryDir=$binaries" "/DDistDir=$($out.FullName)" "/DNoticesDir=$notices" (Join-Path $PSScriptRoot 'setup.iss')
if ($LASTEXITCODE -ne 0) { throw "Inno Setup exited with status $LASTEXITCODE." }

# ZIP entry names preserve older portable launch commands.
$portableFiles = [ordered]@{
    'searchwiz.exe' = Join-Path $binaries 'searchwiz.exe'
    'searchwiz-cli.exe' = Join-Path $binaries 'searchwiz-cli.exe'
    'srw.exe' = Join-Path $binaries 'srw.exe'
    'findwiz.exe' = Join-Path $binaries 'searchwiz.exe'
    'findwiz-cli.exe' = Join-Path $binaries 'searchwiz-cli.exe'
    'fwz.exe' = Join-Path $binaries 'srw.exe'
    'LICENSE' = $license
    'NOTICE' = Join-Path $PSScriptRoot '../../NOTICE'
    'THIRD-PARTY-NOTICES.txt' = Join-Path $notices 'THIRD-PARTY-NOTICES.txt'
    'COPYRIGHT-library.html' = Join-Path $notices 'COPYRIGHT-library.html'
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
$destination = Join-Path $out 'searchwiz-windows-x64-portable.zip'
if (Test-Path -LiteralPath $destination) { Remove-Item -LiteralPath $destination }
$archive = [IO.Compression.ZipFile]::Open($destination, [IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($entry in $portableFiles.GetEnumerator()) {
        [void] [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $entry.Value, $entry.Key)
    }
} finally {
    $archive.Dispose()
}
