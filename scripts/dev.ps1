param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('server', 'client')]
    [string]$Mode
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

$MingwBin = if ($env:MINGW_BIN) { $env:MINGW_BIN } else { 'C:\msys64\mingw64\bin' }
$Gcc = Join-Path $MingwBin 'x86_64-w64-mingw32-gcc.exe'
if (-not (Test-Path $Gcc)) { throw "未找到 MinGW-w64 GCC：$Gcc" }

$WrapperDir = Join-Path $Root 'scripts\winres-bin'
New-Item -ItemType Directory -Force -Path $WrapperDir | Out-Null
$WrapperExe = Join-Path $WrapperDir 'windres.exe'
if (-not (Test-Path $WrapperExe)) {
    $env:RUSTUP_TOOLCHAIN = '1.100.1-x86_64-pc-windows-gnu'
    & rustc -C "linker=$Gcc" -O (Join-Path $Root 'scripts\windres-wrapper.rs') -o $WrapperExe
    if ($LASTEXITCODE -ne 0) { throw '编译 windres 包装器失败' }
    Remove-Item Env:RUSTUP_TOOLCHAIN -ErrorAction SilentlyContinue
}
$env:PATH = "$WrapperDir;$MingwBin;$env:PATH"

$Package = if ($Mode -eq 'server') { 'mocha-server' } else { 'mocha-client' }
cargo run -p $Package
