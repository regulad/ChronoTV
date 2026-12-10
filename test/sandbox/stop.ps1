# Stops what a run of run.ps1 or screenshots.ps1 left behind, where the run
# was ended before it could: the sandboxes it started, their windows and
# Windows Sandbox's server, on the desktop that nothing shows. Those scripts
# refuse to start until it's gone. Run on the host, in PowerShell 7:
#
#   pwsh test/sandbox/stop.ps1
#
# It stops only what a run recorded as its own (host.ps1), and exits 1 if
# anything of a run is still there afterward.

. (Join-Path $PSScriptRoot 'host.ps1')
Stop-HiddenRun
'Nothing of a run is left.'
