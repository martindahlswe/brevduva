; Brevduva's hooks in Tauri's NSIS installer (tauri.conf.json bundle.windows.nsis.installerHooks): taking over from the
; Electron app (0.11 and before, installed per user by electron-builder), which runs this installer to update itself
; ("<setup> --updated /S", with "--force-run" after Restart now: src-tauri/notice/electron-update.ts).
;   before installing: the Electron install is uninstalled silently, by its own uninstaller, which keeps the data folder
;     (%APPDATA%\Brevduva: config.json, postgres\, Local State with the key's key); the Tauri app uses that folder as is
;   after installing: "--force-run" starts the new version, as electron-builder's installer did

!include WordFunc.nsh

!macro NSIS_HOOK_PREINSTALL
  Push $R1
  Push $R2
  Push $R3
  Push $R4
  StrCpy $R1 0
  brevduva_electron_next:
    EnumRegKey $R2 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall" $R1
    StrCmp $R2 "" brevduva_electron_done
    IntOp $R1 $R1 + 1
    ; electron-builder's entry: its uninstaller is "Uninstall Brevduva.exe" (Tauri's own is uninstall.exe)
    ; its folder is what comes before it ("C:\...\Programs\brevduva\Uninstall Brevduva.exe" /currentuser): the entry
    ; has no InstallLocation
    ReadRegStr $R3 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\$R2" "UninstallString"
    ClearErrors
    ${WordFind} "$R3" "\Uninstall Brevduva.exe" "E+1{" $R3
    IfErrors brevduva_electron_next
    StrCpy $R4 $R3 1
    StrCmp $R4 '"' 0 +2
      StrCpy $R3 $R3 "" 1
    StrCmp $R3 "" brevduva_electron_next
    IfFileExists "$R3\Uninstall Brevduva.exe" 0 brevduva_electron_next
    DetailPrint "Removing the earlier Brevduva (Electron) from $R3"
    ; _?= runs the uninstaller where it is and waits for it; it quits the old app if it still runs
    ExecWait '"$R3\Uninstall Brevduva.exe" /S /currentuser _?=$R3'
    ; the uninstaller stays locked for a moment after it has quit, which would keep its folder too
    StrCpy $R4 0
    brevduva_electron_delete:
      ClearErrors
      Delete "$R3\Uninstall Brevduva.exe"
      IfErrors 0 +4
      IntOp $R4 $R4 + 1
      Sleep 500
      IntCmp $R4 20 0 brevduva_electron_delete
    RMDir /r "$R3"
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\$R2"
  brevduva_electron_done:
  Pop $R4
  Pop $R3
  Pop $R2
  Pop $R1
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ClearErrors
  ${GetOptions} $CMDLINE "--force-run" $R0
  ${IfNot} ${Errors}
    nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" ""
  ${EndIf}
!macroend

; what "Make Brevduva the Default Mail App" registered for this user (main.rs make_default)
!macro NSIS_HOOK_POSTUNINSTALL
  ${IfNot} $UpdateMode = 1
    DeleteRegKey HKCU "Software\Classes\Brevduva.mailto"
    DeleteRegKey HKCU "Software\Clients\Mail\Brevduva"
    DeleteRegValue HKCU "Software\Classes\mailto\OpenWithProgids" "Brevduva.mailto"
    DeleteRegKey HKCU "Software\Brevduva"
    DeleteRegValue HKCU "Software\RegisteredApplications" "Brevduva"
  ${EndIf}
!macroend
