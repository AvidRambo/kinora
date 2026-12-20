# The Windows download: Kinora.exe and libmpv-2.dll in a folder, zipped.
param([string]$Version)
$ErrorActionPreference = 'Stop'
Set-Location C:\build\kinora
Remove-Item -Recurse -Force dist -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force dist\Kinora | Out-Null
Copy-Item target\release\kinora.exe dist\Kinora\Kinora.exe
Copy-Item C:\build\mpv\libmpv-2.dll dist\Kinora\
Compress-Archive -Force -Path dist\Kinora -DestinationPath "dist\Kinora-$Version-windows-x64.zip"
"packed: $((Get-Item "dist\Kinora-$Version-windows-x64.zip").Length) bytes"
