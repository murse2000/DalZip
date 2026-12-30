; Remove only DalZip's older releases. A mapped DLL stays until the next
; install/uninstall. Do not ask for elevation or restart Explorer.
!macro DalZipCleanOldShell
  System::Store "s"
  Delete "$INSTDIR\DalZipShell.dll" ; legacy, before versioned shell resources
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\shell") i.r0'
  IntOp $0 $0 & 0x400 ; FILE_ATTRIBUTE_REPARSE_POINT or INVALID_FILE_ATTRIBUTES
  ${If} $0 = 0
    FindFirst $0 $1 "$INSTDIR\shell\DalZipShell-*.dll"
    ${While} $1 != ""
      ; Only accept a canonical numeric major.minor.patch filename.
      StrCpy $2 $1 -4 12
      ${WordFind} "$2" "." "+1" $3
      ${WordFind} "$2" "." "+2" $4
      ${WordFind} "$2" "." "+3" $5
      IntFmt $3 "%u" $3
      IntFmt $4 "%u" $4
      IntFmt $5 "%u" $5
      ${If} $1 == "DalZipShell-$3.$4.$5.dll"
        ${VersionCompare} "${VERSION}" "$2" $3
        ${If} $3 = 1
          Delete "$INSTDIR\shell\$1"
        ${EndIf}
      ${EndIf}
      FindNext $0 $1
    ${EndWhile}
    FindClose $0
  ${EndIf}
  ClearErrors
  System::Store "l"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ClearErrors
  WriteRegStr HKCU "Software\DalZip" "Executable" "$INSTDIR\DalZip.exe"
  WriteRegStr HKCU "Software\Classes\CLSID\{627ED496-2F22-459E-A0EC-D2459E46C191}\InprocServer32" "" "$INSTDIR\shell\DalZipShell-${VERSION}.dll"
  WriteRegStr HKCU "Software\Classes\CLSID\{627ED496-2F22-459E-A0EC-D2459E46C191}\InprocServer32" "ThreadingModel" "Apartment"
  WriteRegStr HKCU "Software\Classes\*\shell\DalZip" "ExplorerCommandHandler" "{627ED496-2F22-459E-A0EC-D2459E46C191}"
  WriteRegStr HKCU "Software\Classes\*\shell\DalZip" "MultiSelectModel" "Player"
  WriteRegStr HKCU "Software\Classes\Directory\shell\DalZip" "ExplorerCommandHandler" "{627ED496-2F22-459E-A0EC-D2459E46C191}"
  WriteRegStr HKCU "Software\Classes\Directory\shell\DalZip" "MultiSelectModel" "Player"
  WriteRegStr HKCU "Software\Classes\CLSID\{627ED496-2F22-459E-A0EC-D2459E46C192}\InprocServer32" "" "$INSTDIR\shell\DalZipShell-${VERSION}.dll"
  WriteRegStr HKCU "Software\Classes\CLSID\{627ED496-2F22-459E-A0EC-D2459E46C192}\InprocServer32" "ThreadingModel" "Apartment"
  WriteRegStr HKCU "Software\Classes\*\shell\DalZipExtract" "ExplorerCommandHandler" "{627ED496-2F22-459E-A0EC-D2459E46C192}"
  WriteRegStr HKCU "Software\Classes\*\shell\DalZipExtract" "MultiSelectModel" "Player"
  WriteRegStr HKCU "Software\Classes\CLSID\{627ED496-2F22-459E-A0EC-D2459E46C193}\InprocServer32" "" "$INSTDIR\shell\DalZipShell-${VERSION}.dll"
  WriteRegStr HKCU "Software\Classes\CLSID\{627ED496-2F22-459E-A0EC-D2459E46C193}\InprocServer32" "ThreadingModel" "Apartment"
  WriteRegStr HKCU "Software\Classes\*\shell\DalZipExtractTo" "ExplorerCommandHandler" "{627ED496-2F22-459E-A0EC-D2459E46C193}"
  WriteRegStr HKCU "Software\Classes\*\shell\DalZipExtractTo" "MultiSelectModel" "Player"
  ${IfNot} ${Errors}
    !insertmacro DalZipCleanOldShell
  ${EndIf}
!macroend
!macro NSIS_HOOK_PREUNINSTALL
  DeleteRegKey HKCU "Software\Classes\*\shell\DalZipExtractTo"
  DeleteRegKey HKCU "Software\Classes\CLSID\{627ED496-2F22-459E-A0EC-D2459E46C193}"
  DeleteRegKey HKCU "Software\Classes\*\shell\DalZipExtract"
  DeleteRegKey HKCU "Software\Classes\CLSID\{627ED496-2F22-459E-A0EC-D2459E46C192}"
  DeleteRegKey HKCU "Software\Classes\*\shell\DalZip"
  DeleteRegKey HKCU "Software\Classes\Directory\shell\DalZip"
  DeleteRegKey HKCU "Software\Classes\CLSID\{627ED496-2F22-459E-A0EC-D2459E46C191}"
  DeleteRegValue HKCU "Software\RegisteredApplications" "DalZip"
  DeleteRegKey HKCU "Software\DalZip"
  !insertmacro DalZipCleanOldShell
!macroend
