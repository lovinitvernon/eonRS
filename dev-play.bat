@echo off
rem dev-play.bat: play eonRS in a window and record the session as a replay.
rem Developer tool. See docs\dev-play.md for what it does, in plain words.
setlocal EnableExtensions
cd /d "%~dp0"

set "CONFIG=dev-play.local.ini"
set "ORIG="
set "HAVE_CONFIG="

where cargo >nul 2>nul
if errorlevel 1 (
    echo Rust's cargo was not found. Install Rust from https://rustup.rs and run this again.
    goto :end
)

if exist "%CONFIG%" (
    set "HAVE_CONFIG=1"
    for /f "usebackq tokens=1,* delims==" %%a in ("%CONFIG%") do (
        if /i "%%a"=="orig" set "ORIG=%%b"
    )
)
if defined HAVE_CONFIG goto :check

:ask
echo.
echo Which game folder should eonRS play?
echo   This is the prepared game folder (it holds exefs\code.bin), not the .3ds or .cia file.
echo   The eonRS launcher prepares it; by default it is in your eonRS work folder under data\as-v1.4.
echo   Press Enter without typing anything to use the folder this build was made from.
set "ORIG="
set /p "ORIG=Game folder: "
if defined ORIG set "ORIG=%ORIG:"=%"

:check
if not defined ORIG goto :save
if exist "%ORIG%\exefs\code.bin" goto :save
if exist "%ORIG%\code.bin" goto :save
echo.
echo "%ORIG%" does not look like a prepared game folder (no exefs\code.bin inside).
echo If it is a .3ds or .cia file, prepare it with the eonRS launcher first.
set "HAVE_CONFIG="
goto :ask

:save
if defined HAVE_CONFIG goto :build
> "%CONFIG%" echo orig=%ORIG%
echo Saved to %CONFIG%. Delete that file to choose another folder.

:build

set "ORIG_ARG="
if defined ORIG set ORIG_ARG=--orig "%ORIG%"

echo.
echo Building the developer version if needed (the first build takes a long time)...
cargo build --release -p eonrs-boot --features dev
if errorlevel 1 (
    echo.
    echo The build failed; see the messages above.
    goto :end
)

echo.
echo Starting. The window title shows REC and the replay file name.
echo Press F5 in the window to mark a checkpoint. Close the window to stop and save.
echo.
cargo run --release -q -p eonrs-boot --features dev -- --window --dev-record %ORIG_ARG% %*

:end
echo.
pause
endlocal
