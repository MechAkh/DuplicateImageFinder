@echo off
REM ===================================================================
REM  Duplicate Image Finder V2 - Windows build script
REM  Double-click this file, or run it in a Command Prompt.
REM  Requires the Rust toolchain (rustup, MSVC) and the WebView2 runtime.
REM  Produces:  dist\DuplicateImageFinderV2.exe   (single standalone file)
REM ===================================================================

setlocal
cd /d "%~dp0"
set "CARGO_TARGET_DIR=%cd%\target"
if not defined CARGO_BUILD_JOBS set "CARGO_BUILD_JOBS=4"

echo.
echo [1/3] Checking cargo...
set "CARGO=cargo"
where cargo >nul 2>nul
if errorlevel 1 set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
"%CARGO%" --version
if errorlevel 1 (
    echo  ERROR: cargo was not found on PATH or in %%USERPROFILE%%\.cargo\bin.
    echo  Install Rust from https://rustup.rs/ and re-run this.
    pause
    exit /b 1
)

echo.
echo [2/3] Building DuplicateImageFinderV2.exe (release)...
"%CARGO%" build --release -p dupapp --bin DuplicateImageFinderV2
if errorlevel 1 (
    echo  ERROR: cargo build failed.
    pause
    exit /b 1
)

echo.
echo [3/3] Copying to dist\ ...
if not exist dist mkdir dist
copy /y "%CARGO_TARGET_DIR%\release\DuplicateImageFinderV2.exe" "dist\DuplicateImageFinderV2.exe" >nul
if errorlevel 1 (
    echo  ERROR: could not copy the exe to dist\. Is the app still running?
    pause
    exit /b 1
)
for %%F in ("dist\DuplicateImageFinderV2.exe") do set "SIZE=%%~zF"

echo.
echo ===================================================================
echo  DONE.  Your program is here:
echo     %cd%\dist\DuplicateImageFinderV2.exe   (%SIZE% bytes)
echo  You can copy that single .exe anywhere and run it.
echo ===================================================================
pause
endlocal
