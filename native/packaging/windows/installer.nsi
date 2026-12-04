; RexaDB native (GPUI) installer.
;
; Build (from a staging directory that contains RexaDB\ as SOURCE_DIR):
;   makensis -DVERSION=1.2.3 -DSOURCE_DIR=RexaDB \
;            -DOUT_FILE=RexaDB_1.2.3_x64-setup.exe \
;            -DICON_FILE=C:/path/to/icon.ico installer.nsi
;
; The native updater runs this with `/P /R` (passive install, relaunch when
; done), matching Tauri's updater behaviour. `/S` is plain silent, `/R` relaunch.
; Installs per-user into %LOCALAPPDATA%\RexaDB.
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

!ifndef VERSION
!define VERSION "0.0.0"
!endif
!ifndef SOURCE_DIR
!define SOURCE_DIR "RexaDB"
!endif
!ifndef OUT_FILE
!define OUT_FILE "RexaDB-setup.exe"
!endif
!ifndef ICON_FILE
!define ICON_FILE "..\..\..\src-tauri\icons\icon.ico"
!endif

Name "RexaDB"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\RexaDB"
RequestExecutionLevel user
SetCompressor /SOLID lzma
Unicode True

!define MUI_ICON "${ICON_FILE}"
!define MUI_UNICON "${ICON_FILE}"
!define MUI_ABORTWARNING

; No directory page: the app and the updater always target the per-user install
; path, so files never land in a folder the user happened to pick.
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Var Relaunch
Var Silent

Function .onInit
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/S" $1
  ${IfNot} ${Errors}
    StrCpy $Silent "1"
    SetSilent silent
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "/P" $1
  ${IfNot} ${Errors}
    StrCpy $Silent "1"
    SetSilent silent
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "/RELAUNCH" $1
  ${IfNot} ${Errors}
    StrCpy $Relaunch "1"
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "/R" $1
  ${IfNot} ${Errors}
    StrCpy $Relaunch "1"
  ${EndIf}
FunctionEnd

Section "Install"
  SetShellVarContext current

  ; During an update the app spawns this installer and exits. Wait (up to 30s)
  ; for RexaDB.exe to go away before touching locked files, and abort instead of
  ; leaving a half-replaced installation if it is still running.
  StrCpy $0 0
  waitloop:
    nsExec::ExecToStack 'cmd /C tasklist /FI "IMAGENAME eq RexaDB.exe" /NH | find /I "RexaDB.exe"'
    Pop $1 ; exit code (0 = still running)
    Pop $2 ; command output
    StrCmp $1 "0" 0 waitdone
    Sleep 500
    IntOp $0 $0 + 1
    IntCmp $0 60 waittimeout waitloop
  waittimeout:
    ${If} $Silent == "1"
      DetailPrint "RexaDB is still running; aborting update."
      SetErrorLevel 2
    ${Else}
      MessageBox MB_ICONSTOP|MB_OK "RexaDB is still running. Close all RexaDB windows and run the installer again."
    ${EndIf}
    Abort
  waitdone:

  SetOutPath "$INSTDIR"
  ; Replace old app files but keep user data elsewhere.
  RMDir /r "$INSTDIR\jre"
  File /r "${SOURCE_DIR}\*.*"

  CreateShortCut "$DESKTOP\RexaDB.lnk" "$INSTDIR\RexaDB.exe" "" "$INSTDIR\RexaDB.exe" 0
  CreateDirectory "$SMPROGRAMS\RexaDB"
  CreateShortCut "$SMPROGRAMS\RexaDB\RexaDB.lnk" "$INSTDIR\RexaDB.exe" "" "$INSTDIR\RexaDB.exe" 0
  CreateShortCut "$SMPROGRAMS\RexaDB\Uninstall RexaDB.lnk" "$INSTDIR\uninstall.exe"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "Software\RexaDB" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RexaDB" "DisplayName" "RexaDB"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RexaDB" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RexaDB" "Publisher" "RexaDB"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RexaDB" "DisplayIcon" "$INSTDIR\RexaDB.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RexaDB" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RexaDB" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'

  ${If} $Relaunch == "1"
    Exec '"$INSTDIR\RexaDB.exe"'
  ${EndIf}
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  Delete "$DESKTOP\RexaDB.lnk"
  RMDir /r "$SMPROGRAMS\RexaDB"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RexaDB"
  DeleteRegKey HKCU "Software\RexaDB"

  ; Only delete files this installer owns. Anything else the user put into the
  ; install directory is left in place, and `RMDir` (no /r) removes the folder
  ; only when it is empty.
  Delete "$INSTDIR\RexaDB.exe"
  Delete "$INSTDIR\bridge.jar"
  RMDir /r "$INSTDIR\jre"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
