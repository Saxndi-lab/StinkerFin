; Per-user installer: no administrator rights needed.
Unicode true
Target amd64-unicode
!include "MUI2.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"

!define NAME "StinkerFin"
!define UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NAME}"

Name "${NAME}"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\${NAME}"
InstallDirRegKey HKCU "${UNINST}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ManifestDPIAware true
BrandingText "${NAME} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "FileDescription" "${NAME} Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "GPL-3.0-or-later"

!define MUI_ICON "..\assets\icon.ico"
!define MUI_UNICON "..\assets\icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\stinkerfin.exe"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Above 0 if the app itself started this: how often to look whether it has closed.
Var Update
!macro StartApp
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  ${IfNot} ${Errors}
    Exec '"$INSTDIR\stinkerfin.exe"'
  ${EndIf}
!macroend

Function .onInstSuccess
  !insertmacro StartApp
FunctionEnd

Function .onInstFailed
  !insertmacro StartApp
FunctionEnd

Function .onInit
  StrCpy $Update 0
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  ${IfNot} ${Errors}
    StrCpy $Update 60
  ${EndIf}
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "${NAME} needs 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

; A running copy keeps its files locked. Ask instead of leaving a half-updated app.
!macro WaitUntilClosed EXE APP
  !define RETRY "retry${__LINE__}"
  ${RETRY}:
  ClearErrors
  ${If} ${FileExists} "${EXE}"
    FileOpen $0 "${EXE}" a
    ${If} ${Errors}
      ${If} $Update > 0
        ; The app started this and is closing.
        IntOp $Update $Update - 1
        Sleep 500
        Goto ${RETRY}
      ${EndIf}
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Close ${APP}, then choose Retry." /SD IDCANCEL IDRETRY ${RETRY}
      Abort
    ${EndIf}
    FileClose $0
  ${EndIf}
  !undef RETRY
!macroend

; Until 0.3.1 the app was called Tidefin. Its uninstaller deletes the settings, so they
; are moved to the new name first.
!define OLD_UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\Tidefin"
!macro ReplaceTidefin
  ReadRegStr $1 HKCU "${OLD_UNINST}" "InstallLocation"
  ${If} $1 != ""
  ${AndIf} ${FileExists} "$1\uninstall.exe"
    !insertmacro WaitUntilClosed "$1\tidefin.exe" "Tidefin"
    ${IfNot} ${FileExists} "$LOCALAPPDATA\${NAME}\*.*"
      Rename "$LOCALAPPDATA\Tidefin" "$LOCALAPPDATA\${NAME}"
    ${EndIf}
    ; With _?= it runs in place, so this waits for it but has to delete the uninstaller.
    ExecWait '"$1\uninstall.exe" /S _?=$1'
    Delete "$1\uninstall.exe"
    RMDir "$1"
  ${EndIf}
!macroend

Section
  !insertmacro WaitUntilClosed "$INSTDIR\stinkerfin.exe" "${NAME}"
  !insertmacro ReplaceTidefin
  SetOutPath "$INSTDIR"
  File "${STAGE}\stinkerfin.exe"
  File "${STAGE}\libmpv-2.dll"
  File "${STAGE}\LICENSE.txt"
  File "${STAGE}\THIRD-PARTY.md"
  SetOutPath "$INSTDIR\fonts"
  File "${STAGE}\fonts\*.*"
  SetOutPath "$INSTDIR\rife"
  File "${STAGE}\rife\*.*"
  SetOutPath "$INSTDIR\shaders"
  File "${STAGE}\shaders\*.*"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\stinkerfin.exe"

  WriteRegStr HKCU "${UNINST}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINST}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST}" "DisplayIcon" "$INSTDIR\stinkerfin.exe"
  WriteRegStr HKCU "${UNINST}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST}" "EstimatedSize" "${SIZE_KB}"
  WriteRegDWORD HKCU "${UNINST}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  !insertmacro WaitUntilClosed "$INSTDIR\stinkerfin.exe" "${NAME}"
  ; Only files this installer created, in case the folder holds anything else.
  Delete "$INSTDIR\stinkerfin.exe"
  Delete "$INSTDIR\libmpv-2.dll"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD-PARTY.md"
  Delete "$INSTDIR\fonts\Inter-*.otf"
  Delete "$INSTDIR\fonts\Phosphor*.ttf"
  Delete "$INSTDIR\fonts\*-LICENSE.txt"
  RMDir "$INSTDIR\fonts"
  Delete "$INSTDIR\rife\rife.dll"
  Delete "$INSTDIR\rife\flownet.*"
  Delete "$INSTDIR\rife\LICENSES.txt"
  RMDir "$INSTDIR\rife"
  Delete "$INSTDIR\shaders\FSR.glsl"
  Delete "$INSTDIR\shaders\ArtCNN_*.glsl"
  RMDir "$INSTDIR\shaders"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  DeleteRegKey HKCU "${UNINST}"
  ; Settings, the saved sign-in and cached artwork.
  RMDir /r "$LOCALAPPDATA\${NAME}\images"
  RMDir /r "$LOCALAPPDATA\${NAME}\update"
  RMDir /r "$LOCALAPPDATA\${NAME}\offline"
  RMDir /r "$LOCALAPPDATA\${NAME}\nvidia"
  Delete "$LOCALAPPDATA\${NAME}\config.json"
  Delete "$LOCALAPPDATA\${NAME}\config.json.tmp"
  RMDir "$LOCALAPPDATA\${NAME}"
SectionEnd
