param(
    [string]$Source = $PSScriptRoot,
    [string]$Destination,
    [string]$PreparedDataDirectory = '',
    [switch]$SkipDesktop
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$sourceRoot = (Resolve-Path -LiteralPath $Source).Path
$required = @('EonRS.Launcher.exe', 'eonrs-boot.exe', 'eonrs-cli.exe', 'README.md')
$allowed = $required + 'oras-mod.exe' + 'learn\export_obsidian_notes.py' + 'learn\bug_lab\service.py' + 'learn\bug_lab\schemas.json'
$hashes = @{}
foreach ($line in Get-Content -LiteralPath (Join-Path $sourceRoot 'SHA256SUMS.txt')) {
    if ($line -notmatch '^([0-9a-f]{64})  (.+)$' -or $Matches[2] -notin $allowed -or $hashes.ContainsKey($Matches[2])) {
        throw 'Unexpected entry in the local player checksum manifest.'
    }
    $hashes[$Matches[2]] = $Matches[1]
}
foreach ($name in $required) {
    if (!$hashes.ContainsKey($name)) { throw "The local player package is missing $name." }
}
if (!$Destination) {
    $programs = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Programs'
    $Destination = Join-Path $programs 'eonRS'
    if (Test-Path -LiteralPath $Destination) {
        $manifestHash = (Get-FileHash -LiteralPath (Join-Path $sourceRoot 'SHA256SUMS.txt')).Hash
        $Destination = Join-Path $programs ('eonRS-' + $manifestHash.Substring(0, 12).ToLowerInvariant())
    }
}
$install = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
if (Test-Path -LiteralPath $install) {
    throw "An installation already exists at $install. Choose a new destination to keep it intact."
}
if ($PreparedDataDirectory) {
    $PreparedDataDirectory = (Resolve-Path -LiteralPath $PreparedDataDirectory).Path
    if (!(Test-Path -LiteralPath $PreparedDataDirectory -PathType Container)) {
        throw 'The prepared-data path is not a folder.'
    }
}

$parent = Split-Path -Parent $install
New-Item -ItemType Directory -Force -Path $parent | Out-Null
$stage = Join-Path $parent ('eonrs-install-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage | Out-Null
foreach ($name in $hashes.Keys) {
    $target = Join-Path $stage $name
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $target) | Out-Null
    Copy-Item -LiteralPath (Join-Path $sourceRoot $name) -Destination $target
    if ((Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash -ne $hashes[$name]) {
        throw "Checksum mismatch for $name. The staged files are at $stage."
    }
}
Copy-Item -LiteralPath (Join-Path $sourceRoot 'SHA256SUMS.txt') -Destination $stage

$launch = Join-Path $stage 'Play-eonRS.cmd'
$lines = @('@echo off', 'setlocal DisableDelayedExpansion')
if ($PreparedDataDirectory) {
    $lines += 'set "EONRS_DATA_DIR=' + $PreparedDataDirectory.Replace('%', '%%') + '"'
}
$lines += 'start "" /d "%~dp0." "%~dp0EonRS.Launcher.exe"'
[IO.File]::WriteAllLines($launch, [string[]]$lines, [Text.UTF8Encoding]::new($false))
[IO.Directory]::Move($stage, $install)

if (!$SkipDesktop) {
    $desktop = [Environment]::GetFolderPath('Desktop')
    if ($desktop -and (Test-Path -LiteralPath $desktop -PathType Container)) {
        $shortcut = Join-Path $desktop 'Play eonRS.lnk'
        if (!(Test-Path -LiteralPath $shortcut)) {
            try {
                $shell = New-Object -ComObject WScript.Shell
                $link = $shell.CreateShortcut($shortcut)
                $link.TargetPath = Join-Path $env:SystemRoot 'System32\cmd.exe'
                $link.Arguments = '/d /c Play-eonRS.cmd'
                $link.WorkingDirectory = $install
                $link.IconLocation = (Join-Path $install 'EonRS.Launcher.exe') + ',0'
                $link.WindowStyle = 7
                $link.Save()
            } catch {
                Write-Warning "Desktop shortcut could not be created. Open Play-eonRS.cmd in $install."
            }
        } else {
            Write-Warning "Existing Desktop shortcut kept. Open Play-eonRS.cmd in $install."
        }
    }
}
Write-Host "eonRS installed at $install"
