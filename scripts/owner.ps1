<#
.SYNOPSIS
Owner commands: run the automation, review what it found, refresh the vault, update the player.

.DESCRIPTION
Thin wrappers over the existing scripts; nothing here keeps state of its own.

  owner.ps1 automate   oras-decomp: the resumable runner plan (family matches into build/,
                       candidate checks), eonRS runtime targets into the inventory, the
                       inventory and its review
  owner.ps1 review     what is waiting: runner status, function-boundary review totals,
                       the research queue's next functions, known gameplay issues
  owner.ps1 learn      the vault's generated notes: gameplay sessions (filing completed
                       captures into the local registry), Bug Lab issues, Game Knowledge
  owner.ps1 update     build the local-player package and install it beside the current
                       installation (a new folder; the installation, saves, settings and mods
                       in use are not touched; no Desktop shortcut is changed)

Folders: -Decomp (oras-decomp, default: beside this repository), -Vault (default:
EONRS_VAULT_DIR, else a `docs` folder beside this repository), the work folder
(EONRS_WORK_DIR, else %TEMP%\eonRS), as the Launcher uses it.
#>
param(
    [Parameter(Position = 0)]
    [ValidateSet('automate', 'review', 'learn', 'update', 'help')]
    [string]$Command = 'help',
    [string]$Decomp = '',
    [string]$Vault = '',
    [string]$Version = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$parent = Split-Path -Parent $repo
if (!$Decomp) { $Decomp = Join-Path $parent 'oras-decomp' }
if (!$Vault) { $Vault = if ($env:EONRS_VAULT_DIR) { $env:EONRS_VAULT_DIR } else { Join-Path $parent 'docs' } }
$work = if ($env:EONRS_WORK_DIR) { $env:EONRS_WORK_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'eonRS' }
$registry = Join-Path $work 'native-registry.sqlite3'
$notes = Join-Path $repo 'scripts\export_obsidian_notes.py'

function Invoke-Step([string]$What, [string]$Where, [string[]]$Arguments) {
    Write-Host "==> $What"
    Push-Location $Where
    try {
        & $Arguments[0] $Arguments[1..($Arguments.Length - 1)]
        if ($LASTEXITCODE -ne 0) { throw "$What failed ($LASTEXITCODE)." }
    }
    finally { Pop-Location }
}

function Require-Decomp {
    if (!(Test-Path -LiteralPath (Join-Path $Decomp 'scripts\runner.py'))) {
        throw "oras-decomp not found at $Decomp (pass -Decomp)."
    }
}

switch ($Command) {
    'automate' {
        Require-Decomp
        Invoke-Step 'Runner plan (resumes where it stopped)' $Decomp @('python', '-I', 'scripts/runner.py', 'run', '--name', ('owner-' + (Get-Date -Format 'yyyyMMdd')))
        # Every boot report a run left in the work folder: the call targets eonRS had to
        # interpret become an inventory source and raise those functions in the queue.
        $reports = @(Get-ChildItem -LiteralPath $work -Recurse -Filter 'boot_report.json' -ErrorAction SilentlyContinue | ForEach-Object FullName)
        if ($reports) {
            Invoke-Step "Runtime targets from $($reports.Count) boot report(s)" $Decomp (@('python', '-I', 'scripts/inventory.py', 'runtime') + $reports)
        }
        Invoke-Step 'Function inventory' $Decomp @('python', '-I', 'scripts/inventory.py')
        Invoke-Step 'Inventory review' $Decomp @('python', '-I', 'scripts/inventory.py', 'review')
    }
    'review' {
        Require-Decomp
        Invoke-Step 'Runner status' $Decomp @('python', '-I', 'scripts/runner.py', 'status')
        $review = Join-Path $Decomp 'build\as-v1.4\inventory\review.md'
        if (Test-Path -LiteralPath $review) {
            Write-Host "==> Function-boundary review ($review)"
            Get-Content -LiteralPath $review -TotalCount 20 | Where-Object { $_ -match '^\|' } | Write-Host
        }
        Invoke-Step 'Research queue: next' $Decomp @('python', '-I', 'scripts/research_queue.py', 'next', '--count', '15')
        $known = Join-Path $Vault 'generated\bug-lab\Known issues.md'
        if (Test-Path -LiteralPath $known) {
            Write-Host "==> Known gameplay issues ($known; refresh with: owner.ps1 learn)"
            Get-Content -LiteralPath $known | Where-Object { $_ -match '^\s*[-|]' } | Select-Object -First 25 | Write-Host
        }
    }
    'learn' {
        if (!(Test-Path -LiteralPath $Vault -PathType Container)) { throw "Vault not found at $Vault (pass -Vault or set EONRS_VAULT_DIR)." }
        $generated = Join-Path $Vault 'generated'
        $captures = Join-Path $work 'performance'
        if (Test-Path -LiteralPath $captures) {
            Invoke-Step 'Gameplay sessions' $repo @('python', $notes, 'captures', $captures, (Join-Path $generated 'gameplay-reports'), '--registry', $registry)
        }
        if (Test-Path -LiteralPath $registry) {
            Invoke-Step 'Bug Lab issues' $repo @('python', $notes, 'bug-lab', $registry, (Join-Path $generated 'bug-lab'), '--origin', 'native player')
        }
        Invoke-Step 'Game Knowledge and roadmap' $repo @('python', $notes, 'knowledge', (Join-Path $generated 'project-knowledge'),
            '--doc', 'docs/research/GAME_KNOWLEDGE.md', '--doc', 'docs/ROADMAP.md', '--doc', 'docs/PROJECT_STATE.md',
            '--records', 'config/as-v1.4/knowledge/records.json')
    }
    'update' {
        $package = @{ LocalPlayer = $true }
        if ($Version) { $package.Version = $Version }
        Write-Host '==> Building the local-player package'
        & (Join-Path $PSScriptRoot 'package-release.ps1') @package
        $zip = Get-ChildItem -LiteralPath (Join-Path $repo 'dist') -Filter '*-local-player.zip' | Sort-Object LastWriteTime | Select-Object -Last 1
        if (!$zip) { throw 'No local-player package was produced.' }
        $unpacked = Join-Path $work ('package-' + [IO.Path]::GetFileNameWithoutExtension($zip.Name) + '-' + (Get-Date -Format 'yyyyMMddHHmmss'))
        Expand-Archive -LiteralPath $zip.FullName -DestinationPath $unpacked
        Write-Host '==> Installing beside the current installation'
        & (Join-Path $unpacked 'install-local-player.ps1') -Source $unpacked -SkipDesktop
    }
    default { Get-Help $PSCommandPath -Detailed | Out-String | Write-Host }
}
