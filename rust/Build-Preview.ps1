#Requires -Version 7.0
[CmdletBinding()]
param([switch]$Offline)

# Compatibility entry point for the former preview build.
& (Join-Path $PSScriptRoot 'Build.ps1') -Offline:$Offline
