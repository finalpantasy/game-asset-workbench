param(
    [Parameter(Mandatory)] [string]$Gaw,
    [Parameter(Mandatory)] [string]$Fixture
)

$ErrorActionPreference = 'Stop'
$binary = (Resolve-Path -LiteralPath $Gaw).Path
$fixturePath = (Resolve-Path -LiteralPath $Fixture).Path
$root = Join-Path ([IO.Path]::GetTempPath()) ('gaw-prop-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
$stock = Join-Path $root 'stock.glb'
$edited = Join-Path $root 'painted.glb'
$roundtrip = Join-Path $root 'reopened.glb'
$paint = Join-Path $fixturePath 'crate-paint.png'
Copy-Item -LiteralPath (Join-Path $fixturePath 'stock.glb') -Destination $stock

function Invoke-GawJson([string[]]$Arguments) {
    $result = & $binary --project $root @Arguments
    if ($LASTEXITCODE -ne 0) { throw "GAW $($Arguments[0]) exited with $LASTEXITCODE" }
    return ($result -join "`n") | ConvertFrom-Json
}

function Get-Sha256([string]$Path) {
    $algorithm = [Security.Cryptography.SHA256]::Create()
    $stream = [IO.File]::OpenRead($Path)
    try {
        return [BitConverter]::ToString($algorithm.ComputeHash($stream)).Replace('-', '')
    } finally {
        $stream.Dispose()
        $algorithm.Dispose()
    }
}

$project = Invoke-GawJson @('project', '--json')
if (!$project.portable -or $project.game_root) { throw 'Prop test did not select a portable project without a game root.' }
$before = Invoke-GawJson @('report', $stock, '--json')
if ($before.triangles -ne 12) { throw 'GAW did not open the twelve-triangle crate.' }
$save = Invoke-GawJson @('swap', $stock, '--image', 'crate', '--png', $paint, '--out', $edited, '--json')
if (!$save.verified -or $save.changed_pixels -ne 64) { throw 'The texture edit did not save exactly 64 changed pixels.' }
$diff = Invoke-GawJson @('compare', $stock, $edited, '--json')
if ($diff.changed_pixels -ne 64 -or @($diff.meshes).Count -ne 1 -or $diff.meshes[0].status -ne 'same') {
    throw 'The diff did not confirm 64 changed pixels and unchanged geometry.'
}
& $binary --project $root roundtrip $edited --out $roundtrip | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'The saved GLB could not be reopened.' }
$hash = Get-Sha256 $roundtrip
if ($hash -ne (Get-Sha256 $edited)) { throw 'Reopened GLB changed bytes.' }
$receipt = [ordered]@{
    report_dir = $root
    os = [Environment]::OSVersion.VersionString
    game_root = $project.game_root
    binary_sha256 = Get-Sha256 $binary
    fixture_sha256 = Get-Sha256 $stock
    triangles = $before.triangles
    changed_pixels = $diff.changed_pixels
    mesh_unchanged = $true
    roundtrip_sha256 = $hash
    passed = $true
}
$json = $receipt | ConvertTo-Json
$json | Set-Content -LiteralPath (Join-Path $root 'receipt.json') -Encoding UTF8
$json
