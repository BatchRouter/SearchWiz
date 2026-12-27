; Starting at sign-in. An entry of FindWiz opens SearchWiz after an update, and the uninstaller removes it.
[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  AppIdentity = 'io.github.linkek.findwiz';

function StartupCommand(const Executable: String): String;
begin
  Result := '"' + ExpandConstant('{app}\' + Executable) + '" --background';
end;

<event('CurStepChanged')>
procedure UpdateStartup(CurStep: TSetupStep);
var
  Command: String;
begin
  if CurStep = ssPostInstall then
    if RegQueryStringValue(HKCU, RunKey, AppIdentity, Command) and
       (CompareText(Command, StartupCommand('findwiz.exe')) = 0) then
      if not RegWriteStringValue(HKCU, RunKey, AppIdentity, StartupCommand('searchwiz.exe')) then
        Log('Could not update the sign-in entry. It still works, because findwiz.exe is installed too.');
end;

<event('CurUninstallStepChanged')>
procedure RemoveStartup(CurUninstallStep: TUninstallStep);
var
  Command: String;
begin
  if CurUninstallStep = usUninstall then
    if RegQueryStringValue(HKCU, RunKey, AppIdentity, Command) then
      if (CompareText(Command, StartupCommand('searchwiz.exe')) = 0) or
         (CompareText(Command, StartupCommand('findwiz.exe')) = 0) then
        RegDeleteValue(HKCU, RunKey, AppIdentity);
end;
