; The installer: per user, no administrator rights.
;
; Build the programs and the default wallpapers first (see docs/testing.md),
; then: makensis installer\installer.nsi
;
; The name, identifier and version come from branding.toml and Cargo.toml,
; so they live in one place.

Unicode true
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include MUI2.nsh
!include LogicLib.nsh
!include WordFunc.nsh
!include FileFunc.nsh

!searchparse /file "..\branding.toml" `name = "` APP_NAME `"`
!searchparse /file "..\branding.toml" `identifier = "` APP_ID `"`
!searchparse /file "..\Cargo.toml" `version = "` APP_VERSION `"`

!define CORE "core-app.exe"
!define WINDOW "settings-window.exe"
; The part Windows loads into Explorer for the taskbar look. Versioned:
; Explorer keeps an older one loaded until it restarts.
!define PART "explorer-part-${APP_VERSION}.dll"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
; Microsoft Edge WebView2 Runtime, as Microsoft documents it.
!define WEBVIEW2 "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"

Name "${APP_NAME}"
OutFile "..\target\installer\${APP_NAME} ${APP_VERSION} setup.exe"
; Programs apart from the app's data, which lives in "$LOCALAPPDATA\${APP_NAME}".
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"

VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "FileDescription" "${APP_NAME} setup"
VIAddVersionKey "FileVersion" "${APP_VERSION}"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"
VIAddVersionKey "LegalCopyright" "MIT licence"

!define MUI_ICON "..\assets\logo\icon.ico"
!define MUI_UNICON "..\assets\logo\icon.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${CORE}"
!define MUI_FINISHPAGE_RUN_TEXT "Start ${APP_NAME} now"

; Says what this run does: a first install, a repair, an update or going back.
Var Change
!define MUI_WELCOMEPAGE_TEXT "$Change$\r$\n$\r$\n$_CLICK"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "..\LICENSE"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Asks a running copy to quit, which also puts the own background back, and
; closes the settings window. Used before an upgrade and on uninstalling.
; Removes Explorer parts of other versions. One Explorer still holds is
; removed when Windows restarts.
!macro RemoveOldParts
  FindFirst $0 $1 "$INSTDIR\explorer-part-*.dll"
  ${DoWhile} $1 != ""
    ${If} $1 != "${PART}"
      Delete /REBOOTOK "$INSTDIR\$1"
    ${EndIf}
    FindNext $0 $1
  ${Loop}
  FindClose $0
!macroend

!macro StopRunning
  ${If} ${FileExists} "$INSTDIR\${CORE}"
    ExecWait '"$INSTDIR\${CORE}" --quit'
  ${EndIf}
  ; Without /F: the window is asked to close, as its close button would.
  nsExec::Exec 'taskkill /IM "${WINDOW}"'
  Pop $0
  Sleep 1500
  ; A window whose app is gone may not close when asked, and would keep its
  ; file locked. It holds nothing unsaved: every change is saved at once.
  nsExec::Exec 'taskkill /F /IM "${WINDOW}"'
  Pop $0
!macroend

Function .onInit
  ReadRegStr $0 HKCU "${UNINSTALL_KEY}" "DisplayVersion"
  ${If} $0 == ""
    StrCpy $Change "This installs ${APP_NAME} ${APP_VERSION}."
    Return
  ${EndIf}
  ${VersionCompare} "$0" "${APP_VERSION}" $1
  ${If} $1 == 0
    StrCpy $Change "${APP_NAME} ${APP_VERSION} is installed already. Going on repairs it; your settings stay."
  ${ElseIf} $1 == 2
    StrCpy $Change "This updates ${APP_NAME} from version $0 to ${APP_VERSION}. Your settings stay."
  ${Else}
    ; A newer version is installed: going back is asked first, and a silent
    ; run refuses it unless told /DOWNGRADE.
    ${GetParameters} $2
    ClearErrors
    ${GetOptions} $2 "/DOWNGRADE" $3
    ${If} ${Errors}
      MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "A newer version of ${APP_NAME} ($0) is installed. Go back to version ${APP_VERSION}? Settings that only the newer version knows may be lost." /SD IDNO IDYES back
      Abort
      back:
    ${EndIf}
    StrCpy $Change "This takes ${APP_NAME} back from version $0 to ${APP_VERSION}."
  ${EndIf}
FunctionEnd

Section "Install"
  !insertmacro StopRunning

  SetOutPath "$INSTDIR"
  File "..\target\release\${CORE}"
  File "..\target\release\${WINDOW}"
  !insertmacro RemoveOldParts
  ; The same version may be loaded in Explorer already; then it stays.
  SetOverwrite try
  File "/oname=${PART}" "..\target\release\explorer_part.dll"
  SetOverwrite on
  File "..\assets\logo\icon.ico"
  File "..\LICENSE"
  File "..\THIRD-PARTY-NOTICES.md"
  SetOutPath "$INSTDIR\defaults"
  ; Only the generated ones: dawn and dusk for each shape.
  File "..\target\release\defaults\default-*-dawn.mp4"
  File "..\target\release\defaults\default-*-dusk.mp4"
  SetOutPath "$INSTDIR\licenses"
  File /nonfatal /r "..\licenses\*.*"
  SetOutPath "$INSTDIR"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\${CORE}" "" "$INSTDIR\icon.ico"

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1

  ; The settings window needs WebView2. Windows 11 has it; nothing is
  ; downloaded here, the person is told where to get it.
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\${WEBVIEW2}" "pv"
  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\Microsoft\EdgeUpdate\Clients\${WEBVIEW2}" "pv"
  ${EndIf}
  ${If} $0 == ""
  ${OrIf} $0 == "0.0.0.0"
    MessageBox MB_ICONINFORMATION|MB_OK "The wallpaper works now. Its settings window also needs Microsoft Edge WebView2 Runtime, which this computer does not have yet. You can get it free from Microsoft: https://developer.microsoft.com/microsoft-edge/webview2/" /SD IDOK
  ${EndIf}
SectionEnd

Section "Uninstall"
  !insertmacro StopRunning
  ; If it was not running, its saved copy of the own background is put back.
  ${If} ${FileExists} "$INSTDIR\${CORE}"
    ExecWait '"$INSTDIR\${CORE}" --restore-background'
  ${EndIf}
  DeleteRegValue HKCU "${RUN_KEY}" "${APP_NAME}"

  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
  Delete "$INSTDIR\${CORE}"
  Delete "$INSTDIR\${WINDOW}"
  ; Explorer may still hold the part; then it goes when Windows restarts.
  Delete /REBOOTOK "$INSTDIR\explorer-part-*.dll"
  Delete "$INSTDIR\icon.ico"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.md"
  RMDir /r "$INSTDIR\defaults"
  RMDir /r "$INSTDIR\licenses"
  Delete "$INSTDIR\uninstall.exe"
  RMDir /REBOOTOK "$INSTDIR"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"

  ; Settings, thumbnails and smaller copies stay unless the person says so.
  ; Their own videos are never touched: the app only refers to them.
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Also delete your ${APP_NAME} settings, thumbnails and smaller copies?$\n$\nYour own videos and GIFs are not deleted either way." /SD IDNO IDNO keep
    RMDir /r "$APPDATA\${APP_NAME}"
    RMDir /r "$LOCALAPPDATA\${APP_NAME}"
    RMDir /r "$LOCALAPPDATA\${APP_ID}.settings"
  keep:
SectionEnd
