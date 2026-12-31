; The dock (muelle.exe) is a bundled sidecar, not the Tauri main binary, so the
; installer stops and starts it itself.
!include "${__FILEDIR__}\taskbar.nsh"
!define MUELLE_INSTALLER_DIRECTORY "${__FILEDIR__}"
!include "${__FILEDIR__}\privacy-preferences.nsh"

; How long to wait, in tenths of a second. A clean quit gives the Windows
; taskbar back itself, and the dock, its watchdog and search worker took 7-13 s
; to exit after `--quit` (measured). Forcing them after 5 s and copying 0.3 s
; later, with no check that they had exited, left the old muelle.exe in place
; on about one silent update in three.
!define MUELLE_QUIT_WAIT 250
!define MUELLE_KILL_WAIT 50
!define /math MUELLE_GIVE_UP ${MUELLE_QUIT_WAIT} + ${MUELLE_KILL_WAIT}
!define MUELLE_UNLOCK_WAIT 50

; Whether muelle.exe could be opened for writing once the dock had stopped.
Var MuelleDockUnlocked

; Quits the dock, gives the Windows taskbar back and waits for every
; muelle.exe (dock, watchdog and workers) to exit and release its file, so it
; can be replaced.
!macro MUELLE_STOP_DOCK
  ${If} ${FileExists} "$INSTDIR\muelle.exe"
    ExecWait '"$INSTDIR\muelle.exe" --quit'
  ${EndIf}
  StrCpy $MuelleDockStopped 0
  StrCpy $R8 0
  ${Do}
    nsis_tauri_utils::FindProcessCurrentUser "muelle.exe"
    Pop $R9
    ${If} $R9 <> 0
      StrCpy $MuelleDockStopped 1
      ${Break}
    ${EndIf}
    ${If} $R8 >= ${MUELLE_GIVE_UP}
      ${Break}
    ${EndIf}
    ${If} $R8 >= ${MUELLE_QUIT_WAIT}
      ; Still running after a clean quit had its time: force it, once a
      ; second, until none is left.
      IntOp $R7 $R8 % 10
      ${If} $R7 = 0
        nsis_tauri_utils::KillProcessCurrentUser "muelle.exe"
        Pop $R9
      ${EndIf}
    ${EndIf}
    Sleep 100
    IntOp $R8 $R8 + 1
  ${Loop}
  ; The processes are gone; their file can stay held a moment longer (an
  ; antivirus scanning it, for one). Wait until it can really be written.
  StrCpy $MuelleDockUnlocked 1
  ${If} $MuelleDockStopped = 1
  ${AndIf} ${FileExists} "$INSTDIR\muelle.exe"
    StrCpy $MuelleDockUnlocked 0
    StrCpy $R8 0
    ${Do}
      ClearErrors
      FileOpen $R9 "$INSTDIR\muelle.exe" a
      ${IfNot} ${Errors}
        FileClose $R9
        StrCpy $MuelleDockUnlocked 1
        ${Break}
      ${EndIf}
      ${If} $R8 >= ${MUELLE_UNLOCK_WAIT}
        ${Break}
      ${EndIf}
      Sleep 100
      IntOp $R8 $R8 + 1
    ${Loop}
  ${EndIf}
  StrCpy $MuelleTaskbarRestored 0
  ${If} $MuelleDockStopped = 1
    !insertmacro MUELLE_RESTORE_TASKBAR
    ; Not while Muelle runs: the install stops there and leaves it as it was,
    ; and without its hook the genie would no longer catch a minimize.
    !insertmacro MUELLE_FREE_HOOK
    !insertmacro MUELLE_STOP_SETTINGS
  ${EndIf}
!macroend

