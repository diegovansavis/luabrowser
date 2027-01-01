#define MyAppName "Lua Browser"
#ifndef MyAppVersion
  #define MyAppVersion "1.4.9"
#endif
#define MyAppPublisher "Lua Browser"
#define MyAppExeName "velozbrowser.exe"

[Setup]
AppId={{7A2E4B1C-9D3F-4E5A-B8C6-1D2E3F4A5B6C}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
; navegador e por usuario: nao pede administrador
DefaultDirName={localappdata}\Programs\VelozBrowser
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir=Output
OutputBaseFilename=VelozBrowser-Setup-{#MyAppVersion}
SetupIconFile=..\Assets\app.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=no
RestartApplications=no
ShowLanguageDialog=no
VersionInfoVersion={#MyAppVersion}.0
VersionInfoProductName={#MyAppName}
VersionInfoDescription=Lua Browser - Instalador pequeno (baixa do GitHub)
VersionInfoCopyright={#MyAppPublisher}

[Languages]
Name: "brazilian"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
Name: "desktopicon"; Description: "Criar atalho na área de trabalho"; GroupDescription: "Atalhos:"

[Files]
; Arquivos baixados e conferidos em PrepareToInstall. O Inno copia um a um
; e mostra erro de verdade se a copia falhar, sem concluir pela metade.
Source: "{tmp}\vz_stage\velozbrowser.exe"; DestDir: "{app}"; Flags: external ignoreversion
Source: "{tmp}\vz_stage\WebView2Loader.dll"; DestDir: "{app}"; Flags: external ignoreversion

[InstallDelete]
Type: files; Name: "{autoprograms}\VelozBrowser.lnk"
Type: files; Name: "{autoprograms}\Desinstalar o VelozBrowser.lnk"
Type: files; Name: "{autodesktop}\VelozBrowser.lnk"

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"; Comment: "Navegador leve e rapido"; AppUserModelID: "LuaBrowser"
Name: "{autoprograms}\Desinstalar o {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"; AppUserModelID: "LuaBrowser"; Tasks: desktopicon

[UninstallDelete]
Type: filesandordirs; Name: "{app}"
; Atalhos do Lua/nome antigo, inclusive o fixado na barra de tarefas.
; O codigo de desinstalacao desafixa pelo Shell antes desta limpeza para
; nao deixar icone fantasma preso na barra.
Type: files; Name: "{userappdata}\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\Lua Browser.lnk"
Type: files; Name: "{userappdata}\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\VelozBrowser.lnk"
Type: files; Name: "{autoprograms}\Lua Browser.lnk"
Type: files; Name: "{autoprograms}\VelozBrowser.lnk"
Type: files; Name: "{autoprograms}\Desinstalar o Lua Browser.lnk"
Type: files; Name: "{autoprograms}\Desinstalar o VelozBrowser.lnk"
Type: files; Name: "{autodesktop}\Lua Browser.lnk"
Type: files; Name: "{autodesktop}\VelozBrowser.lnk"
; so o marcador pos-instalacao: favoritos, historico e configuracoes
; da pasta de dados nao sao apagados na desinstalacao
Type: files; Name: "{localappdata}\VelozBrowser\pos-instalacao.flag"

[Run]
Filename: "{app}\{#MyAppExeName}"; Parameters: "--pos-instalacao"; Description: "Abrir o {#MyAppName} agora"; Flags: shellexec nowait postinstall skipifsilent

[Code]
var
  StagingDir: String;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ScriptPath, ErrorPath, PsCmd, ErrorText: String;
  ErrorRaw: AnsiString;
  ResultCode: Integer;
begin
  Result := '';
  StagingDir := ExpandConstant('{tmp}\vz_stage');
  ForceDirectories(StagingDir);
  ScriptPath := ExpandConstant('{tmp}\vz_fetch.ps1');
  ErrorPath := ExpandConstant('{tmp}\vz_error.txt');

  SaveStringToFile(ScriptPath,
    '$ErrorActionPreference = "Stop"' + #13#10 +
    'try {' + #13#10 +
    '  [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12' + #13#10 +
    '  $hdr = @{ "User-Agent" = "LuaBrowser-Installer"; "Cache-Control" = "no-cache" }' + #13#10 +
    '  $stamp = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()' + #13#10 +
    '  $manifestUrl = "https://github.com/diegovansavis/luabrowser/releases/latest/download/manifest.json?check=$stamp"' + #13#10 +
    '  $manifest = $null; $lastError = $null' + #13#10 +
    '  for ($i = 1; $i -le 3 -and $null -eq $manifest; $i++) {' + #13#10 +
    '    try { $manifest = Invoke-RestMethod -Uri $manifestUrl -Headers $hdr -TimeoutSec 20 } catch { $lastError = $_; if ($i -lt 3) { Start-Sleep -Milliseconds 800 } }' + #13#10 +
    '  }' + #13#10 +
    '  if ($null -eq $manifest) { throw "Nao foi possivel baixar o manifesto da versao mais nova: $($lastError.Exception.Message)" }' + #13#10 +
    '  $required = @("velozbrowser.exe", "WebView2Loader.dll")' + #13#10 +
    '  if (@($manifest.files).Count -ne $required.Count) { throw "Manifesto com quantidade de arquivos inesperada." }' + #13#10 +
    '  $stage = "' + StagingDir + '"' + #13#10 +
    '  foreach ($name in $required) {' + #13#10 +
    '    $f = @($manifest.files | Where-Object { $_.name -eq $name }) | Select-Object -First 1' + #13#10 +
    '    if ($null -eq $f) { throw "Manifesto sem $name." }' + #13#10 +
    '    if (-not (([string]$f.url).StartsWith("https://github.com/diegovansavis/luabrowser/releases/download/") -or ([string]$f.url).StartsWith("https://github.com/diegovansavis/velozbrowser/releases/download/"))) { throw "Endereco invalido para $name." }' + #13#10 +
    '    $dst = Join-Path $stage $name' + #13#10 +
    '    $done = $false; $lastError = $null' + #13#10 +
    '    for ($i = 1; $i -le 3 -and -not $done; $i++) {' + #13#10 +
    '      try {' + #13#10 +
    '        Invoke-WebRequest -Uri $f.url -OutFile $dst -Headers $hdr -UseBasicParsing -TimeoutSec 60' + #13#10 +
    '        $sz = (Get-Item $dst).Length' + #13#10 +
    '        $hash = (Get-FileHash $dst -Algorithm SHA256).Hash.ToLower()' + #13#10 +
    '        if ($sz -ne [int64]$f.size -or $hash -ne ([string]$f.sha256).ToLower()) { throw "integridade de $name nao conferiu" }' + #13#10 +
    '        $done = $true' + #13#10 +
    '      } catch { $lastError = $_; if ($i -lt 3) { Start-Sleep -Milliseconds 800 } }' + #13#10 +
    '    }' + #13#10 +
    '    if (-not $done) { throw "Nao foi possivel baixar $name : $($lastError.Exception.Message)" }' + #13#10 +
    '  }' + #13#10 +
    '} catch {' + #13#10 +
    '  Set-Content -LiteralPath "' + ErrorPath + '" -Value $_.Exception.Message -Encoding UTF8' + #13#10 +
    '  exit 1' + #13#10 +
    '}' + #13#10,
    False);

  PsCmd := '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "' + ScriptPath + '"';
  if not Exec('powershell.exe', PsCmd, '', SW_HIDE, ewWaitUntilTerminated, ResultCode) or (ResultCode <> 0) then
  begin
    ErrorText := '';
    if LoadStringFromFile(ErrorPath, ErrorRaw) then
      ErrorText := String(ErrorRaw);
    if Trim(ErrorText) = '' then
      ErrorText := 'Nao foi possivel baixar os arquivos da versao mais nova.';
    Result := Trim(ErrorText) + ' Confira a internet e tente de novo.';
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
  DataDir: String;
begin
  if CurStep = ssInstall then
  begin
    Exec('taskkill.exe', '/F /IM velozbrowser.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    Sleep(800);
  end
  else if CurStep = ssPostInstall then
  begin
    { Arquivos ja instalados, antes da tela final abrir o navegador:
      grava o marcador de uso unico para a primeira abertura depois de
      instalar abrir direto no Google, mesmo com sessao antiga deixada
      na pasta de dados (vale tambem se desmarcar "abrir agora" e abrir
      depois na mao). A atualizacao automatica nao roda este instalador,
      entao nao cria marcador e reabre restaurando as abas. }
    DataDir := ExpandConstant('{localappdata}\VelozBrowser');
    ForceDirectories(DataDir);
    SaveStringToFile(DataDir + '\pos-instalacao.flag',
      'velozbrowser-pos-instalacao-v1' + #13#10 + '{#MyAppVersion}' + #13#10,
      False);
    if WizardSilent() then
    begin
      Exec(ExpandConstant('{app}\{#MyAppExeName}'), '--pos-instalacao', '', SW_SHOWNORMAL, ewNoWait, ResultCode);
    end;
  end;
end;

procedure RemoveLuaShortcuts;
var
  ScriptPath, PsCmd: String;
  ResultCode: Integer;
begin
  { Desafixa pelo Shell ANTES de apagar executavel/atalhos: so apagar o
    .lnk da pasta User Pinned deixa o icone fantasma preso na barra,
    porque o Explorer guarda o fixado tambem no registro Taskband.
    So mexe em atalho cujo nome e Lua Browser/VelozBrowser ou cujo
    destino e o executavel instalado; outros programas nao sao tocados. }
  ScriptPath := ExpandConstant('{tmp}\lua_unpin.ps1');
  SaveStringToFile(ScriptPath,
    '$ErrorActionPreference = "SilentlyContinue"' + #13#10 +
    '$shell = New-Object -ComObject Shell.Application' + #13#10 +
    '$apps = $shell.Namespace("shell:::{4234d49b-0245-4df3-b780-3893943456e1}")' + #13#10 +
    'foreach ($name in @("Lua Browser", "VelozBrowser")) {' + #13#10 +
    '  $item = @($apps.Items() | Where-Object { $_.Name -eq $name }) | Select-Object -First 1' + #13#10 +
    '  if ($item) { @($item.Verbs() | Where-Object { $_.Name.Replace("&", "") -match "Desafixar da barra de tarefas|Unpin from taskbar" }) | ForEach-Object { $_.DoIt() } }' + #13#10 +
    '}' + #13#10 +
    '$pinned = Join-Path $env:APPDATA "Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"' + #13#10 +
    '$dirs = @($pinned, [Environment]::GetFolderPath("Desktop"), (Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"))' + #13#10 +
    '$ws = New-Object -ComObject WScript.Shell' + #13#10 +
    'foreach ($dir in $dirs) {' + #13#10 +
    '  if (-not (Test-Path -LiteralPath $dir)) { continue }' + #13#10 +
    '  foreach ($lnk in @(Get-ChildItem -LiteralPath $dir -Filter "*.lnk" -File)) {' + #13#10 +
    '    $target = ""' + #13#10 +
    '    try { $target = [string]$ws.CreateShortcut($lnk.FullName).TargetPath } catch { }' + #13#10 +
    '    $isLua = ($lnk.BaseName -in @("Lua Browser", "VelozBrowser", "Desinstalar o Lua Browser", "Desinstalar o VelozBrowser")) -or ($target -like "*\Programs\VelozBrowser\velozbrowser.exe")' + #13#10 +
    '    if (-not $isLua) { continue }' + #13#10 +
    '    if ($dir -eq $pinned) {' + #13#10 +
    '      $folder = $shell.Namespace($dir)' + #13#10 +
    '      if ($folder) { $pinnedItem = $folder.ParseName($lnk.Name); if ($pinnedItem) { $pinnedItem.InvokeVerb("taskbarunpin") } }' + #13#10 +
    '    }' + #13#10 +
    '    Remove-Item -LiteralPath $lnk.FullName -Force -ErrorAction SilentlyContinue' + #13#10 +
    '  }' + #13#10 +
    '}' + #13#10 +
    'Add-Type -Namespace LuaShell -Name Notify -MemberDefinition "[DllImport(''shell32.dll'')] public static extern void SHChangeNotify(int e, uint f, IntPtr a, IntPtr b);"' + #13#10 +
    '[LuaShell.Notify]::SHChangeNotify(0x08000000, 0, [IntPtr]::Zero, [IntPtr]::Zero)' + #13#10,
    False);
  PsCmd := '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "' + ScriptPath + '"';
  Exec('powershell.exe', PsCmd, '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  DeleteFile(ScriptPath);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  ResultCode: Integer;
begin
  if CurUninstallStep = usUninstall then
  begin
    Exec('taskkill.exe', '/F /IM velozbrowser.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    Sleep(800);
    RemoveLuaShortcuts;
  end
  else if CurUninstallStep = usPostUninstall then
  begin
    { Segunda passada: remove qualquer atalho orfao recriado pelo Shell
      durante a desafixacao e avisa o Explorer de novo. }
    RemoveLuaShortcuts;
  end;
end;
