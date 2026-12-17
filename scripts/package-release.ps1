param(
    [string]$Version = "",
    [string]$OutputDir = "dist",
    [switch]$LocalPlayer,
    [string]$ModBuilder = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    if ([string]::IsNullOrWhiteSpace($Version)) {
        $cargoToml = Get-Content -Raw (Join-Path $repoRoot "Cargo.toml")
        if ($cargoToml -match 'version\s*=\s*"([^"]+)"') {
            $Version = "v$($Matches[1])"
        } else {
            throw "Could not determine version from Cargo.toml; pass -Version vX.Y.Z."
        }
    }
    if (-not $Version.StartsWith("v")) {
        $Version = "v$Version"
    }

    $distRoot = Join-Path $repoRoot $OutputDir
    $suffix = if ($LocalPlayer) { "-local-player" } else { "" }
    $package = "eonRS-$Version-win-x64$suffix"
    $runId = [Guid]::NewGuid().ToString("N")
    $stageDir = Join-Path $distRoot "stage-$runId"
    $publishDir = Join-Path $distRoot "publish-$runId"
    $zipName = "$package.zip"
    $zipPath = Join-Path $distRoot $zipName

    New-Item -ItemType Directory -Force -Path $stageDir, $publishDir | Out-Null

    Write-Host "==> Building eonrs-cli (release)..."
    cargo build --release -p eonrs-cli
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release -p eonrs-cli failed." }

    Write-Host "==> Publishing EonRS.Launcher (self-contained single-file win-x64)..."
    dotnet publish (Join-Path $repoRoot "launcher\EonRS.Launcher.csproj") `
        -c Release `
        -r win-x64 `
        --self-contained true `
        -p:PublishSingleFile=true `
        -p:EnableCompressionInSingleFile=true `
        -p:IncludeNativeLibrariesForSelfExtract=true `
        -p:DebugType=none `
        -p:DebugSymbols=false `
        -o $publishDir
    if ($LASTEXITCODE -ne 0) { throw "dotnet publish failed." }

    $launcherExe = Join-Path $publishDir "EonRS.Launcher.exe"
    # Ask cargo for the target dir: .cargo/config.local.toml or CARGO_TARGET_DIR may move it off <repo>\target.
    $targetDir = (cargo metadata --format-version 1 --no-deps --manifest-path (Join-Path $repoRoot "Cargo.toml") | ConvertFrom-Json).target_directory
    $cliExe = Join-Path $targetDir "release\eonrs-cli.exe"
    if (-not (Test-Path $launcherExe)) { throw "Missing published $launcherExe" }
    if (-not (Test-Path $cliExe)) { throw "Missing built $cliExe" }

    Copy-Item -Force $launcherExe (Join-Path $stageDir "EonRS.Launcher.exe")
    Copy-Item -Force $cliExe (Join-Path $stageDir "eonrs-cli.exe")
    Copy-Item -Force (Join-Path $repoRoot "README.md") (Join-Path $stageDir "README.md")

    $allowed = @("EonRS.Launcher.exe", "eonrs-cli.exe", "README.md")
    if ($LocalPlayer) {
        Write-Host "==> Building private player boot executable from the local lift..."
        cargo build --release -p eonrs-boot --features window
        if ($LASTEXITCODE -ne 0) { throw "Building the local player boot executable failed." }
        $bootExe = Join-Path $targetDir "release\eonrs-boot.exe"
        & $bootExe --check-player-build
        if ($LASTEXITCODE -ne 0) { throw "Run cargo lift with your configured Alpha Sapphire v1.4 inputs first." }
        Copy-Item -LiteralPath $bootExe -Destination $stageDir
        $allowed += "eonrs-boot.exe"
        if ($ModBuilder) {
            $builderExe = (Resolve-Path -LiteralPath $ModBuilder).Path
            Copy-Item -LiteralPath $builderExe -Destination (Join-Path $stageDir "oras-mod.exe")
            $allowed += "oras-mod.exe"
        }
    }
    $packageFiles = $allowed
    if ($LocalPlayer) {
        foreach ($installer in @("Install-eonRS.cmd", "install-local-player.ps1")) {
            Copy-Item -LiteralPath (Join-Path $PSScriptRoot $installer) -Destination $stageDir
            $packageFiles += $installer
        }
    }
    $stagedFiles = Get-ChildItem -Recurse -File $stageDir
    foreach ($f in $stagedFiles) {
        if ($packageFiles -notcontains $f.Name) {
            throw "Safety gate blocked unexpected staged file: $($f.FullName)"
        }
    }

    # Generate SHA-256 manifest inside stageDir
    $hashes = foreach ($name in $allowed) {
        $h = (Get-FileHash -Algorithm SHA256 (Join-Path $stageDir $name)).Hash.ToLowerInvariant()
        "$h  $name"
    }
    Set-Content -Path (Join-Path $stageDir "SHA256SUMS.txt") -Value $hashes -Encoding ascii

    Write-Host "==> Creating $zipPath..."
    $temporaryZip = Join-Path $distRoot "$runId.zip"
    Compress-Archive -Path (Join-Path $stageDir "*") -DestinationPath $temporaryZip -CompressionLevel Optimal

    $zipHash = (Get-FileHash -Algorithm SHA256 $temporaryZip).Hash.ToLowerInvariant()
    Move-Item -LiteralPath $temporaryZip -Destination $zipPath -Force
    Set-Content -Path (Join-Path $distRoot "$zipName.sha256") -Value "$zipHash  $zipName" -Encoding ascii

    $resolvedDist = (Resolve-Path -LiteralPath $distRoot).Path
    foreach ($stagingPath in @($stageDir, $publishDir)) {
        $resolvedStage = (Resolve-Path -LiteralPath $stagingPath).Path
        if ((Split-Path -Parent $resolvedStage) -ne $resolvedDist) {
            throw "Unexpected staging directory: $resolvedStage"
        }
        Remove-Item -LiteralPath $resolvedStage -Recurse -Force
    }

    Write-Host "==> Packaged successfully:"
    Write-Host "    $zipPath ($((Get-Item $zipPath).Length) bytes)"
    Write-Host "    SHA-256: $zipHash"
}
finally {
    Pop-Location
}
