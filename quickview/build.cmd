@echo off
setlocal
rem QuickView build helper for Windows machines without Visual Studio.
rem Uses the rustup GNU toolchain (as linker driver) plus a minimal MinGW-w64
rem binutils set (as.exe / dlltool.exe, fetched once by tools\setup-mingw.ps1)
rem and redirects the build output to an ASCII-only directory, because mingw
rem binutils cannot open non-ASCII (e.g. Chinese) workspace paths.
rem
rem Usage:
rem   build.cmd             build release and copy to dist\quickview.exe
rem   build.cmd test        run unit tests (release)
rem   build.cmd check       fast compile check
rem   build.cmd <cargo args...>   pass everything through to cargo

set "TOOLCHAIN=stable-x86_64-pc-windows-gnu"
if "%CARGO_TARGET_DIR%"=="" set "CARGO_TARGET_DIR=%LOCALAPPDATA%\quickview-target"

for /f "usebackq delims=" %%i in (`rustc +%TOOLCHAIN% --print sysroot 2^>nul`) do set "SYSROOT=%%i"
if "%SYSROOT%"=="" (
  echo [QuickView] rustup toolchain %TOOLCHAIN% not found.
  echo [QuickView] Install it with: rustup toolchain install %TOOLCHAIN%
  exit /b 1
)

set "MINGW_BIN=%SYSROOT%\lib\rustlib\x86_64-pc-windows-gnu\bin"
set "MSYS_BIN=%LOCALAPPDATA%\quickview-tools\msys-mingw64\mingw64\bin"
set "PATH=%MSYS_BIN%;%MINGW_BIN%\self-contained;%MINGW_BIN%;%PATH%"
if not exist "%MSYS_BIN%\as.exe" (
  echo [QuickView] MinGW binutils not found in %MSYS_BIN%
  echo [QuickView] Run once: powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\setup-mingw.ps1"
  exit /b 1
)
set "DIST_DIR=%~dp0dist"

if "%~1"=="" goto build
if /i "%~1"=="test" goto test
if /i "%~1"=="check" goto check
goto raw

:check
cargo +%TOOLCHAIN% check %2 %3 %4 %5 %6 %7 %8 %9
exit /b %ERRORLEVEL%

:test
cargo +%TOOLCHAIN% test --release %2 %3 %4 %5 %6 %7 %8 %9
exit /b %ERRORLEVEL%

:build
cargo +%TOOLCHAIN% build --release
if errorlevel 1 exit /b 1
if not exist "%DIST_DIR%" mkdir "%DIST_DIR%"
copy /Y "%CARGO_TARGET_DIR%\release\quickview.exe" "%DIST_DIR%\quickview.exe" >nul
if errorlevel 1 exit /b 1
echo.
echo Built: %DIST_DIR%\quickview.exe
for %%F in ("%DIST_DIR%\quickview.exe") do echo Size: %%~zF bytes
echo Next: "%DIST_DIR%\quickview.exe" --install
exit /b 0

:raw
cargo +%TOOLCHAIN% %*
exit /b %ERRORLEVEL%
