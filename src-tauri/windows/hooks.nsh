; Windows caches app icons by file path, so after an update that changes the icon the
; taskbar, Start menu and desktop shortcuts can keep showing the old one. Ask the shell
; to drop its cached icons once the new files are in place.
!macro NSIS_HOOK_POSTINSTALL
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0x1000, p 0, p 0)'
  IfFileExists "$SYSDIR\ie4uinit.exe" 0 +2
    nsExec::Exec '"$SYSDIR\ie4uinit.exe" -show'
!macroend

; Uninstalling from Windows' own Installed Apps: Still first takes away what this uninstaller doesn't
; know about, the still command and the "Open with Still" entries. If the box to delete Still's data is
; ticked, the saved passwords and API keys in Credential Manager go too, and Git gets back the settings Still changed for all commits. Nothing is touched when this
; runs for an update. If an entry can't be removed, uninstalling goes on.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    StrCpy $R9 "--before-uninstall"
    ${If} $DeleteAppDataCheckboxState = 1
      StrCpy $R9 "--before-uninstall --saved-secrets"
    ${EndIf}
    nsExec::Exec /TIMEOUT=30000 '"$INSTDIR\${MAINBINARYNAME}.exe" $R9'
    Pop $R9
    ${If} $DeleteAppDataCheckboxState = 1
    ${AndIf} $R9 != 0
      DetailPrint "Some saved passwords and API keys may still be in Windows Credential Manager (names ending in ${BUNDLEID})."
    ${EndIf}
  ${EndIf}
!macroend
