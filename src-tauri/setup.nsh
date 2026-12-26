; Stippla Studio kurulum dosyasının ekleri. SPDX-License-Identifier: GPL-3.0-or-later
; Program %LOCALAPPDATA%\Programs altına kurulur: %LOCALAPPDATA%\Stippla Studio uygulamaların klasörü olabilir.
!define MUI_CUSTOMFUNCTION_GUIINIT StipplaProgramDir

; PRODUCTNAME bu dosyadan sonra tanımlanır; $(^Name) aynı addır.
Function StipplaProgramDir
  StrCmp $INSTDIR "$LOCALAPPDATA\$(^Name)" 0 +2
    StrCpy $INSTDIR "$LOCALAPPDATA\Programs\$(^Name)"
FunctionEnd

; Sessiz kurulumda pencere açılmaz, yer burada düzeltilir.
!macro NSIS_HOOK_PREINSTALL
  ${If} ${Silent}
    Call StipplaProgramDir
    SetOutPath $INSTDIR
    ; Şablon eski yeri boş olarak açmıştı; doluysa silinmez.
    RMDir "$LOCALAPPDATA\${PRODUCTNAME}"
  ${EndIf}
!macroend

; Kurulum dosyasının yanındaki paketler ilk ekranda hazır gelsin.
!macro NSIS_HOOK_POSTINSTALL
  IfFileExists "$EXEDIR\packages\stippla-packages.json" 0 stippla_packages_done
    WriteRegStr HKCU "Software\${PRODUCTNAME}" "Packages" "$EXEDIR\packages"
  stippla_packages_done:
!macroend

; Kök klasörün yeri kalır: uygulamalar ve dosyalar yerindedir, yeniden kurulumda bulunurlar.
; Güncelleme dışında tarayıcı önbelleği ve kurulum dosyasının kendi kaydı silinir. Önbellek kapanan sayfanın elinde
; birkaç saniye daha kalabilir; o sürede silinemeyen dosya bırakılır.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\${PRODUCTNAME}" "Packages"
    DeleteRegKey HKCU "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKCU "${MANUKEY}"
    ReadRegStr $R0 HKCU "Software\${PRODUCTNAME}" "Root"
    ${For} $R1 1 10
      RMDir /r "$LOCALAPPDATA\${BUNDLEID}"
      ${If} $R0 != ""
        RMDir /r "$R0\Launcher\cache\webview"
      ${EndIf}
      ${IfNot} ${FileExists} "$LOCALAPPDATA\${BUNDLEID}\*.*"
      ${AndIfNot} ${FileExists} "$R0\Launcher\cache\webview\*.*"
        ${ExitFor}
      ${EndIf}
      Sleep 300
    ${Next}
  ${EndIf}
!macroend
