# Instala nictalope en Windows desde el código.
# Uso (PowerShell):  .\scripts\install.ps1
# Compila, copia nictalope.exe a %LOCALAPPDATA%\Programs\nictalope y crea el acceso directo del Menú Inicio.
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"(.+)"' | Select-Object -First 1).Matches.Groups[1].Value
Write-Host "› compilando nictalope $version"
cargo build --release

$dest = Join-Path $env:LOCALAPPDATA "Programs\nictalope"
New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item target\release\nictalope.exe (Join-Path $dest "nictalope.exe") -Force
& (Join-Path $dest "nictalope.exe") --export-icon (Join-Path $dest "nictalope.ico") 256

$startMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
$shell = New-Object -ComObject WScript.Shell
$link = $shell.CreateShortcut((Join-Path $startMenu "nictalope.lnk"))
$link.TargetPath = Join-Path $dest "nictalope.exe"
$link.IconLocation = Join-Path $dest "nictalope.ico"
$link.WorkingDirectory = $env:USERPROFILE
$link.Description = "Terminal para trabajar con agentes de IA"
$link.Save()

Write-Host "✓ instalado en $dest y en el Menú Inicio"
Write-Host "  Para fijarlo en la barra de tareas: ábrelo, clic derecho en su ícono › Anclar a la barra de tareas."
