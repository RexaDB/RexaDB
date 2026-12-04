; RexaDB native (GPUI) installer.
;
; Build (from a staging directory that contains RexaDB\ as SOURCE_DIR):
;   makensis -DVERSION=1.2.3 -DSOURCE_DIR=RexaDB \
;            -DOUT_FILE=RexaDB_1.2.3_x64-setup.exe \
;            -DICON_FILE=C:/path/to/icon.ico installer.nsi
;
; The native updater runs this with `/P /R` (passive install, relaunch when
; done), matching Tauri's updater behaviour. `/S` is plain silent, `/R` relaunch.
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
InstallDirRegKey HKCU "Software\RexaDB" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
Unicode True

!define MUI_ICON "${ICON_FILE}"
!define MUI_UNICON "${ICON_FILE}"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Var Relaunch

Function .onInit
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/S" $1
  IfErrors +2 0
  SetSilent silent
  ClearErrors
  ${GetOptions} $R0 "/P" $1
  IfErrors +2 0
  SetSilent silent
  ClearErrors
  ${GetOptions} $R0 "/RELAUNCH" $1
  IfErrors 0 relaunch
  ClearErrors
  ${GetOptions} $R0 "/R" $1
  IfErrors done relaunch
relaunch:
  StrCpy $Relaunch "1"
done:
FunctionEnd

Section "Install"
  SetShellVarContext current
  ; During an update the old app is still shutting down. Wait (up to 10s) until
  ; RexaDB.exe has exited, otherwise Windows refuses to overwrite the locked exe.
  StrCpy $0 0
  waitloop:
    nsExec::ExecToStack 'cmd /C tasklist /FI "IMAGENAME eq RexaDB.exe" /NH | find /I "RexaDB.exe"'
    Pop $1 ; exit code (0 = still running)
    Pop $2 ; command output
    StrCmp $1 "0" 0 waitdone
    Sleep 500
    IntOp $0 $0 + 1
    IntCmp $0 20 waitdone waitloop waitdone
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
  RMDir /r "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RexaDB"
  DeleteRegKey HKCU "Software\RexaDB"
SectionEnd
