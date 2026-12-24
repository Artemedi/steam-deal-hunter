@echo off
chcp 65001 >nul
set "PYTHONHOME="
set "PYTHONPATH="
cd /d "%~dp0"
echo Starting Steam Deal Hunter...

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
    echo [ERROR] Neither uv nor Python 3.11+ was found in PATH.
    echo Please install Python 3.11+ from https://www.python.org/downloads/
    echo or install uv from https://docs.astral.sh/uv/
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