; Settings (muelle-settings.exe, the main binary) may still be running: the
; window an update was started from, or a background update the dock began.
; Only the dock, its helpers or Settings itself start it, and they are gone
; by now, so once stopped it stays stopped. Left to the template's Restart
; Manager check instead, a copy it could not end aborted the install with
; "Failed to kill Muelle" (issue #286).
!macro MUELLE_STOP_SETTINGS
  StrCpy $R8 0
  ${Do}
    nsis_tauri_utils::FindProcessCurrentUser "muelle-settings.exe"
    Pop $R9
    ${If} $R9 <> 0
    ${OrIf} $R8 >= 30
      ${Break}
    ${EndIf}
    nsis_tauri_utils::KillProcessCurrentUser "muelle-settings.exe"
    Pop $R9
    Sleep 100
    IntOp $R8 $R8 + 1
  ${Loop}
!macroend

; The genie's hook DLL is loaded into other programs while the dock runs.
; They let go of it once the dock has quit and they handle a message, which
; it prompts, but an idle one may still hold it. A file in use can be renamed,
; though not replaced or deleted: move it aside, so the new copy can be
; written, and delete it (and any left from earlier runs) where possible.
!macro MUELLE_FREE_HOOK
  Push $9
  Delete "$INSTDIR\muelle_hook.*.old"
  ${If} ${FileExists} "$INSTDIR\muelle_hook.dll"
    System::Call 'kernel32::GetTickCount() i.r9'
    Rename "$INSTDIR\muelle_hook.dll" "$INSTDIR\muelle_hook.$9.old"
    Delete "$INSTDIR\muelle_hook.$9.old"
  ${EndIf}
  ClearErrors
  Pop $9
!macroend

!macro NSIS_HOOK_PREINSTALL
  ; Never report success with the old dock left in place: a silent install
  ; skips a file it cannot write. Nothing has been copied yet.
  !insertmacro MUELLE_STOP_DOCK
  ${If} $MuelleDockStopped <> 1
    SetErrorLevel 2
    Abort "Muelle could not be closed, so it was not updated. Quit Muelle and run the installer again."
  ${EndIf}
  ${If} $MuelleDockUnlocked <> 1
    ; Stopped but its file is still held: bring the dock back as it was.
    nsis_tauri_utils::RunAsUser "$INSTDIR\muelle.exe" ""
    SetErrorLevel 2
    Abort "Muelle's file is in use by another program, so it was not updated. Run the installer again in a moment."
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ${If} $MuellePrivacyOffline = 1
    Push "$APPDATA\Muelle"
    Call MuelleApplyPrivacyPreferences
    ${If} ${Errors}
      Abort "Could not save privacy preferences. Muelle has not been started."
    ${EndIf}
  ${EndIf}
  ; Updates keep whatever the user chose in Settings.
  ${If} $UpdateMode <> 1
    ExecWait '"$INSTDIR\muelle.exe" --autostart on'
  ${EndIf}
  ; Unelevated, even if the installer was run as administrator.
  nsis_tauri_utils::RunAsUser "$INSTDIR\muelle.exe" ""
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro MUELLE_STOP_DOCK
  ${If} $MuelleTaskbarRestored <> 1
    SetErrorLevel 2
    Abort "Windows taskbar restoration could not be verified. Uninstall stopped before removing Muelle or recovery data. Retry when Explorer is responding."
  ${EndIf}
  ; Removes the logon task (and an older Run entry), which would otherwise
  ; keep pointing at the deleted muelle.exe. Updates keep it.
  ${If} $UpdateMode <> 1
  ${AndIf} ${FileExists} "$INSTDIR\muelle.exe"
    ExecWait '"$INSTDIR\muelle.exe" --autostart off'
    ; Claude Code would keep calling the deleted file.
    ExecWait '"$INSTDIR\muelle.exe" --remove-claude-hooks'
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    SetShellVarContext current
    ; Never erase a recovery record unless restoration has been confirmed.
    ${If} $MuelleTaskbarRestored = 1
      RmDir /r "$LOCALAPPDATA\Muelle"
    ${EndIf}
    ; Where Muelle remembers that it starts with Windows.
    DeleteRegKey HKCU "Software\Muelle"
    ${If} $DeleteAppDataCheckboxState = 1
      RmDir /r "$APPDATA\Muelle"
    ${EndIf}
  ${EndIf}
!macroend
