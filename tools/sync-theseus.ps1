$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$work = Join-Path $root 'work'
$backend = Join-Path $work 'theseus'
$patch = Join-Path $PSScriptRoot 'theseus-endling.patch'
$commit = 'e469cf383df842044c3ec161429c7b756bbdaa04'
$sha256 = '03e2ee0e9374a94557889fa81e3003131133a53253ae86f5c9133a96c6e348f6'
$stamp = "$commit $((Get-FileHash -LiteralPath $patch).Hash)"
$stampFile = Join-Path $backend '.endling-source'

if ((Test-Path -LiteralPath (Join-Path $backend 'packages/app-lib/Cargo.toml')) -and
    (Test-Path -LiteralPath $stampFile) -and (Get-Content -Raw -LiteralPath $stampFile).Trim() -eq $stamp) {
    return
}

New-Item -ItemType Directory -Force -Path $work | Out-Null
if ((Get-Item -LiteralPath $work -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw 'The launcher work directory must be a regular directory.'
}
$archive = Join-Path $work "theseus-$commit.tar.gz"
if (!(Test-Path -LiteralPath $archive) -or (Get-FileHash -LiteralPath $archive).Hash -ne $sha256) {
    Invoke-WebRequest -UseBasicParsing -Uri "https://codeload.github.com/modrinth/code/tar.gz/$commit" -OutFile $archive
}
if ((Get-FileHash -LiteralPath $archive).Hash -ne $sha256) {
    throw 'The downloaded Theseus source failed its checksum.'
}

$lock = [IO.File]::Open((Join-Path $work '.theseus-bootstrap.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
try {
    if ((Test-Path -LiteralPath $stampFile) -and (Get-Content -Raw -LiteralPath $stampFile).Trim() -eq $stamp) {
        if (Test-Path -LiteralPath (Join-Path $backend 'packages/app-lib/Cargo.toml')) {
            return
        }
    }
    $generatedMarker = Join-Path $backend '.endling-generated'
    if (Test-Path -LiteralPath $backend) {
        $directory = Get-Item -LiteralPath $backend -Force
        if (!$directory.PSIsContainer -or $directory.Name -ne 'theseus' -or
            !$directory.Parent.FullName.Equals((Resolve-Path -LiteralPath $work).Path, [StringComparison]::OrdinalIgnoreCase) -or
            ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            (!(Test-Path -LiteralPath $generatedMarker) -and !(Test-Path -LiteralPath $stampFile))) {
            throw 'The existing Theseus directory is outside the generated launcher cache.'
        }
        Remove-Item -LiteralPath $directory.FullName -Recurse -Force
    }
    New-Item -ItemType Directory -Path $backend | Out-Null
    Set-Content -LiteralPath $generatedMarker -Value $commit -NoNewline
    tar -xzf $archive --exclude='*/.dockerignore' --strip-components=1 -C $backend
    if ($LASTEXITCODE -ne 0) { throw 'Could not extract the pinned Theseus source.' }
    git -c core.longpaths=true -c core.autocrlf=false -C $root apply --directory='work/theseus' $patch
    if ($LASTEXITCODE -ne 0) { throw 'Could not apply the Endling Theseus sign-in patch.' }
    Copy-Item -LiteralPath (Join-Path $backend 'packages/app-lib/.env.prod') -Destination (Join-Path $backend 'packages/app-lib/.env')
    Set-Content -LiteralPath $stampFile -Value $stamp -NoNewline
} finally {
    $lock.Dispose()
}
