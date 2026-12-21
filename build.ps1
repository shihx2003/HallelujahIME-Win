#Requires -Version 5.1
<#
.SYNOPSIS
    Unified build, test, and asset preparation script for HallelujahIME-Win.
.PARAMETER Task
    One of: All, Rust, Tsf, Test, Clean, PrepareAssets
.PARAMETER Configuration
    Build configuration: Release (default) or Debug
#>
[CmdletBinding()]
param(
    [ValidateSet("All", "Rust", "Tsf", "Test", "Clean", "PrepareAssets")]
    [string]$Task = "All",

    [ValidateSet("Release", "Debug")]
    [string]$Configuration = "Release"
)

$ErrorActionPreference = "Stop"

$RepoRoot = $PSScriptRoot
$DistDir = Join-Path $RepoRoot "dist"
$BuildDir = Join-Path $RepoRoot "build"
$TsfSourceDir = Join-Path $RepoRoot "src\tsf"

# Toolchain locations (zero C-drive policy, ADR-003).
$DefaultVcvars = "D:\EnvProgram\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvarsall.bat"
$DefaultCmake = "D:\EnvProgram\CMake\bin\cmake.exe"
$DefaultCargoHome = "D:\EnvProgram\Rust\cargo"
$DefaultRustupHome = "D:\EnvProgram\Rust\rustup"

function Find-Cmake {
    if (Test-Path -LiteralPath $DefaultCmake -PathType Leaf) {
        return $DefaultCmake
    }
    $cmd = Get-Command cmake.exe -ErrorAction SilentlyContinue
    if ($cmd) {
        return $cmd.Source
    }
    throw "cmake.exe not found. Expected at $DefaultCmake or in PATH."
}

function Find-VcvarsAll {
    if (Test-Path -LiteralPath $DefaultVcvars -PathType Leaf) {
        return $DefaultVcvars
    }
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path -LiteralPath $vswhere -PathType Leaf) {
        $vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if ($vsPath) {
            $candidate = Join-Path $vsPath "VC\Auxiliary\Build\vcvarsall.bat"
            if (Test-Path -LiteralPath $candidate -PathType Leaf) {
                return $candidate
            }
        }
    }
    throw "vcvarsall.bat not found. Expected at $DefaultVcvars."
}

function Find-Cargo {
    $env:CARGO_HOME = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { $DefaultCargoHome }
    $env:RUSTUP_HOME = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { $DefaultRustupHome }
    $cargoBin = Join-Path $env:CARGO_HOME "bin"
    $cargoExe = Join-Path $cargoBin "cargo.exe"
    if (Test-Path -LiteralPath $cargoExe -PathType Leaf) {
        if ($env:PATH -notlike "*$cargoBin*") {
            $env:PATH = "$cargoBin;$env:PATH"
        }
        return $cargoExe
    }
    $cmd = Get-Command cargo.exe -ErrorAction SilentlyContinue
    if ($cmd) {
        return $cmd.Source
    }
    throw "cargo.exe not found. Expected at $cargoExe or in PATH."
}

function Ensure-DistDir {
    if (-not (Test-Path -LiteralPath $DistDir -PathType Container)) {
        New-Item -ItemType Directory -Path $DistDir -Force | Out-Null
    }
}

function Invoke-PrepareAssets {
    Write-Host "==> Preparing assets..."
    $script = Join-Path $RepoRoot "scripts\prepare_assets.ps1"
    & $script
}

function Publish-Dictionary {
    $source = Join-Path $RepoRoot "assets"
    $dest = Join-Path $DistDir "assets"
    $names = @("words_with_frequency_and_translation_and_ipa.sqlite3", "phonex_encoded_words.json")
    foreach ($name in $names) {
        if (-not (Test-Path -LiteralPath (Join-Path $source $name) -PathType Leaf)) {
            Invoke-PrepareAssets
            break
        }
    }
    & (Join-Path $RepoRoot "scripts\prepare_assets.ps1") -SourceDir $source -DestDir $dest
    $aliasesSrc = Join-Path $source "pinyin_aliases.tsv"
    if (Test-Path -LiteralPath $aliasesSrc -PathType Leaf) {
        Copy-Item -LiteralPath $aliasesSrc -Destination (Join-Path $dest "pinyin_aliases.tsv") -Force
    }
}

