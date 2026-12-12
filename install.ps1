# Install FindWiz for the current user on Windows x64.
#
#   irm https://linkek.github.io/FindWiz/install.ps1 | iex
#
# To pin a release or show the setup wizard, run the same script as a script block:
#
#   & ([scriptblock]::Create((irm https://linkek.github.io/FindWiz/install.ps1))) -Version v0.2.2 -Interactive
#
# `irm | iex` cannot pass parameters, so FINDWIZ_VERSION=vX.Y.Z and FINDWIZ_INTERACTIVE=1
# work as fallbacks. A downloaded copy runs with:
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1 [-Version vX.Y.Z] [-Interactive]
#
# The setup EXE is checked against the release's SHA-256 manifest before it runs.

# A child scope keeps preference changes out of the caller's session under `iex`.
& {
    [CmdletBinding()]
    param(
        [string] $Version = $env:FINDWIZ_VERSION,
        [switch] $Interactive
    )

    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    if (-not $Interactive -and $env:FINDWIZ_INTERACTIVE -eq '1') { $Interactive = [switch] $true }
    if ($Version -and $Version -cnotmatch '^v[0-9]+\.[0-9]+\.[0-9]+$') {
        throw "Use a release tag in vX.Y.Z format, such as v0.2.2. Got: $Version"
    }

    $architecture = $env:PROCESSOR_ARCHITEW6432
    if (-not $architecture) { $architecture = $env:PROCESSOR_ARCHITECTURE }
    if ($architecture -ne 'AMD64') { throw 'This installer requires x64 Windows.' }

    # Windows PowerShell 5.1 may not offer TLS 1.2 by default; GitHub requires it.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $base = 'https://github.com/Linkek/FindWiz/releases'
    $source = if ($Version) { "$base/download/$Version" } else { "$base/latest/download" }
    $asset = 'findwiz-windows-x64-setup.exe'
    # Use FullName: on Windows PowerShell 5.1 a DirectoryInfo converts to its bare folder name.
    $scratchDir = [IO.Directory]::CreateDirectory((Join-Path ([IO.Path]::GetTempPath()) "findwiz-$([Guid]::NewGuid())"))
    $scratch = $scratchDir.FullName

    try {
        $installer = Join-Path $scratch $asset
        $manifest = Join-Path $scratch 'SHA256SUMS'
        Invoke-WebRequest -UseBasicParsing -Uri "$source/SHA256SUMS" -OutFile $manifest
        Invoke-WebRequest -UseBasicParsing -Uri "$source/$asset" -OutFile $installer

        $linePattern = '^([a-fA-F0-9]{64}) [ *]' + [regex]::Escape($asset) + '$'
        $assetHashes = @(
            foreach ($line in [IO.File]::ReadAllLines($manifest)) {
                if ($line -cmatch $linePattern) { $Matches[1] }
            }
        )
        if ($assetHashes.Count -ne 1 -or (Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash -ne $assetHashes[0]) {
            throw 'The downloaded FindWiz setup failed SHA-256 verification.'
        }
        Unblock-File -LiteralPath $installer

        if ($Interactive) {
            $process = Start-Process -FilePath $installer -Wait -PassThru
        } else {
            $process = Start-Process -FilePath $installer -ArgumentList @(
                '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
            ) -WindowStyle Hidden -Wait -PassThru
        }
        if ($process.ExitCode -ne 0) { throw "FindWiz setup exited with status $($process.ExitCode)." }

        $installDir = Join-Path $env:LOCALAPPDATA 'Programs\FindWiz'
        if (Test-Path -LiteralPath $installDir -PathType Container) {
            Get-ChildItem -LiteralPath $installDir -File | Unblock-File
        }
        # Setup adds the folder to the user PATH; make it usable in this session too.
        if (($env:Path -split ';') -notcontains $installDir -and
            (Test-Path -LiteralPath (Join-Path $installDir 'findwiz-cli.exe') -PathType Leaf)) {
            $env:Path = (@($env:Path, $installDir) | Where-Object { $_ }) -join ';'
        }
        # Releases before the fwz shortcut ship only findwiz-cli.exe.
        $command = if (Test-Path -LiteralPath (Join-Path $installDir 'fwz.exe') -PathType Leaf) { 'fwz' } else { 'findwiz-cli' }
        Write-Output "FindWiz is installed and in the Start menu. Try $command --help (open a new terminal if the command is not found)."
    } finally {
        $scratchDir.Delete($true)
    }
} @args
