; Only Yappers-specific page behavior; extraction, associations and upgrades remain upstream.
; Its text lives in the language files (English.nsh, Turkish.nsh).

; This folder (src-tauri/installer). Tauri includes this file from here but its copies of the
; language files from its output folder, so they find terms-tr.txt through this.
!define YAPPERS_INSTALLER_DIR "${__FILEDIR__}"
Var YappersModeCurrent
Var YappersModeAll
Var YappersLaunchCheckbox

Function YappersModePage
  Call SkipIfPassive
  !insertmacro MUI_HEADER_TEXT "$(yappersModeTitle)" "$(yappersModeSubtitle)"
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateLabel} 0 0 100% 28u "$(yappersModeIntro)"
  Pop $0
  ${NSD_CreateRadioButton} 12u 42u 95% 14u "$(yappersModeCurrentUser)"
  Pop $YappersModeCurrent
  ${NSD_CreateRadioButton} 12u 68u 95% 14u "$(yappersModeAllUsers)"
  Pop $YappersModeAll
  ${NSD_CreateLabel} 24u 88u 90% 24u "$(yappersModeElevation)"
  Pop $0
  ${If} $MultiUser.InstallMode == "AllUsers"
    ${NSD_Check} $YappersModeAll
  ${Else}
    ${NSD_Check} $YappersModeCurrent
  ${EndIf}
  nsDialogs::Show
FunctionEnd

Function YappersModeLeave
  ${NSD_GetState} $YappersModeAll $0
  ${If} $0 == ${BST_CHECKED}
    ${If} $MultiUser.Privileges != "Admin"
    ${AndIf} $MultiUser.Privileges != "Power"
      ClearErrors
      ExecShell "runas" "$EXEPATH" "/AllUsers"
      ${If} ${Errors}
        MessageBox MB_OK "$(yappersModeDenied)"
        Abort
      ${EndIf}
      Quit
    ${EndIf}
    Call MultiUser.InstallMode.AllUsers
  ${Else}
    Call MultiUser.InstallMode.CurrentUser
  ${EndIf}
FunctionEnd

Function EnableYappersStartup
  ; Run in the interactive user's context, including an elevated all-users install.
  nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" "--configure-startup=on"
  Pop $0
FunctionEnd

Function YappersFinishShow
  ${NSD_CreateCheckbox} 120u 130u 195u 12u "$(yappersFinishLaunch)"
  Pop $YappersLaunchCheckbox
  SetCtlColors $YappersLaunchCheckbox "${MUI_TEXTCOLOR}" "${MUI_BGCOLOR}"
  ${NSD_Check} $YappersLaunchCheckbox
FunctionEnd

Function YappersFinishLeave
  ${NSD_GetState} $mui.FinishPage.Run $0
  ${If} $0 != ${BST_CHECKED}
    nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" "--configure-startup=off"
    Pop $0
  ${EndIf}
  ${NSD_GetState} $mui.FinishPage.ShowReadme $0
  ${If} $0 != ${BST_CHECKED}
    !insertmacro IsShortcutTarget "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    Pop $0
    ${If} $0 = 1
      Delete "$DESKTOP\${PRODUCTNAME}.lnk"
    ${EndIf}
  ${EndIf}
  ${NSD_GetState} $YappersLaunchCheckbox $0
  ${If} $0 == ${BST_CHECKED}
    Call RunMainBinary
  ${EndIf}
FunctionEnd

Function RecordYappersInstall
  FileOpen $0 "$INSTDIR\.yappers-install-generation" w
  System::Call "kernel32::GetTickCount64() l .r1"
  FileWrite $0 "${VERSION}-$1"
  FileClose $0
  ${If} $UpdateMode <> 1
    ${If} $PassiveMode = 1
    ${OrIf} ${Silent}
      ${GetOptions} $CMDLINE "/NOAUTOSTART" $0
      ${If} ${Errors}
        Call EnableYappersStartup
      ${Else}
        nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" "--configure-startup=off"
        Pop $0
      ${EndIf}
    ${EndIf}
  ${EndIf}
FunctionEnd

Function un.YappersEnsureElevation
  ; A user-level manifest also covers the uninstaller. Elevate only an
  ; all-users installation, identified by its own exact registered directory.
  ReadRegStr $0 HKLM "${MANUPRODUCTKEY}" ""
  ${If} $0 == $INSTDIR
    UserInfo::GetAccountType
    Pop $0
    ${If} $0 != "Admin"
    ${AndIf} $0 != "Power"
      ${GetParameters} $0
      ClearErrors
      ExecShell "runas" "$INSTDIR\uninstall.exe" "$0 /AllUsers"
      ${If} ${Errors}
        MessageBox MB_OK "$(yappersUninstallNeedsAdmin)"
      ${EndIf}
      Quit
    ${EndIf}
  ${EndIf}
FunctionEnd
