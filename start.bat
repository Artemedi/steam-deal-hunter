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
where python >nul 2>nul && set "PYCMD=python"
if not defined PYCMD (
    where py >nul 2>nul && set "PYCMD=py -3"
)
if not defined PYCMD (
    echo [ERROR] Neither uv nor Python 3.11+ was found in PATH.
    echo Install Python 3.11+ or uv, or use steam-deal-hunter-win64.exe instead.
    pause >nul
    exit /b 1
)

if not exist ".venv\Scripts\python.exe" (
    echo Creating virtual environment (.venv)...
    %PYCMD% -m venv .venv
    if errorlevel 1 goto fail
    echo Installing dependencies...
    ".venv\Scripts\python.exe" -m pip install --upgrade pip
    ".venv\Scripts\python.exe" -m pip install .
    if errorlevel 1 goto fail
)

".venv\Scripts\python.exe" run.py --host 127.0.0.1 --port 8765 --open %*

:end
if errorlevel 1 goto fail
exit /b 0

:fail
echo.
echo Failed to start Steam Deal Hunter. Press any key to exit.
pause >nul
exit /b 1
