[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Version,
    [Parameter(Mandatory)] [string] $OutputDir,
    [switch] $PortableOnly,
    [string] $PreviousSetup
)

$ErrorActionPreference = 'Stop'
$out = (Resolve-Path -LiteralPath $OutputDir).Path
$smoke = Join-Path $PSScriptRoot '../test-cli.py'
$newInstallDir = Join-Path $env:LOCALAPPDATA 'Programs/SearchWiz'
$oldInstallDir = Join-Path $env:LOCALAPPDATA 'Programs/FindWiz'
$installDir = if ($PreviousSetup) { $oldInstallDir } else { $newInstallDir }
$programs = [Environment]::GetFolderPath('Programs')
$shortcut = Join-Path $programs 'SearchWiz.lnk'
$oldShortcut = Join-Path $programs 'FindWiz.lnk'
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$runKey = 'HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run'
$appId = 'io.github.linkek.findwiz'
$scratch = [IO.Directory]::CreateTempSubdirectory('searchwiz-package-')
$installed = $false

function Assert-PackagedCli([string] $Directory) {
    foreach ($command in 'searchwiz-cli.exe', 'srw.exe', 'findwiz-cli.exe', 'fwz.exe') {
        & python $smoke (Join-Path $Directory $command) $Version
        if ($LASTEXITCODE -ne 0) { throw "Packaged $command smoke test failed." }
    }

    if ((Get-FileHash (Join-Path $Directory 'findwiz.exe')).Hash -ne (Get-FileHash (Join-Path $Directory 'searchwiz.exe')).Hash) {
        throw 'The packaged FindWiz launch path must open SearchWiz.'
    }
    $stream = [IO.File]::OpenRead((Join-Path $Directory 'searchwiz.exe'))
    $reader = [IO.BinaryReader]::new($stream)
    try {
        $stream.Position = 0x3c
        $pe = $reader.ReadInt32()
        $stream.Position = $pe
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'The packaged GUI must be an x64 Windows PE executable.'
        }
        $stream.Position = $pe + 24 + 68
        if ($reader.ReadUInt16() -ne 2) { throw 'The packaged desktop app must use the Windows GUI subsystem.' }
    } finally {
        $reader.Dispose()
    }
}

function Get-StartupState([string] $Action) {
    $result = & (Join-Path $installDir 'searchwiz-cli.exe') --json startup $Action
    if ($LASTEXITCODE -ne 0) { throw "Packaged CLI startup $Action failed." }
    return ($result | ConvertFrom-Json).enabled
}

