; LexiGame Windows NSIS Installer Script (x86_64)
; Requires NSIS 3.x with MUI2, x64, and FileFunc headers.

Unicode True

!include "MUI2.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"

!ifndef VERSION
  !define VERSION "0.1.0"
!endif
!ifndef APP_BIN
  !define APP_BIN "lexigame.exe"
!endif
!ifndef CTL_BIN
  !define CTL_BIN "lexigame-ctl.exe"
!endif
!ifndef BIN_DIR
  !define BIN_DIR "..\..\target\release"
!endif
!ifndef DATA_DIR
  !define DATA_DIR "..\..\data"
!endif
!ifndef ROOT_DIR
  !define ROOT_DIR "..\.."
!endif
!ifndef OUT_FILE
  !define OUT_FILE "LexiGame-${VERSION}-windows-x86_64-setup.exe"
!endif

!define APP_NAME "LexiGame"
!define APP_PUBLISHER "LexiGame Contributors"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define APP_REG_KEY "Software\${APP_NAME}"

Name "${APP_NAME} ${VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "${APP_REG_KEY}" "InstallDir"

; Per-user install avoids UAC prompts and keeps RegisterHotKey in the same
; UIPI integrity level as standard unelevated games.
RequestExecutionLevel user
ShowInstDetails show
ShowUnInstDetails show

; Modern UI configuration
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_BIN}"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ${APP_NAME}"
!define MUI_FINISHPAGE_SHOWREADME "$INSTDIR\RUNTIME_NOTES.txt"
!define MUI_FINISHPAGE_SHOWREADME_TEXT "View Windows Runtime & Compatibility Notes"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${ROOT_DIR}\THIRD_PARTY_NOTICES.md"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_COMPONENTS
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "LexiGame requires 64-bit Windows 10 (build 19041+) or Windows 11."
    Abort
  ${EndIf}
FunctionEnd

Section "LexiGame Application (Required)" SecApp
  SectionIn RO

  SetOutPath "$INSTDIR"
  File "${BIN_DIR}\${APP_BIN}"
  File "${BIN_DIR}\${CTL_BIN}"
  File "${ROOT_DIR}\packaging\windows\RUNTIME_NOTES.txt"
  File "${ROOT_DIR}\README.md"
  File "${ROOT_DIR}\THIRD_PARTY_NOTICES.md"

  SetOutPath "$INSTDIR\docs"
  File "${ROOT_DIR}\docs\BUILD_AND_COMPATIBILITY.md"

  SetOutPath "$INSTDIR\scripts"
  File "${ROOT_DIR}\scripts\fetch_ocr_models.py"

  ; Unified Seam 5 user data layout under %LOCALAPPDATA%\LexiGame
  SetOutPath "$LOCALAPPDATA\${APP_NAME}"
  File "${DATA_DIR}\lexicon.db"
  CreateDirectory "$LOCALAPPDATA\${APP_NAME}\media"
  CreateDirectory "$LOCALAPPDATA\${APP_NAME}\media\screenshots"
  CreateDirectory "$LOCALAPPDATA\${APP_NAME}\media\audio"
  CreateDirectory "$LOCALAPPDATA\${APP_NAME}\models"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Start Menu shortcuts
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_BIN}" "" "$INSTDIR\${APP_BIN}" 0
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Runtime Notes.lnk" "$INSTDIR\RUNTIME_NOTES.txt"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe"

  ; Registry metadata for Add/Remove Programs (HKCU)
  WriteRegStr HKCU "${APP_REG_KEY}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${APP_REG_KEY}" "DataDir" "$LOCALAPPDATA\${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\${APP_BIN}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" "$\"$INSTDIR\Uninstall.exe$\""
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "Desktop Shortcut" SecDesktop
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_BIN}" "" "$INSTDIR\${APP_BIN}" 0
SectionEnd

LangString DESC_SecApp ${LANG_ENGLISH} "Installs the LexiGame overlay binary, lexigame-ctl CLI, documentation, and offline lexicon.db to %LOCALAPPDATA%\LexiGame."
LangString DESC_SecDesktop ${LANG_ENGLISH} "Creates a Desktop shortcut for LexiGame."
LangString DESC_SecApp ${LANG_SIMPCHINESE} "安装 LexiGame 主程序、lexigame-ctl 命令行工具、文档以及 %LOCALAPPDATA%\LexiGame 离线词库。"
LangString DESC_SecDesktop ${LANG_SIMPCHINESE} "在桌面创建 LexiGame 快捷方式。"

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecApp} $(DESC_SecApp)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} $(DESC_SecDesktop)
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  Delete "$INSTDIR\${APP_BIN}"
  Delete "$INSTDIR\${CTL_BIN}"
  Delete "$INSTDIR\RUNTIME_NOTES.txt"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\docs\BUILD_AND_COMPATIBILITY.md"
  RMDir "$INSTDIR\docs"
  Delete "$INSTDIR\scripts\fetch_ocr_models.py"
  RMDir "$INSTDIR\scripts"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Runtime Notes.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"
  Delete "$DESKTOP\${APP_NAME}.lnk"

  ; Remove read-only bundled lexicon while preserving user FSRS database & media by default
  Delete "$LOCALAPPDATA\${APP_NAME}\lexicon.db"

  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "${APP_REG_KEY}"
SectionEnd

Section /o "un.Remove FSRS Flashcards & Media Cache" un.SecUserData
  RMDir /r "$LOCALAPPDATA\${APP_NAME}"
SectionEnd

LangString DESC_un_SecUserData ${LANG_ENGLISH} "Deletes %LOCALAPPDATA%\LexiGame including your FSRS review database (lexigame.db), screenshots, audio cache, and OCR models."
LangString DESC_un_SecUserData ${LANG_SIMPCHINESE} "删除 %LOCALAPPDATA%\LexiGame 中的个人 FSRS 记忆库 (lexigame.db)、截图、音频缓存与 OCR 模型。"

!insertmacro MUI_UNFUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${un.SecUserData} $(DESC_un_SecUserData)
!insertmacro MUI_UNFUNCTION_DESCRIPTION_END
