@echo off
rem Everything on one line: the update may replace this file while it runs.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\golem.ps1" update & exit /b
