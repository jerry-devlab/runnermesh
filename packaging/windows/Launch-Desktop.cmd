@echo off
setlocal EnableExtensions

set "INSTALL_ROOT=%LOCALAPPDATA%\RunnerMesh"
if not "%~1"=="" set "INSTALL_ROOT=%~1"

set "DESKTOP_EXE=%INSTALL_ROOT%\bin\runnermesh-desktop.exe"
if not exist "%DESKTOP_EXE%" (
    echo [RunnerMesh] ERROR: RunnerMesh Desktop is not installed at "%DESKTOP_EXE%". 1>&2
    echo [RunnerMesh] Run Install.cmd first, or verify your active RunnerMesh slot includes Desktop. 1>&2
    exit /b 1
)

start "" "%DESKTOP_EXE%" %2 %3 %4
exit /b 0
