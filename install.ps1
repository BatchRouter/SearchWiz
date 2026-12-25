# Install SearchWiz for the current user on Windows.
#
#   irm https://batchrouter.github.io/SearchWiz/install.ps1 | iex
#
# To pin a release or show the setup wizard, run the same script as a script block:
#
#   & ([scriptblock]::Create((irm https://batchrouter.github.io/SearchWiz/install.ps1))) -Version v0.3.0 -Interactive
#
# `irm | iex` cannot pass parameters, so SEARCHWIZ_VERSION=vX.Y.Z and SEARCHWIZ_INTERACTIVE=1
# work as fallbacks. A downloaded copy runs with:
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1 [-Version vX.Y.Z] [-Interactive]
#
# The setup EXE is checked against the release's SHA-256 manifest before it runs.

# A child scope keeps preference changes out of the caller's session under `iex`.
& {
    [CmdletBinding()]
    param(
        [string] $Version,
        [switch] $Interactive
    )

    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    if (-not $PSBoundParameters.ContainsKey('Version')) { $Version = $env:SEARCHWIZ_VERSION }
    if (-not $PSBoundParameters.ContainsKey('Interactive')) { $Interactive = $env:SEARCHWIZ_INTERACTIVE -eq '1' }
    if ($Version -and $Version -cnotmatch '^v[0-9]+\.[0-9]+\.[0-9]+$') {
        throw "Use a release tag in vX.Y.Z format, such as v0.3.0. Got: $Version"
    }

    $architecture = $env:PROCESSOR_ARCHITEW6432
    if (-not $architecture) { $architecture = $env:PROCESSOR_ARCHITECTURE }
    $asset = switch ($architecture) {
        'AMD64' { 'searchwiz-windows-x64-setup.exe' }
        'ARM64' { 'searchwiz-windows-arm64-setup.exe' }
        default { throw 'SearchWiz needs a 64-bit Windows.' }
    }

    # Windows PowerShell 5.1 may not offer TLS 1.2 by default; GitHub requires it.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $base = 'https://github.com/BatchRouter/SearchWiz/releases'
    $source = if ($Version) { "$base/download/$Version" } else { "$base/latest/download" }
    # Use FullName: on Windows PowerShell 5.1 a DirectoryInfo converts to its bare folder name.
    $scratchDir = [IO.Directory]::CreateDirectory((Join-Path ([IO.Path]::GetTempPath()) "searchwiz-$([Guid]::NewGuid())"))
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
            throw 'The downloaded setup is damaged: its SHA-256 is not in the list of the release. Nothing was installed.'
        }
        Unblock-File -LiteralPath $installer

        if ($Interactive) {
            $process = Start-Process -FilePath $installer -Wait -PassThru
        } else {
            $process = Start-Process -FilePath $installer -ArgumentList @(
                '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
            ) -WindowStyle Hidden -Wait -PassThru
        }
        if ($process.ExitCode -ne 0) { throw "SearchWiz setup exited with status $($process.ExitCode)." }

        $uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{FC613F00-6C59-4575-8CEC-157B9C1D8964}_is1'
        $installDir = (Get-ItemProperty -LiteralPath $uninstallKey -Name InstallLocation -ErrorAction SilentlyContinue).InstallLocation
        if (-not $installDir) { $installDir = Join-Path $env:LOCALAPPDATA 'Programs\SearchWiz' }
        $installDir = $installDir.TrimEnd('\')
        if (Test-Path -LiteralPath $installDir -PathType Container) {
            Get-ChildItem -LiteralPath $installDir -File | Unblock-File
        }
        # Setup adds the folder to the user PATH; make it usable in this session too.
        if (($env:Path -split ';') -notcontains $installDir -and
            (Test-Path -LiteralPath (Join-Path $installDir 'searchwiz-cli.exe') -PathType Leaf)) {
            $env:Path = (@($env:Path, $installDir) | Where-Object { $_ }) -join ';'
        }
        Write-Output 'SearchWiz is installed and in the Start menu. Try srw --help or open a new terminal to refresh your PATH.'
    } finally {
        $scratchDir.Delete($true)
    }
} @args
