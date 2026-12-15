; Defining customCheckAppRunning skips allowOnlyOneInstallerInstance.nsh's
; guarded include of getProcessInfo.nsh and Var pid, which _CHECK_APP_RUNNING
; requires when invoked from customCheckAppRunning.
!include "getProcessInfo.nsh"
Var pid

!macro stopStagedSidecars
  ; Stop only sidecar/MCP helper processes running inside $INSTDIR so upgrades
  ; and uninstalls release file locks without killing unrelated headless
  ; `dimo serve` daemons running elsewhere on the machine. Wait briefly for
  ; termination so Win32 file/directory handles on $INSTDIR close before
  ; uninstallOldVersion or CopyFiles runs.
  ${if} "$INSTDIR" != ""
    System::Call 'Kernel32::SetEnvironmentVariable(t "DIMO_NSIS_INSTDIR", t "$INSTDIR")'
    nsExec::ExecToLog `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$root = $$env:DIMO_NSIS_INSTDIR; if ($$root) { $$prefix = $$root.TrimEnd('\') + '\'; $$targets = @('dimo-server.exe', 'dimo-mcp.exe', 'dimo.exe'); $$pids = @(Get-CimInstance -ClassName Win32_Process -ErrorAction SilentlyContinue | Where-Object { $$_.Name -and ($$targets -contains $$_.Name.ToLowerInvariant()) -and $$_.ExecutablePath -and $$_.ExecutablePath.StartsWith($$prefix, [System.StringComparison]::OrdinalIgnoreCase) } | Select-Object -ExpandProperty ProcessId); if ($$pids.Count -gt 0) { Stop-Process -Id $$pids -Force -ErrorAction SilentlyContinue; Wait-Process -Id $$pids -Timeout 5 -ErrorAction SilentlyContinue } }"`
    System::Call 'Kernel32::SetEnvironmentVariable(t "DIMO_NSIS_INSTDIR", i 0)'
  ${endIf}
!macroend

!macro DimoRetireLockedBinaries dirVar
  ; Move running sidecar/MCP binaries out of resources\bin before killing or
  ; copying. NTFS allows same-volume Rename of a running .exe even when spawned
  ; by an elevated process; moving it aside stops external MCP hosts (codex,
  ; grokbuild, agy, etc.) from respawning it inside $INSTDIR during update/uninstall.
  ${if} "${dirVar}" != ""
  ${andIf} ${FileExists} "${dirVar}\resources\bin\*.*"
    Push $R0
    Push $R1
    Push $R2
    System::Call 'kernel32::GetTickCount() i.s'
    Pop $R0
    StrCpy $R1 "${dirVar}" 2
    StrCpy $R2 "$PLUGINSDIR" 2
    ${if} $R1 == $R2
      CreateDirectory "$PLUGINSDIR\retired-bin"
      ${if} ${FileExists} "${dirVar}\resources\bin\dimo-mcp.exe"
        ClearErrors
        Rename "${dirVar}\resources\bin\dimo-mcp.exe" "$PLUGINSDIR\retired-bin\dimo-mcp-$R0.exe"
        ${ifNot} ${Errors}
          Delete /REBOOTOK "$PLUGINSDIR\retired-bin\dimo-mcp-$R0.exe"
        ${endIf}
      ${endIf}
      ${if} ${FileExists} "${dirVar}\resources\bin\dimo-server.exe"
        ClearErrors
        Rename "${dirVar}\resources\bin\dimo-server.exe" "$PLUGINSDIR\retired-bin\dimo-server-$R0.exe"
        ${ifNot} ${Errors}
          Delete /REBOOTOK "$PLUGINSDIR\retired-bin\dimo-server-$R0.exe"
        ${endIf}
      ${endIf}
      ${if} ${FileExists} "${dirVar}\resources\bin\dimo.exe"
        ClearErrors
        Rename "${dirVar}\resources\bin\dimo.exe" "$PLUGINSDIR\retired-bin\dimo-$R0.exe"
        ${ifNot} ${Errors}
          Delete /REBOOTOK "$PLUGINSDIR\retired-bin\dimo-$R0.exe"
        ${endIf}
      ${endIf}
    ${else}
      ${if} ${FileExists} "${dirVar}\resources\bin\dimo-mcp.exe"
        ClearErrors
        Rename "${dirVar}\resources\bin\dimo-mcp.exe" "${dirVar}\resources\bin\dimo-mcp.exe.old-$R0"
        ${ifNot} ${Errors}
          Delete /REBOOTOK "${dirVar}\resources\bin\dimo-mcp.exe.old-$R0"
        ${endIf}
      ${endIf}
      ${if} ${FileExists} "${dirVar}\resources\bin\dimo-server.exe"
        ClearErrors
        Rename "${dirVar}\resources\bin\dimo-server.exe" "${dirVar}\resources\bin\dimo-server.exe.old-$R0"
        ${ifNot} ${Errors}
          Delete /REBOOTOK "${dirVar}\resources\bin\dimo-server.exe.old-$R0"
        ${endIf}
      ${endIf}
      ${if} ${FileExists} "${dirVar}\resources\bin\dimo.exe"
        ClearErrors
        Rename "${dirVar}\resources\bin\dimo.exe" "${dirVar}\resources\bin\dimo.exe.old-$R0"
        ${ifNot} ${Errors}
          Delete /REBOOTOK "${dirVar}\resources\bin\dimo.exe.old-$R0"
        ${endIf}
      ${endIf}
    ${endIf}
    Pop $R2
    Pop $R1
    Pop $R0
  ${endIf}
!macroend

!macro customCheckAppRunning
  ; Runs inside the install section after the user confirms installation and
  ; chooses $INSTDIR, right before uninstallOldVersion/installApplicationFiles.
  !insertmacro DimoRetireLockedBinaries "$INSTDIR"
  !insertmacro stopStagedSidecars
  !insertmacro IS_POWERSHELL_AVAILABLE
  !insertmacro _CHECK_APP_RUNNING
  !insertmacro stopStagedSidecars
!macroend

!macro customUnInit
  !insertmacro stopStagedSidecars
!macroend

!macro customInstall
  ; Clean up legacy Tauri NSIS Uninstall registry entry so Windows Settings
  ; ("Installed Apps") does not display duplicate Dimo entries after a
  ; seamless Tauri -> Electron upgrade. Only remove HKLM in per-machine
  ; (elevated) installs so per-user installs never assume elevation.
  ${if} "${UNINSTALL_APP_KEY}" != "Dimo"
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Dimo"
    ${if} $installMode == "all"
      DeleteRegKey HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\Dimo"
    ${endIf}
  ${endIf}
!macroend
