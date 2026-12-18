@echo off
rem Use bundled Python and the existing local Freefall MCP bridge.
rem FREEFALL_PORT is the optional explicit brain port override.
"%~dp0..\brain\python\python.exe" -I -B -m freefall.cli mcp %*
