; The browser keeps wormhole-host.exe running, and a running program cannot be replaced.
; It can be renamed, though. The old copy goes away at the next update or when uninstalling.
!macro NSIS_HOOK_PREINSTALL
  Delete "$INSTDIR\wormhole-host.*.old"
  Push $0
  System::Call "kernel32::GetTickCount() i .r0"
  Rename "$INSTDIR\wormhole-host.exe" "$INSTDIR\wormhole-host.$0.old"
  Pop $0
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Delete "$INSTDIR\wormhole-host.*.old"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  Delete "$INSTDIR\wormhole-host.*.old"
  RMDir "$INSTDIR"
!macroend