function Publish-TsfDll([string]$Source, [string]$Destination) {
    if (Test-Path -LiteralPath $Destination) {
        if ((Get-FileHash -LiteralPath $Destination).Hash -eq (Get-FileHash -LiteralPath $Source).Hash) {
            return
        }
        # A mapped image may allow rename but reject overwriting its contents.
        # Keep the old file if a running host still has it mapped.
        try {
            [IO.File]::Copy($Source, $Destination, $true)
            return
        } catch [System.IO.IOException], [System.UnauthorizedAccessException] {
            if (($_.Exception.HResult -band 0xffff) -notin @(5, 32, 33)) { throw }
            $backup = "$Destination.old.$([guid]::NewGuid().ToString('N'))"
            [IO.File]::Move($Destination, $backup)
            try {
                [IO.File]::Copy($Source, $Destination)
            } catch {
                if (-not (Test-Path -LiteralPath $Destination)) {
                    [IO.File]::Move($backup, $Destination)
                }
                throw
            }
            Write-Warning "Previous DLL retained at $backup. Restart hosts to load the new DLL."
            return
        }
    }
    [IO.File]::Copy($Source, $Destination)
}

function Invoke-BuildRust {
    Write-Host "==> Building Rust workspace ($Configuration)..."
    $cargo = Find-Cargo
    Ensure-DistDir

    Push-Location $RepoRoot
    try {
        $argsList = @("build", "--workspace", "--offline")
        if ($Configuration -eq "Release") {
            $argsList += "--release"
        }
        & $cargo @argsList
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE"
        }

        $profileDir = if ($Configuration -eq "Release") { "release" } else { "debug" }
        $exeSrc = Join-Path $RepoRoot "target\$profileDir\HallelujahIME.exe"
        $exeDst = Join-Path $DistDir "HallelujahIME.exe"
        if (-not (Test-Path -LiteralPath $exeSrc -PathType Leaf)) {
            throw "Expected Rust binary not found: $exeSrc"
        }
        Copy-Item -LiteralPath $exeSrc -Destination $exeDst -Force
        Write-Host "[OK] Copied $exeDst"
    }
    finally {
        Pop-Location
    }
}

