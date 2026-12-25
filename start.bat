@echo off
chcp 65001 >nul
set "PYTHONHOME="
set "PYTHONPATH="
cd /d "%~dp0"
echo Starting Steam Deal Hunter...

if exist "steam-deal-hunter.exe" (
    echo Using standalone Rust binary: steam-deal-hunter.exe
    "steam-deal-hunter.exe" --host 127.0.0.1 --port 8765 --open %*
    goto end
)

if exist "target\release\steam-deal-hunter.exe" (
    echo Using compiled Rust binary: target\release\steam-deal-hunter.exe
    "target\release\steam-deal-hunter.exe" --host 127.0.0.1 --port 8765 --open %*
    goto end
)

echo Rust binary not found; falling back to Python backend...

where uv >nul 2>nul
if %errorlevel%==0 (
    uv run python run.py --host 127.0.0.1 --port 8765 --open %*
    goto end
)

set "PYCMD="
py -3 --version >nul 2>nul
if %errorlevel%==0 set "PYCMD=py -3"
if not defined PYCMD (
    python --version >nul 2>nul
    if not errorlevel 1 set "PYCMD=python"
)
if not defined PYCMD (
    echo [ERROR] Neither steam-deal-hunter.exe nor uv/Python 3.11+ was found.
    echo Download the single .exe from GitHub Releases, or install Python 3.11+ / uv.
    pause
    exit /b 1
)

if exist ".venv\.installed" goto run_app

if not exist ".venv\Scripts\python.exe" (
    echo Creating virtual environment in .venv...
    %PYCMD% -m venv .venv
    if errorlevel 1 goto fail
)
echo Installing dependencies...
".venv\Scripts\python.exe" -m pip install --upgrade pip
".venv\Scripts\python.exe" -m pip install -e .
if errorlevel 1 goto fail
type nul > ".venv\.installed"

:run_app
".venv\Scripts\python.exe" run.py --host 127.0.0.1 --port 8765 --open %*

:end
if errorlevel 1 goto fail
exit /b 0

:fail
echo.
echo Failed to start Steam Deal Hunter.
pause
exit /b 1
