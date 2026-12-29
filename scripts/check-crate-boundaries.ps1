[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$repositoryRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
Push-Location $repositoryRoot
try {
    # --no-deps inspects every declared local normal/build/dev/optional edge without
    # fetching registry packages for platforms not installed on this machine.
    $metadataText = (& cargo metadata --locked --offline --no-deps --format-version 1 | Out-String)
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed while checking crate boundaries.' }
    $metadata = $metadataText | ConvertFrom-Json
    $contracts = @($metadata.packages | Where-Object { $_.name -eq 'ikore-contracts' -and $null -eq $_.source })
    $mcp = @($metadata.packages | Where-Object { $_.name -eq 'ikore-mcp' -and $null -eq $_.source })
    $sky = @($metadata.packages | Where-Object { $_.name -eq 'ikore-sky' -and $null -eq $_.source })
    $terminal = @($metadata.packages | Where-Object { $_.name -eq 'ikore-terminal' -and $null -eq $_.source })
    $textPolicy = @($metadata.packages | Where-Object { $_.name -eq 'ikore-text-policy' -and $null -eq $_.source })
    $voice = @($metadata.packages | Where-Object { $_.name -eq 'ikore-voice' -and $null -eq $_.source })
    $core = @($metadata.packages | Where-Object { $_.name -eq 'ikore-core' -and $null -eq $_.source })
    if ($core.Count -ne 1) { throw 'The workspace must contain exactly one ikore-core package.' }
    foreach ($dependency in $core[0].dependencies) {
        if ($dependency.name -in @('gpui', 'ikore-ui', 'ikore-app')) {
            throw "ikore-core has a forbidden UI dependency on $($dependency.name), including build/dev edges."
        }
    }
    if ($contracts.Count -ne 1 -or $mcp.Count -ne 1 -or $sky.Count -ne 1 -or $terminal.Count -ne 1 -or $textPolicy.Count -ne 1 -or $voice.Count -ne 1) {
        throw 'The workspace must contain exactly one ikore-contracts, one ikore-mcp, one ikore-sky, one ikore-terminal, one ikore-text-policy and one ikore-voice package.'
    }
    foreach ($dependency in $contracts[0].dependencies) {
        if ($dependency.path -or $dependency.name -like 'ikore-*') {
            throw "ikore-contracts must have zero local crate dependencies, including normal/build/dev/optional edges; found $($dependency.name)."
        }
        if ($dependency.name -notin @('serde', 'serde_json')) {
            throw "ikore-contracts may depend only on serde/serde_json; found $($dependency.name)."
        }
    }

    # MCP console bridge is std-only (E1, 1b-Q1): zero dependencies across normal,
    # build, dev, and optional edges (no gpui, no tokio, no SQLite, no local or external crates).
    if ($mcp[0].dependencies.Count -gt 0) {
        $depNames = ($mcp[0].dependencies | ForEach-Object { $_.name }) -join ', '
        throw "ikore-mcp must remain std-only (no gpui, tokio, rusqlite, external or local crate dependencies); found: $depNames."
    }

    # Text policy leaf (decisions 4-Q7, 4-Q14): among local crates, only ikore-contracts
    # is allowed, and gpui is forbidden across normal, build, dev, and optional edges.
    foreach ($dependency in $textPolicy[0].dependencies) {
        if ($dependency.name -eq 'gpui' -or
            (($dependency.path -or $dependency.name -like 'ikore-*') -and $dependency.name -ne 'ikore-contracts')) {
            throw "ikore-text-policy has a forbidden dependency on $($dependency.name), including normal/build/dev/optional edges."
        }
    }

    # Sky boundary (decisions 3-Q1, 4-Q7, 4-Q14): among local crates, only direct
    # dependency on ikore-text-policy is allowed (chain ikore-sky -> ikore-text-policy ->
    # ikore-contracts), and gpui is forbidden across normal, build, dev, and optional edges.
    foreach ($dependency in $sky[0].dependencies) {
        if ($dependency.name -eq 'gpui' -or
            (($dependency.path -or $dependency.name -like 'ikore-*') -and $dependency.name -ne 'ikore-text-policy')) {
            throw "ikore-sky has a forbidden dependency on $($dependency.name), including normal/build/dev/optional edges."
        }
    }

    # The only allowed local edge is terminal -> contracts, whose complete
    # dependency set was checked above. This rules out indirect local cycles too.
    foreach ($dependency in $terminal[0].dependencies) {
        if ($dependency.name -in @('ikore-core', 'ikore-ui', 'ikore-app', 'ikore-test-support', 'gpui') -or
            ($dependency.path -and $dependency.name -ne 'ikore-contracts')) {
            throw "ikore-terminal has a forbidden dependency on $($dependency.name), including build/dev edges."
        }
    }
    # Voice is a leaf: no local crate at all, so the host can depend on it
    # without the speech runtime ever reaching back into the app or GPUI.
    foreach ($dependency in $voice[0].dependencies) {
        if ($dependency.name -eq 'gpui' -or $dependency.path) {
            throw "ikore-voice has a forbidden dependency on $($dependency.name), including build/dev edges."
        }
    }
    # Media is a leaf too, over what Windows already has: nothing but its bindings.
    $media = @($metadata.packages | Where-Object { $_.name -eq 'ikore-media' -and $null -eq $_.source })
    if ($media.Count -ne 1) { throw 'The workspace must contain exactly one ikore-media package.' }
    foreach ($dependency in $media[0].dependencies) {
        if ($dependency.name -ne 'windows') {
            throw "ikore-media may depend only on the windows bindings; found $($dependency.name)."
        }
    }
    # The test database template (ikore-core feature `test-db-template`) must never
    # reach a shipped build: only [dev-dependencies] may enable it.
    foreach ($package in $metadata.packages) {
        foreach ($dependency in $package.dependencies) {
            if ($dependency.name -eq 'ikore-core' -and $dependency.kind -ne 'dev' -and
                @($dependency.features) -contains 'test-db-template') {
                throw "$($package.name) enables ikore-core/test-db-template outside [dev-dependencies]."
            }
        }
        foreach ($feature in $package.features.PSObject.Properties) {
            if (@($feature.Value) -contains 'ikore-core/test-db-template') {
                throw "$($package.name) feature '$($feature.Name)' enables ikore-core/test-db-template; only [dev-dependencies] may."
            }
        }
    }
    Write-Output 'Crate boundaries passed: core is UI-independent; contracts are independent; ikore-mcp is std-only; sky -> text-policy -> contracts, terminal, and voice have no dependency on the host or GPUI; the test database template is dev-only.'
}
finally {
    Pop-Location
}
