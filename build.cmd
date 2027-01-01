@echo off
cd /d "%~dp0"
call "%ProgramFiles%\Microsoft Visual Studio\18\Community\Common7\Tools\VsDevCmd.bat" -arch=x64
cargo build --release --locked || exit /b 1
copy /y target\release\forma.exe Forma.exe
