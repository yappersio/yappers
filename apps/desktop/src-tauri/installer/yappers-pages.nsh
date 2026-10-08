; Only Yappers-specific page behavior; extraction, associations and upgrades remain upstream.
Var YappersModeCurrent
Var YappersModeAll
Var YappersLaunchCheckbox

Function YappersModePage
  Call SkipIfPassive
  !insertmacro MUI_HEADER_TEXT "Who is Yappers for?" "Install for yourself, or for everyone who uses this computer."
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateLabel} 0 0 100% 28u "Installing just for you does not require administrator permission."
  Pop $0
  ${NSD_CreateRadioButton} 12u 42u 95% 14u "Only for me (recommended)"
  Pop $YappersModeCurrent
  ${NSD_CreateRadioButton} 12u 68u 95% 14u "For everyone who uses this computer"
  Pop $YappersModeAll
  ${NSD_CreateLabel} 24u 88u 90% 24u "Windows will ask for administrator permission if needed."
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
        MessageBox MB_OK "Administrator permission was not granted. You can still install Yappers only for yourself."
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
  ${NSD_CreateCheckbox} 120u 130u 195u 12u "Launch Yappers now"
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
        MessageBox MB_OK "Administrator permission is needed to uninstall an all-users installation."
      ${EndIf}
      Quit
    ${EndIf}
  ${EndIf}
FunctionEnd
