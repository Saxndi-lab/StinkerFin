; Per-user installer: no administrator rights needed.
Unicode true
Target amd64-unicode
!include "MUI2.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"
!include "Win\COM.nsh"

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
  SetOutPath "$INSTDIR"
  ; For upscaling, up to version 0.5.2.
  Delete "$INSTDIR\shaders\FSR.glsl"
  Delete "$INSTDIR\shaders\ArtCNN_*.glsl"
  RMDir "$INSTDIR\shaders"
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
  ; Windows keeps pictures of icons, and would go on showing the old one after an update.
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

; What Windows itself notes about programs: which ones ran, how often, under which name. All of
; it is per user, and only entries that name this app or its setup are removed.
!define EXPLORER "Software\Microsoft\Windows\CurrentVersion\Explorer"
!define COMPAT "Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags"
!define SHORTCUTS "Software\Microsoft\Windows\CurrentVersion\UFH\SHC"

; Sets $2 to something other than 0 if $1 contains the text.
!macro Find TEXT
  ${If} $2 P= 0
    System::Call 'shlwapi::StrStrIW(w r1, w "${TEXT}") p .r2'
  ${EndIf}
!macroend

; Whether the path in $1 is the app's, also under its first name, Tidefin.
Function un.IsOwn
  StrCpy $2 0
  !insertmacro Find "\stinkerfin.exe"
  !insertmacro Find "\StinkerFin.lnk"
  !insertmacro Find "\StinkerFin-Setup-"
  !insertmacro Find "\StinkerFin\uninstall.exe"
  !insertmacro Find "\tidefin.exe"
  !insertmacro Find "\Tidefin.lnk"
  !insertmacro Find "\Tidefin-Setup-"
  !insertmacro Find "\Tidefin\uninstall.exe"
  ; This uninstaller runs from a temporary copy.
  !insertmacro Find "$EXEPATH"
  ; The same, with each letter moved by 13 places, as in UserAssist.
  !insertmacro Find "\fgvaxresva.rkr"
  !insertmacro Find "\FgvaxreSva.yax"
  !insertmacro Find "\FgvaxreSva-Frghc-"
  !insertmacro Find "\FgvaxreSva\havafgnyy.rkr"
  !insertmacro Find "\gvqrsva.rkr"
  !insertmacro Find "\Gvqrsva.yax"
  !insertmacro Find "\Gvqrsva-Frghc-"
  !insertmacro Find "\Gvqrsva\havafgnyy.rkr"
FunctionEnd

; Goes through the values of the key $9. The path is their name, or with $8 = 1 their first text.
Function un.Forget
  StrCpy $0 0
  ${Do}
    ClearErrors
    EnumRegValue $3 HKCU "$9" $0
    ${If} ${Errors}
    ${OrIf} $3 == ""
      ${Break}
    ${EndIf}
    StrCpy $1 $3
    ${If} $8 = 1
      ; NSIS can't read lists of texts.
      StrCpy $1 ""
      System::Call 'advapi32::RegGetValueW(p 0x80000001, w r9, w r3, i 0x20, p 0, w .r1, *i 2048) i .r2'
    ${EndIf}
    Call un.IsOwn
    ${If} $2 P<> 0
      ClearErrors
      DeleteRegValue HKCU "$9" "$3"
      ${IfNot} ${Errors}
        ; The next one has taken its place.
        ${Continue}
      ${EndIf}
    ${EndIf}
    IntOp $0 $0 + 1
  ${Loop}
FunctionEnd

!macro Forget KEY TEXTS
  StrCpy $9 "${KEY}"
  StrCpy $8 ${TEXTS}
  Call un.Forget
!macroend

; Takes the app off the taskbar and the start menu, if it was pinned there.
!macro Unpin SHORTCUT
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_StartMenuPin} ${IID_IStartMenuPinnedList} r0 ""
  ${If} $0 P<> 0
    System::Call 'SHELL32::SHCreateItemFromParsingName(w "${SHORTCUT}", p 0, g "${IID_IShellItem}", *p 0 r1)'
    ${If} $1 P<> 0
      ${IStartMenuPinnedList::RemoveFromList} $0 '(r1)'
      ${IUnknown::Release} $1 ""
    ${EndIf}
    ${IUnknown::Release} $0 ""
  ${EndIf}
!macroend

Section "Uninstall"
  !insertmacro WaitUntilClosed "$INSTDIR\stinkerfin.exe" "${NAME}"
  ; The profile in NVIDIA's driver, which only the app itself can remove. Not for long, in case
  ; the app can't start.
  nsExec::Exec /TIMEOUT=15000 '"$INSTDIR\stinkerfin.exe" --forget'
  Pop $0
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
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  !insertmacro Unpin "$SMPROGRAMS\${NAME}.lnk"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  DeleteRegKey HKCU "${UNINST}"
  ; Its name and switches for notifications. "--forget" does this too.
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\${NAME}"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\${NAME}"
  !insertmacro Forget "Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache" 0
  !insertmacro Forget "${EXPLORER}\FeatureUsage\AppSwitched" 0
  !insertmacro Forget "${EXPLORER}\FeatureUsage\AppLaunch" 0
  !insertmacro Forget "${EXPLORER}\FeatureUsage\AppBadgeUpdated" 0
  !insertmacro Forget "${EXPLORER}\FeatureUsage\ShowJumpView" 0
  !insertmacro Forget "${EXPLORER}\FeatureUsage\TrayButtonClicked" 0
  !insertmacro Forget "${EXPLORER}\UserAssist\{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}\Count" 0
  !insertmacro Forget "${EXPLORER}\UserAssist\{F4E57C4B-2036-45F0-A9AB-443BCFE33D9F}\Count" 0
  !insertmacro Forget "${COMPAT}\Compatibility Assistant\Store" 0
  !insertmacro Forget "${COMPAT}\Compatibility Assistant\Persisted" 0
  !insertmacro Forget "${COMPAT}\Layers" 0
  !insertmacro Forget "Software\Microsoft\DirectX\UserGpuPreferences" 0
  !insertmacro Forget "${SHORTCUTS}" 1
  ; Settings, the saved sign-ins, cached artwork and downloads. Downloads in a folder that the
  ; user has chosen stay, because other files are there as well.
  SetOutPath "$TEMP"
  RMDir /r "$LOCALAPPDATA\${NAME}"
SectionEnd
