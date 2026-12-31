param(
    [switch]$Debug
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

$MingwBin = if ($env:MINGW_BIN) { $env:MINGW_BIN } else { 'C:\msys64\mingw64\bin' }
$Gcc = Join-Path $MingwBin 'x86_64-w64-mingw32-gcc.exe'
if (-not (Test-Path $Gcc)) {
    $cmd = Get-Command x86_64-w64-mingw32-gcc.exe -ErrorAction SilentlyContinue
    if (-not $cmd) { throw '未找到 MinGW-w64 GCC，请安装 MSYS2 mingw-w64-gcc 或设置 MINGW_BIN。' }
    $MingwBin = Split-Path -Parent $cmd.Source
    $Gcc = Join-Path $MingwBin 'x86_64-w64-mingw32-gcc.exe'
}

$WrapperDir = Join-Path $Root 'scripts\winres-bin'
New-Item -ItemType Directory -Force -Path $WrapperDir | Out-Null
$WrapperExe = Join-Path $WrapperDir 'windres.exe'
$WrapperSource = Join-Path $Root 'scripts\windres-wrapper.rs'
if (-not (Test-Path $WrapperExe) -or (Get-Item $WrapperSource).LastWriteTime -gt (Get-Item $WrapperExe).LastWriteTime) {
    $env:RUSTUP_TOOLCHAIN = '1.100.1-x86_64-pc-windows-gnu'
    & rustc -C "linker=$Gcc" -O $WrapperSource -o $WrapperExe
    if ($LASTEXITCODE -ne 0) { throw '编译 windres 包装器失败' }
    Remove-Item Env:RUSTUP_TOOLCHAIN -ErrorAction SilentlyContinue
}
$env:PATH = "$WrapperDir;$MingwBin;$env:PATH"

if ($Debug) {
    $Profile = 'debug'
    cargo build -p mocha-server -p mocha-client
} else {
    $Profile = 'release'
    cargo build --release -p mocha-server -p mocha-client
}
if ($LASTEXITCODE -ne 0) { throw '内层程序编译失败' }

$env:MOCHA_INNER_PROFILE = $Profile
cargo build --release -p mocha-portable-server -p mocha-portable-client
if ($LASTEXITCODE -ne 0) { throw '便携启动器编译失败' }
Remove-Item Env:MOCHA_INNER_PROFILE -ErrorAction SilentlyContinue

$ServerDir = Join-Path $Root 'dist\server'
$ClientDir = Join-Path $Root 'dist\client'
New-Item -ItemType Directory -Force -Path $ServerDir, $ClientDir | Out-Null
$ServerOut = Join-Path $ServerDir '摩卡局域网考试系统-服务端.exe'
$ClientOut = Join-Path $ClientDir '摩卡局域网考试系统-客户端.exe'
Copy-Item -Force "target\x86_64-pc-windows-gnu\release\mocha-portable-server.exe" $ServerOut
Copy-Item -Force "target\x86_64-pc-windows-gnu\release\mocha-portable-client.exe" $ClientOut
Get-Item $ServerOut, $ClientOut | Select-Object FullName, Length
