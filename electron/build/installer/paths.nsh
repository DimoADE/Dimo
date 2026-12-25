; Dimo installer path sanitization and validation helpers.
; Single source of truth used by .onInit, DimoDetectExisting, DimoPageMainLeave,
; and legacy Tauri upgrade cleanup so quoted or corrupt registry values never
; break installs, upgrades, or uninstalls.
!ifndef DIMO_INSTALLER_PATHS
!define DIMO_INSTALLER_PATHS

!include "LogicLib.nsh"
!include "FileFunc.nsh"

; Sanitize a raw installation path read from registry, CLI (/D=), or user input:
; - strips leading/trailing ASCII whitespace (space, tab, CR, LF) and surrounding
;   literal double quotes (legacy Tauri NSIS wrote InstallLocation as '"$INSTDIR"'),
; - preserves internal spaces (e.g. "C:\Program Files\Dimo"),
; - strips trailing '\' and '/' except on a 3-char drive root ("C:\").
; Stack in:  [rawPath]
; Stack out: [sanitizedPath]
Function DimoSanitizeInstallPath
  Exch $R0 ; input -> output
  Push $R1 ; edge character
  Push $R2 ; string length

  ; Strip leading whitespace and quotes
  ${DoWhile} $R0 != ""
    StrCpy $R1 $R0 1
    ${If} $R1 == " "
    ${OrIf} $R1 == "$\t"
    ${OrIf} $R1 == "$\r"
    ${OrIf} $R1 == "$\n"
    ${OrIf} $R1 == '"'
      StrCpy $R0 $R0 "" 1
    ${Else}
      ${Break}
    ${EndIf}
  ${Loop}

  ; Strip trailing whitespace and quotes
  ${DoWhile} $R0 != ""
    StrCpy $R1 $R0 1 -1
    ${If} $R1 == " "
    ${OrIf} $R1 == "$\t"
    ${OrIf} $R1 == "$\r"
    ${OrIf} $R1 == "$\n"
    ${OrIf} $R1 == '"'
      StrCpy $R0 $R0 -1
    ${Else}
      ${Break}
    ${EndIf}
  ${Loop}

  ; Strip trailing path separators while keeping a bare drive root ("C:\") intact
  ${DoWhile} $R0 != ""
    StrLen $R2 $R0
    ${If} $R2 <= 3
      ${Break}
    ${EndIf}
    StrCpy $R1 $R0 1 -1
    ${If} $R1 == "\"
    ${OrIf} $R1 == "/"
      StrCpy $R0 $R0 -1
    ${Else}
      ${Break}
    ${EndIf}
  ${Loop}

  Pop $R2
  Pop $R1
  Exch $R0
FunctionEnd

!macro DimoSanitizeInstallPath var
  Push ${var}
  Call DimoSanitizeInstallPath
  Pop ${var}
!macroend

; Validate and canonicalize a local installation directory path.
; Rejects empty, relative, UNC, drive-root, illegal-character, disconnected/optical
; drive, and existing regular-file paths.
; Stack in:  [rawPath]
; Stack out: [status ("ok" | "invalid"), canonicalPath ("" when invalid)]
Function DimoValidateInstallPath
  Exch $R0 ; rawPath -> output canonicalPath
  Push $R7
  Push $R6
  Push $R5
  Push $R4
  Push $R3
  Push $R2
  Push $R1

  StrCpy $R7 "invalid"

  Push $R0
  Call DimoSanitizeInstallPath
  Pop $R0

  ${If} $R0 == ""
    Goto dimo_validate_done
  ${EndIf}

  ; Reject relative, UNC, and malformed drive-prefix paths before canonicalization.
  StrCpy $R2 $R0 2 1
  ${If} $R2 == ":/"
    StrCpy $R2 ":\"
  ${EndIf}
  ${GetRoot} "$R0" $R3
  StrLen $R4 $R3
  ${If} $R4 != 2
  ${OrIf} $R2 != ":\"
    Goto dimo_validate_done
  ${EndIf}

  ; Reject illegal Windows path characters after the "X:" prefix.
  StrLen $R4 $R0
  StrCpy $R5 2
  ${DoWhile} $R5 < $R4
    StrCpy $R6 $R0 1 $R5
    ${If} $R6 == '"'
    ${OrIf} $R6 == "*"
    ${OrIf} $R6 == "?"
    ${OrIf} $R6 == "<"
    ${OrIf} $R6 == ">"
    ${OrIf} $R6 == "|"
    ${OrIf} $R6 == ":"
      Goto dimo_validate_done
    ${EndIf}
    IntOp $R5 $R5 + 1
  ${Loop}

  ; NSIS's built-in GetFullPathName clears the output when the target path does not
  ; exist on disk yet; call Win32 GetFullPathNameW directly so fresh installs work.
  Push $R0
  System::Call 'kernel32::GetFullPathNameW(w s, i ${NSIS_MAX_STRLEN}, w .s, p 0) i .s'
  Pop $R4
  Pop $R1
  ${If} $R4 <= 0
  ${OrIf} $R4 >= ${NSIS_MAX_STRLEN}
    Goto dimo_validate_done
  ${EndIf}

  ${Do}
    StrCpy $R2 $R1 "" -1
    ${If} $R2 != "\"
      ${Break}
    ${EndIf}
    StrCpy $R1 $R1 -1
  ${LoopWhile} $R1 != ""

  StrCpy $R2 $R1 2 1
  ${GetRoot} "$R1" $R3
  StrLen $R4 $R3
  StrLen $R5 $R1
  StrCpy $R6 0
  ${If} $R4 == 2
    Push "$R3\"
    System::Call 'kernel32::GetDriveTypeW(w s) i .s'
    Pop $R6
  ${EndIf}
  ${If} $R4 != 2
  ${OrIf} $R2 != ":\"
  ${OrIf} $R5 <= 3
  ${OrIf} $R1 == $R3
  ${OrIf} $R6 <= 1
  ${OrIf} $R6 == 5
    Goto dimo_validate_done
  ${EndIf}

  ; Reject existing regular files (non-directories).
  ${IfNot} ${FileExists} "$R1\*.*"
  ${AndIf} ${FileExists} "$R1"
    Goto dimo_validate_done
  ${EndIf}

  StrCpy $R0 $R1
  StrCpy $R7 "ok"

dimo_validate_done:
  ${If} $R7 != "ok"
    StrCpy $R0 ""
  ${EndIf}
  Pop $R1
  Pop $R2
  Pop $R3
  Pop $R4
  Pop $R5
  Pop $R6
  Exch $R7
  Exch
  Exch $R0
  Exch
FunctionEnd

!macro DimoValidateInstallPath pathVar statusVar
  Push ${pathVar}
  Call DimoValidateInstallPath
  Pop ${statusVar}
  Pop ${pathVar}
!macroend

!endif
