@echo off
:: Add cmake to PATH and run cargo check
set "PATH_CMAKE=C:\Program Files\CMake\bin"
if not "%PATH_CMAKE%"=="%PATH_CMAKE%" goto :already_has_it
echo Adding cmake to PATH...
set PATH=%PATH_CMAKE%;%PATH%
:already_has_it
echo.
echo cmake version:
cmake --version
echo.
echo Running cargo check --package ui (this works without cmake)...
cargo check --package ui
echo.
pause