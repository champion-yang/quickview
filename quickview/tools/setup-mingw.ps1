# Downloads a minimal MinGW-w64 binutils set (as.exe / dlltool.exe / ld.exe and their DLLs)
# from the MSYS2 mingw64 repository into %LOCALAPPDATA%\quickview-tools.
#
# Why: the rustup GNU toolchain ships a gcc driver usable as a linker, but it does not
# include `as.exe`; rustc needs `dlltool` + `as` to build import libraries for
# `#[link(kind = "raw-dylib")]` crates (windows-sys, parking_lot_core, getrandom, ...).
#
# Usage:  powershell -NoProfile -ExecutionPolicy Bypass -File tools\setup-mingw.ps1
$ErrorActionPreference = 'Stop'

$base = Join-Path $env:LOCALAPPDATA 'quickview-tools'
$dl   = Join-Path $base 'dl'
$dest = Join-Path $base 'msys-mingw64'
New-Item -ItemType Directory -Force -Path $dl, $dest | Out-Null

$repo = 'https://repo.msys2.org/mingw/mingw64/'
$packages = @(
    'mingw-w64-x86_64-binutils-2.47-5-any.pkg.tar.zst',
    'mingw-w64-x86_64-gettext-runtime-1.0-2-any.pkg.tar.zst',
    'mingw-w64-x86_64-zlib-ng-compat-2.3.3-5-any.pkg.tar.zst',
    'mingw-w64-x86_64-zstd-1.6.0-1-any.pkg.tar.zst',
    'mingw-w64-x86_64-libiconv-1.19.1-1-any.pkg.tar.zst'
)

$curl = Join-Path $env:SystemRoot 'System32\curl.exe'
$tar  = Join-Path $env:SystemRoot 'System32\tar.exe'

foreach ($pkg in $packages) {
    $file = Join-Path $dl $pkg
    if (-not (Test-Path $file) -or ((Get-Item $file).Length -lt 10000)) {
        Write-Host "Downloading $pkg ..."
        & $curl -L --fail -sS -o $file ($repo + $pkg)
        if ($LASTEXITCODE -ne 0) { throw "curl failed for $pkg" }
    }
    Write-Host "Extracting $pkg ..."
    & $tar -xf $file -C $dest
    if ($LASTEXITCODE -ne 0) { throw "tar failed for $pkg" }
}

# libgcc_s_seh-1.dll and libwinpthread-1.dll are already shipped with the rustup GNU toolchain.
$sysroot = (& rustc +stable-x86_64-pc-windows-gnu --print sysroot).Trim()
if ($LASTEXITCODE -ne 0 -or -not $sysroot) {
    throw 'rustup toolchain stable-x86_64-pc-windows-gnu not found. Run: rustup toolchain install stable-x86_64-pc-windows-gnu'
}
$rustBin = Join-Path $sysroot 'lib\rustlib\x86_64-pc-windows-gnu\bin'
$msysBin = Join-Path $dest 'mingw64\bin'
foreach ($dll in @('libgcc_s_seh-1.dll', 'libwinpthread-1.dll')) {
    Copy-Item -Force (Join-Path $rustBin $dll) (Join-Path $msysBin $dll)
}

$as = Join-Path $msysBin 'as.exe'
$dlltool = Join-Path $msysBin 'dlltool.exe'
if ((Test-Path $as) -and (Test-Path $dlltool)) {
    Write-Host "OK: MinGW binutils ready in $msysBin"
} else {
    throw "extraction finished but as.exe / dlltool.exe not found in $msysBin"
}