function Invoke-BuildTsfArch {
    param(
        [Parameter(Mandatory = $true)][ValidateSet("x64", "x86")][string]$Arch
    )
    $vcvars = Find-VcvarsAll
    $cmake = Find-Cmake
    Ensure-DistDir

    $archBuildDir = Join-Path $BuildDir "tsf-$Arch"
    $vcvarsArg = if ($Arch -eq "x64") { "amd64" } else { "amd64_x86" }
    $dllName = if ($Arch -eq "x64") { "HallelujahTsf64.dll" } else { "HallelujahTsf32.dll" }

    Write-Host "==> Building TSF DLL ($Arch, $Configuration)..."
    # Use Ninja or NMake Makefiles inside vcvarsall environment for deterministic single-config MSVC /MT build.
    $cmdLine = "`"$vcvars`" $vcvarsArg >nul && `"$cmake`" -S `"$TsfSourceDir`" -B `"$archBuildDir`" -G `"NMake Makefiles`" -DCMAKE_BUILD_TYPE=$Configuration && `"$cmake`" --build `"$archBuildDir`""
    if ($Task -eq "All") {
        $cmdLine += ' --target HallelujahTsf TsfRegression'
    }
    & cmd.exe /d /c $cmdLine
    if ($LASTEXITCODE -ne 0) {
        throw "TSF $Arch build failed with exit code $LASTEXITCODE"
    }

    $dllSrc = Join-Path $archBuildDir $dllName
    $dllDst = Join-Path $DistDir $dllName
    if (-not (Test-Path -LiteralPath $dllSrc -PathType Leaf)) {
        throw "Expected TSF DLL not found: $dllSrc"
    }
    if ($Task -eq "All") {
        & (Join-Path $archBuildDir "TsfRegression.exe")
        if ($LASTEXITCODE -ne 0) { throw "TSF $Arch regression failed" }
    }
    Publish-TsfDll -Source $dllSrc -Destination $dllDst
    Write-Host "[OK] Copied $dllDst"
}

function Invoke-BuildTsf {
    Invoke-BuildTsfArch -Arch "x64"
    Invoke-BuildTsfArch -Arch "x86"
}

function Publish-Release {
    $manifest = Get-Content -LiteralPath (Join-Path $RepoRoot "Cargo.toml") -Raw
    if ($manifest -notmatch '(?m)^version = "(\d+\.\d+\.\d+)"') { throw "Missing workspace version" }
    $version = $Matches[1]
    $binaries = @("HallelujahIME.exe", "HallelujahTsf64.dll", "HallelujahTsf32.dll")
    foreach ($name in $binaries) {
        $info = (Get-Item -LiteralPath (Join-Path $DistDir $name)).VersionInfo
        if ($info.ProductVersion -ne $version -or $info.FileVersion -ne $version) {
            throw "$name version mismatch: $($info.ProductVersion) / $($info.FileVersion), expected $version"
        }
    }
    $label = "HallelujahIME-Win-v$version"
    Set-Content -LiteralPath (Join-Path $DistDir "VERSION.txt") -Value $label -Encoding ASCII
    # Explicit allowlist: unzip-and-run portable root with data/ and scripts/.
    # Never archive a developer's personal settings.ini, substitutions.sqlite3, logs, or .old DLL backups.
    $entries = @(
        @{ Source = "README.md"; Entry = "$label/README.md" },
        @{ Source = "LICENSE"; Entry = "$label/LICENSE" },
        @{ Source = "dist/VERSION.txt"; Entry = "$label/VERSION.txt" },
        @{ Source = "scripts/register_dev.ps1"; Entry = "$label/scripts/register_dev.ps1" },
        @{ Source = "scripts/unregister_dev.ps1"; Entry = "$label/scripts/unregister_dev.ps1" },
        @{ Source = "dist/assets/phonex_encoded_words.json"; Entry = "$label/data/phonex_encoded_words.json" },
        @{ Source = "dist/assets/words_with_frequency_and_translation_and_ipa.sqlite3"; Entry = "$label/data/words_with_frequency_and_translation_and_ipa.sqlite3" },
        @{ Source = "dist/HallelujahIME.exe"; Entry = "$label/HallelujahIME.exe" },
        @{ Source = "dist/HallelujahTsf64.dll"; Entry = "$label/HallelujahTsf64.dll" },
        @{ Source = "dist/HallelujahTsf32.dll"; Entry = "$label/HallelujahTsf32.dll" }
    )
    $aliasesPath = Join-Path $DistDir "assets/pinyin_aliases.tsv"
    if (Test-Path -LiteralPath $aliasesPath -PathType Leaf) {
        $entries += @{ Source = "dist/assets/pinyin_aliases.tsv"; Entry = "$label/data/pinyin_aliases.tsv" }
    }
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = Join-Path $DistDir "$label.zip"
    $temp = Join-Path $DistDir "$label.$([guid]::NewGuid().ToString('N')).tmp"
    $archive = [IO.Compression.ZipFile]::Open($temp, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($item in $entries) {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $archive, (Join-Path $RepoRoot $item.Source), $item.Entry)
        }
    } finally { $archive.Dispose() }
    try {
        if (Test-Path -LiteralPath $zip -PathType Leaf) {
            Remove-Item -LiteralPath $zip -Force
        }
        Move-Item -LiteralPath $temp -Destination $zip -Force
    } catch {
        if (Test-Path -LiteralPath $temp -PathType Leaf) {
            Remove-Item -LiteralPath $temp -Force -ErrorAction SilentlyContinue
        }
        throw
    }
    Write-Host "[OK] Packaged $zip"
}

function Invoke-Test {
    Write-Host "==> Running Rust workspace tests..."
    $cargo = Find-Cargo
    Push-Location $RepoRoot
    try {
        & $cargo test --workspace --offline
        if ($LASTEXITCODE -ne 0) {
            throw "cargo test failed with exit code $LASTEXITCODE"
        }
        if ($Task -eq "All") {
            & $cargo test --offline -p hallelujah-server --bin HallelujahIME -- --ignored --exact click_tests::native_click_round_trip
            if ($LASTEXITCODE -ne 0) { throw "Native candidate click test failed" }
        }
    }
    finally {
        Pop-Location
    }
}

function Invoke-Clean {
    Write-Host "==> Cleaning build artifacts..."
    # The portable runtime contains user data. Only clean intermediate outputs.
    foreach ($dir in @($BuildDir, (Join-Path $RepoRoot "target"))) {
        if (Test-Path -LiteralPath $dir) {
            Remove-Item -LiteralPath $dir -Recurse -Force
            Write-Host "[OK] Removed $dir"
        }
    }
}

switch ($Task) {
    "PrepareAssets" { Invoke-PrepareAssets }
    "Rust"          { Invoke-BuildRust }
    "Tsf"           { Invoke-BuildTsf }
    "Test"          { Invoke-Test }
    "Clean"         { Invoke-Clean }
    "All" {
        Publish-Dictionary
        Invoke-BuildRust
        Invoke-BuildTsf
        Invoke-Test
        if ($Configuration -eq "Release") { Publish-Release }
    }
}

Write-Host "Task '$Task' completed successfully."
