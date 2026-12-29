@echo off
chcp 65001 >nul
cd /d "%~dp0"
echo Starting Steam Deal Hunter...

if exist "steam-deal-hunter.exe" (
    echo Using standalone Rust binary: steam-deal-hunter.exe
    "steam-deal-hunter.exe" --host 127.0.0.1 --open %*
    goto end
)

if exist "target\release\steam-deal-hunter.exe" (
    echo Using compiled Rust binary: target\release\steam-deal-hunter.exe
    "target\release\steam-deal-hunter.exe" --host 127.0.0.1 --open %*
    goto end
)

where cargo >nul 2>nul
if %errorlevel%==0 (
    echo Rust binary not found; building release binary with cargo...
    cargo build --release
    if errorlevel 1 goto fail
    "target\release\steam-deal-hunter.exe" --host 127.0.0.1 --open %*
    goto end
)

echo [ERROR] steam-deal-hunter.exe not found and Cargo is not installed.
echo Download the standalone .exe from https://github.com/Artemedi/steam-deal-hunter/releases/latest
echo or install Rust from https://rustup.rs and run: cargo build --release
pause
exit /b 1

:end
if errorlevel 1 goto fail
exit /b 0

:fail
echo.
echo Failed to start Steam Deal Hunter.
pause
exit /b 1
