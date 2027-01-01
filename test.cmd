@echo off
cd /d "%~dp0"
call "%ProgramFiles%\Microsoft Visual Studio\18\Community\Common7\Tools\VsDevCmd.bat" -arch=x64
cargo test --release --locked
if errorlevel 1 exit /b 1
cargo test --release --locked memory::retained_bytes -- --ignored --nocapture --test-threads=1