try {
    Expand-Archive -LiteralPath (Join-Path $out 'searchwiz-windows-x64-portable.zip') -DestinationPath $scratch
    Assert-PackagedCli $scratch
    if ($PortableOnly) { return }
    if ((Test-Path -LiteralPath $newInstallDir) -or (Test-Path -LiteralPath $oldInstallDir) -or
        (Test-Path -LiteralPath $shortcut) -or (Test-Path -LiteralPath $oldShortcut) -or
        ($null -ne [Microsoft.Win32.Registry]::GetValue($runKey, $appId, $null))) {
        throw 'Run the installation smoke test in a disposable profile with no SearchWiz installation.'
    }

    $setup = Join-Path $out 'searchwiz-windows-x64-setup.exe'
    $arguments = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART')
    $installed = $true
    $expectedCommand = '"' + (Join-Path $installDir 'searchwiz.exe') + '" --background'
    if ($PreviousSetup) {
        $old = Start-Process -FilePath (Resolve-Path -LiteralPath $PreviousSetup).Path -ArgumentList $arguments -WindowStyle Hidden -Wait -PassThru
        if ($old.ExitCode -ne 0) { throw "Legacy setup exited with status $($old.ExitCode)." }
        $oldCli = Join-Path $installDir 'findwiz-cli.exe'
        & $oldCli startup enable
        if ($LASTEXITCODE -ne 0) { throw 'Could not register the legacy sign-in command.' }
        $oldStartup = '"' + (Join-Path $installDir 'findwiz.exe') + '" --background'
        if ([Microsoft.Win32.Registry]::GetValue($runKey, $appId, $null) -ne $oldStartup) {
            throw 'The legacy setup did not save its startup command.'
        }
        $fixture = New-Item -ItemType Directory -Path (Join-Path $scratch 'upgrade-fixture')
        $state = Join-Path $scratch 'upgrade-state'
        Set-Content -LiteralPath (Join-Path $fixture.FullName 'previous-index-fixture.txt') -Value 'FindWiz upgrade'
        & $oldCli --state-dir $state index $fixture.FullName
        if ($LASTEXITCODE -ne 0) { throw 'Could not create the upgrade index.' }
    }
    foreach ($attempt in 1, 2) {
        $process = Start-Process -FilePath $setup -ArgumentList $arguments -WindowStyle Hidden -Wait -PassThru
        if ($process.ExitCode -ne 0) { throw "Setup exited with status $($process.ExitCode)." }
        Assert-PackagedCli $installDir
        if (-not (Test-Path -LiteralPath $shortcut -PathType Leaf)) { throw 'The Start menu shortcut is missing.' }
        $wsh = New-Object -ComObject 'WScript.Shell'
        if ($wsh.CreateShortcut($shortcut).TargetPath -ne (Join-Path $installDir 'searchwiz.exe')) {
            throw 'The Start menu shortcut does not launch the installed SearchWiz.'
        }
        $pathEntries = [Environment]::GetEnvironmentVariable('Path', 'User') -split ';'
        if (@($pathEntries | Where-Object { $_ -eq $installDir }).Count -ne 1) {
            throw 'Setup must add a single SearchWiz entry to the current user PATH.'
        }
    }
    Write-Output 'Installed and reinstalled the current-user setup, Start menu link, and CLI PATH entry.'

    if ($PreviousSetup) {
        if (-not (Get-StartupState status) -or [Microsoft.Win32.Registry]::GetValue($runKey, $appId, $null) -ne $expectedCommand) {
            throw 'The upgrade must preserve and update the FindWiz sign-in entry.'
        }
        if ($wsh.CreateShortcut($oldShortcut).TargetPath -ne (Join-Path $installDir 'findwiz.exe')) {
            throw 'The existing Start menu shortcut must still launch the desktop app.'
        }
        $hits = & (Join-Path $installDir 'searchwiz-cli.exe') --state-dir $state --json search 'previous-index-fixture.txt'
        if ($LASTEXITCODE -ne 0 -or ($hits | ConvertFrom-Json).results.Count -ne 1) {
            throw 'SearchWiz could not read the previous FindWiz search index.'
        }
        if (Get-StartupState disable) { throw 'Could not clear the migrated startup entry.' }
        Write-Output 'Verified upgrade of FindWiz sign-in startup, Start menu link, and existing index.'
    }
    if ((Get-StartupState status) -or -not (Get-StartupState enable) -or -not (Get-StartupState status)) {
        throw 'Enabling SearchWiz sign-in startup must register it for the current user.'
    }
    if ([Microsoft.Win32.Registry]::GetValue($runKey, $appId, $null) -ne $expectedCommand) {
        throw 'The Windows startup entry must launch the installed SearchWiz in background mode.'
    }
    if ((Get-StartupState disable) -or (Get-StartupState status) -or
        ($null -ne [Microsoft.Win32.Registry]::GetValue($runKey, $appId, $null))) {
        throw 'Disabling SearchWiz sign-in startup must remove its current-user entry.'
    }
    if (-not (Get-StartupState enable)) { throw 'Could not restore the startup entry for the uninstall test.' }
    Write-Output 'Verified installed CLI registration and removal of the current-user startup entry.'
} finally {
    if ($installed) {
        $uninstaller = Join-Path $installDir 'unins000.exe'
        if (Test-Path -LiteralPath $uninstaller -PathType Leaf) {
            $removed = Start-Process -FilePath $uninstaller -ArgumentList $arguments -WindowStyle Hidden -Wait -PassThru
            if ($removed.ExitCode -ne 0) { throw "Uninstaller exited with status $($removed.ExitCode)." }
            if ((Test-Path -LiteralPath (Join-Path $installDir 'searchwiz.exe')) -or
                (Test-Path -LiteralPath (Join-Path $installDir 'findwiz.exe')) -or
                (Test-Path -LiteralPath $shortcut) -or (Test-Path -LiteralPath $oldShortcut) -or
                ($null -ne [Microsoft.Win32.Registry]::GetValue($runKey, $appId, $null)) -or
                ([Environment]::GetEnvironmentVariable('Path', 'User') -ne $userPath)) {
                throw 'Uninstall must remove SearchWiz, its Start menu and startup entries, and only its PATH entry.'
            }
        }
    }
    $scratch.Delete($true)
}
