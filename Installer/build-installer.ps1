$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = Join-Path $here '..'
$pub  = Join-Path $here 'publish'
# versao do Cargo.toml
$toml = Get-Content (Join-Path $root 'Cargo.toml') -Raw
if ($toml -match '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') { $ver = $Matches[1] } else { throw 'Versao nao encontrada no Cargo.toml' }
Write-Host "Versao do VelozBrowser: $ver"

# cargo precisa do dlltool/windres do MSYS2 no PATH (windows-sys gnu + icone)
$cargo = "$env:USERPROFILE\.cargo\bin\cargo.exe"
$env:PATH = "C:\msys64\ucrt64\bin;$env:USERPROFILE\.cargo\bin;$env:PATH"
if (Test-Path $pub) { Remove-Item -Recurse -Force $pub }
Push-Location $root
& $cargo build --release --locked
if ($LASTEXITCODE -ne 0) { throw "cargo build falhou ($LASTEXITCODE)" }
New-Item -ItemType Directory -Force $pub | Out-Null
Copy-Item (Join-Path $root 'target\release\velozbrowser.exe') $pub
# WebView2Loader.dll (target gnu linka dinamico; precisa ficar ao lado do exe)
$wv2 = Get-ChildItem "$env:USERPROFILE\.cargo\registry\src" -Recurse -Filter 'WebView2Loader.dll' |
    Where-Object { $_.FullName -match 'x64' } | Select-Object -First 1
if (-not $wv2) { throw 'WebView2Loader.dll nao encontrado no cargo registry' }
Copy-Item $wv2.FullName (Join-Path $pub 'WebView2Loader.dll')
Pop-Location

$iscc = @(
    (Join-Path $here '..\..\_build_tools\innosetup\ISCC.exe'),
    (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
    'C:\Program Files (x86)\Inno Setup 6\ISCC.exe',
    'C:\Program Files\Inno Setup 6\ISCC.exe',
    'C:\Users\Usuario\Documents\Qoder\2026-12-23\ec13c481\_build_tools\innosetup\ISCC.exe'
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'ISCC.exe do Inno Setup nao encontrado.' }

& $iscc "/DMyAppVersion=$ver" (Join-Path $here 'VelozBrowser.iss')
if ($LASTEXITCODE -ne 0) { throw "ISCC falhou ($LASTEXITCODE)" }

$setup = Join-Path $here "Output\VelozBrowser-Setup-$ver.exe"
Copy-Item $setup (Join-Path $here "..\VelozBrowser-Setup-$ver.exe") -Force
Write-Host "Instalador gerado: $setup"
