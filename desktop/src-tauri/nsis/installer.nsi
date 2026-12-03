; Tauri v2 hooks. Keep currentUser installs: elevate only firewall setup,
; not the app or its settings. The helper skips UAC when rules already match.
; Built/staged by beforeBundleCommand for the installer's target architecture.
!define PLENUM_FIREWALL_SOURCE "${__FILEDIR__}\bin\plenum-firewall.exe"

!macro PLENUM_FIREWALL ACTION
  Push $0
  InitPluginsDir
  File /oname=$PLUGINSDIR\plenum-firewall.exe "${PLENUM_FIREWALL_SOURCE}"
  DetailPrint "${ACTION} Plenum LAN access (Private networks / local subnet only)..."
  nsExec::ExecToLog '"$PLUGINSDIR\plenum-firewall.exe" ${ACTION} "$INSTDIR\${MAINBINARYNAME}.exe"'
  Pop $0
  ${If} $0 != 0
    DetailPrint "Plenum firewall setup did not complete (code $0)."
    ${If} "${ACTION}" == "Install"
      MessageBox MB_OK|MB_ICONEXCLAMATION "Plenum could not set up LAN access. Administrator approval may have been cancelled, or a network policy may prevent setup. LAN transfers may use WebRTC instead. See installer details (code $0)." /SD IDOK
    ${Else}
      MessageBox MB_OK|MB_ICONEXCLAMATION "Plenum could not remove its LAN firewall rules. Administrator approval or your organization's network administrator may be needed to clean them up. See installer details (code $0)." /SD IDOK
    ${EndIf}
  ${EndIf}
  Pop $0
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro PLENUM_FIREWALL Install
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; Only clean up after app removal succeeds, not before a running-app check
  ; that the user can cancel. The helper does not require the EXE on uninstall.
  ; Update mode replaces files without removing this installation's allowance.
  ${If} $UpdateMode != 1
    !insertmacro PLENUM_FIREWALL Uninstall
  ${EndIf}
!macroend
