[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$repositoryRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
Push-Location $repositoryRoot
try {
    $legacyPaths = @(
        'src-tauri',
        'src',
        'package.json',
        'package-lock.json',
        'index.html',
        'vite.config.ts',
        'tsconfig.json',
        'tsconfig.node.json',
        'eslint.config.js'
    )
    $remaining = @($legacyPaths | Where-Object {
        Test-Path -LiteralPath (Join-Path $repositoryRoot $_)
    })
    if ($remaining.Count -gt 0) {
        throw "Artefatos legados ainda presentes: $($remaining -join ', ')"
    }

    $tree = (& cargo tree -p ikore-app --locked 2>&1 | Out-String)
    if ($LASTEXITCODE -ne 0) {
        throw 'cargo tree falhou durante a validação GPUI-only.'
    }
    if ($tree -match '(?im)^.*\btauri(?:-|\s)') {
        throw 'A árvore do binário ainda contém dependências Tauri.'
    }
    Write-Output 'Rust and GPUI structure check passed.'
}
finally {
    Pop-Location
}
