#Requires -Version 5.1
<#
.SYNOPSIS
    Copies read-only upstream dictionary assets into HallelujahIME-Win\assets\
    and verifies file existence, size, and SHA-256 integrity.
#>
[CmdletBinding()]
param(
    [string]$SourceDir = "e:\AppDev\Hallelujah\tools\hallelujahIM-master\dictionary",
    [string]$DestDir = ""
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($DestDir)) {
    $DestDir = Join-Path $repoRoot "assets"
}

if (-not (Test-Path -LiteralPath $SourceDir -PathType Container)) {
    throw "Upstream dictionary source directory not found: $SourceDir"
}

if (-not (Test-Path -LiteralPath $DestDir -PathType Container)) {
    New-Item -ItemType Directory -Path $DestDir -Force | Out-Null
}

$assetFiles = @(
    @{ Name = "words_with_frequency_and_translation_and_ipa.sqlite3"; MinBytes = 1048576 },
    @{ Name = "phonex_encoded_words.json"; MinBytes = 102400 }
)

foreach ($asset in $assetFiles) {
    $srcPath = Join-Path $SourceDir $asset.Name
    $dstPath = Join-Path $DestDir $asset.Name

    if (-not (Test-Path -LiteralPath $srcPath -PathType Leaf)) {
        throw "Required upstream asset missing: $srcPath"
    }

    $srcItem = Get-Item -LiteralPath $srcPath
    if ($srcItem.Length -lt $asset.MinBytes) {
        throw "Upstream asset unexpectedly small ($($srcItem.Length) bytes): $srcPath"
    }

    $srcHash = (Get-FileHash -LiteralPath $srcPath -Algorithm SHA256).Hash
    if ((Test-Path -LiteralPath $dstPath -PathType Leaf) -and
        (Get-FileHash -LiteralPath $dstPath -Algorithm SHA256).Hash -eq $srcHash) {
        Write-Host "[OK] $($asset.Name) unchanged (SHA256=$srcHash)"
        continue
    }
    Copy-Item -LiteralPath $srcPath -Destination $dstPath -Force
    $dstHash = (Get-FileHash -LiteralPath $dstPath -Algorithm SHA256).Hash
    if ($srcHash -ne $dstHash) {
        throw "SHA-256 mismatch after copying $($asset.Name): expected $srcHash, got $dstHash"
    }

    Write-Host "[OK] $($asset.Name) ($($srcItem.Length) bytes, SHA256=$dstHash)"
}

Write-Host "All assets prepared successfully in: $DestDir"
