param(
    [string]$Version = "",
    [string]$OutputDir = "dist"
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
    $stageDir = Join-Path $distRoot "stage-$Version-win-x64"
    $publishDir = Join-Path $distRoot "publish-launcher"
    $zipName = "eonRS-$Version-win-x64.zip"
    $zipPath = Join-Path $distRoot $zipName

    foreach ($dir in @($stageDir, $publishDir)) {
        if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
    }
    New-Item -ItemType Directory -Force -Path $stageDir, $publishDir | Out-Null
    if (Test-Path $zipPath) { Remove-Item -Force $zipPath }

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

    # Strict safety gate: verify ONLY allowed files exist in stageDir (no game files or lifted code).
    $allowed = @("EonRS.Launcher.exe", "eonrs-cli.exe", "README.md")
    $stagedFiles = Get-ChildItem -Recurse -File $stageDir
    foreach ($f in $stagedFiles) {
        if ($allowed -notcontains $f.Name) {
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
    Compress-Archive -Path (Join-Path $stageDir "*") -DestinationPath $zipPath -CompressionLevel Optimal

    $zipHash = (Get-FileHash -Algorithm SHA256 $zipPath).Hash.ToLowerInvariant()
    Set-Content -Path (Join-Path $distRoot "$zipName.sha256") -Value "$zipHash  $zipName" -Encoding ascii

    Remove-Item -Recurse -Force $stageDir, $publishDir

    Write-Host "==> Packaged successfully:"
    Write-Host "    $zipPath ($((Get-Item $zipPath).Length) bytes)"
    Write-Host "    SHA-256: $zipHash"
}
finally {
    Pop-Location
}
