$ErrorActionPreference = 'Stop'
& (Join-Path $PSScriptRoot 'tools/sync-theseus.ps1')
$manifest = Join-Path $PSScriptRoot 'rust/Cargo.toml'
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot 'work/rust-target' }
$output = Join-Path $PSScriptRoot 'out/rust'
New-Item -ItemType Directory -Force -Path $output | Out-Null
$messages = cargo build --locked --release --manifest-path $manifest --target-dir $target --message-format=json-render-diagnostics
if ($LASTEXITCODE -ne 0) { throw 'Endling Rust launcher compilation failed.' }
$exe = $messages | ForEach-Object {
    $message = $_ | ConvertFrom-Json
    if ($message.reason -eq 'compiler-artifact' -and $message.target.name -eq 'endling-launcher' -and $message.executable) {
        $message.executable
    }
} | Select-Object -Last 1
if (!$exe) { throw 'Cargo did not return the Endling launcher executable.' }
$launcher = Join-Path $output 'Endling Launcher.exe'
Copy-Item -LiteralPath $exe -Destination $launcher -Force
Write-Output $launcher
