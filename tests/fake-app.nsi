; Yalnızca deneme: gerçek bir uygulama yerine kurulan küçük program.
; makensis /DNAME="Stippla Test Trace" /DVERSION=0.1 /DEXE=<exe> /DOUT=<dosya> fake-app.nsi
Unicode true
Name "${NAME}"
OutFile "${OUT}"
RequestExecutionLevel user
SilentInstall silent
SilentUnInstall silent
InstallDir "$TEMP\${NAME}"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NAME}"
Section
  SetOutPath "$INSTDIR"
  File "/oname=${NAME}.exe" "${EXE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "${KEY}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${KEY}" "InstallLocation" '"$INSTDIR"'
  WriteRegStr HKCU "${KEY}" "MainBinaryName" "${NAME}.exe"
SectionEnd
Section Uninstall
  Delete "$INSTDIR\${NAME}.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${KEY}"
SectionEnd
