; Included by the installer that Tauri makes (bundle.windows.nsis.installerHooks).

!macro NSIS_HOOK_PREUNINSTALL
  ; "Let AI agents get your captures" put this folder on the user's PATH. The program takes it off
  ; again: NSIS cuts long texts, and a PATH can be long. Not for an update: the folder stays.
  ${If} $UpdateMode <> 1
  ${AndIf} ${FileExists} "$INSTDIR\snapter-cli.exe"
    nsExec::Exec '"$INSTDIR\snapter-cli.exe" --leave-path'
    Pop $0
  ${EndIf}
!macroend
