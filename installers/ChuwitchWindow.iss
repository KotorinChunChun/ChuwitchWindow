[Setup]
AppId=KotorinToys.ChuwitchWindow
AppName=ChuwitchWindow
AppVersion={#ProductVersion}
DefaultDirName={localappdata}\Programs\ChuwitchWindow
PrivilegesRequired=lowest
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.22000
OutputDir={#OutputDirectory}
OutputBaseFilename=ChuwitchWindow-{#ProductVersion}-setup
Compression=lzma2/fast
SolidCompression=yes
CloseApplications=no
RestartApplications=no
AppMutex=Local\KotorinToys.ChuwitchWindow.Running
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\ChuwitchWindow.exe
SetupIconFile=..\src-tauri\icons\icon.ico
WizardStyle=modern

[Languages]
Name: "japanese"; MessagesFile: "compiler:Languages\Japanese.isl"

[Files]
Source: "{#Payload}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{userprograms}\ChuwitchWindow"; Filename: "{app}\ChuwitchWindow.exe"; WorkingDir: "{app}"

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  RegisteredDirectory, TargetDirectory: String;
begin
  Result := '';
  TargetDirectory := ExpandConstant('{app}');
  if FileExists(AddBackslash(TargetDirectory) + 'ChuwitchWindow.exe') then
    if not RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\KotorinToys.ChuwitchWindow_is1', 'InstallLocation', RegisteredDirectory)
       or (CompareText(AddBackslash(RegisteredDirectory), AddBackslash(TargetDirectory)) <> 0) then
      Result := '指定先に別のChuwitchWindowがあります。別のフォルダーを指定してください。';
end;
