; Instalátor Golema. Sestavuje ho scripts/build_installer.py (předá VERSION, LISTS, OUTFILE a ICON).
;
; Všechno leží ve zvolené složce: programy, nastavení, modely (model\) i data (data\). Modely a
; pomocné programy stahuje golem.exe podle config\downloads.toml, takže přerušené stahování naváže
; tady i v aplikaci (Nastavení, Lokální modely).
;
; Tichá instalace: Golem-Setup.exe /S /LANG=cs|en /GROUPS=none|"qwen4-q2 memory" /D=C:\Golem
; Aktualizace z aplikace (golem-app/src/update.rs) přidává /UPDATE: zástupce na ploše nechá, jak je,
; a na konci Golema spustí.

Unicode true
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include MUI2.nsh
!include LogicLib.nsh
!include nsDialogs.nsh
!include Sections.nsh
!include FileFunc.nsh
!include WinVer.nsh
!include x64.nsh

!define UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\Golem"
!define WEBVIEW "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"

Name "Golem"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\Golem"
InstallDirRegKey HKCU "Software\Golem" "InstallDir"
BrandingText "Golem ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Golem"
VIAddVersionKey "FileDescription" "Golem Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "CompanyName" "MindForgeSynaptix"
VIAddVersionKey "LegalCopyright" "MindForgeSynaptix, Apache-2.0"

Var Groups      ; vybrané skupiny ke stažení, oddělené mezerou
Var Model       ; hlavní model
Var Best        ; doporučený model podle RAM
Var Ram         ; GB
Var Update      ; 1 = spustil ho Golem, aby se aktualizoval
Var Fresh       ; 1 = první instalace do téhle složky
Var Process     ; běžící stahování
Var Ini
Var State
Var Text
Var LabelItem
Var LabelSpeed
Var Bar
Var Retry
Var Later

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING
!define MUI_WELCOMEFINISHPAGE_BITMAP "${__FILEDIR__}\side.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "${__FILEDIR__}\side.bmp"
!define MUI_COMPONENTSPAGE_SMALLDESC
!define MUI_LANGDLL_REGISTRY_ROOT HKCU
!define MUI_LANGDLL_REGISTRY_KEY "Software\Golem"
!define MUI_LANGDLL_REGISTRY_VALUENAME "InstallerLanguage"
!define MUI_LANGDLL_ALWAYSSHOW
!define MUI_LANGDLL_WINDOWTITLE "Golem"
!define MUI_LANGDLL_INFO "Vyber jazyk / Choose a language"
!define MUI_CUSTOMFUNCTION_ABORT StopDownload

!define MUI_WELCOMEPAGE_TITLE "$(T_Welcome)"
!define MUI_WELCOMEPAGE_TEXT "$(T_WelcomeText)"
!insertmacro MUI_PAGE_WELCOME
!define MUI_COMPONENTSPAGE_TEXT_TOP "$(T_Pick)"
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE CheckModels
!insertmacro MUI_PAGE_COMPONENTS
!define MUI_DIRECTORYPAGE_TEXT_TOP "$(T_Folder)"
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE CheckFolder
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
Page custom DownloadPage DownloadLeave
!define MUI_FINISHPAGE_RUN "$INSTDIR\golem-desktop.exe"
!define MUI_FINISHPAGE_RUN_TEXT "$(T_Run)"
!define MUI_FINISHPAGE_TEXT "$(T_Finish)"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_COMPONENTS
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "Czech"
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_RESERVEFILE_LANGDLL

!macro T NAME CS EN
  LangString ${NAME} ${LANG_CZECH} "${CS}"
  LangString ${NAME} ${LANG_ENGLISH} "${EN}"
!macroend
!insertmacro T T_Welcome "Golem ${VERSION}" "Golem ${VERSION}"
!insertmacro T T_WelcomeText "Golem je osobní AI agent, který běží přímo na tomhle počítači.$\r$\n$\r$\nV dalších krocích vybereš modely a složku. Vybrané modely se stáhnou rovnou při instalaci, mají ale desítky GB. Stahování jde kdykoli přerušit a dokončit později v aplikaci.$\r$\n$\r$\nLokální modely potřebují grafickou kartu NVIDIA a aspoň 16 GB RAM." "Golem is a personal AI agent that runs right on this computer.$\r$\n$\r$\nNext you will choose models and a folder. The chosen models are downloaded during installation, but they take tens of GB. You can stop the download at any time and finish it later in the app.$\r$\n$\r$\nLocal models need an NVIDIA graphics card and at least 16 GB of RAM."
!insertmacro T T_Pick "Tenhle počítač má $Ram GB RAM. Do 32 GB zvol Qwen4 Q2, od 48 GB Qwen4 Q4. Všechno ostatní jde přidat i později v Nastavení." "This computer has $Ram GB of RAM. Up to 32 GB choose Qwen4 Q2, from 48 GB choose Qwen4 Q4. Everything else can be added later in Settings."
!insertmacro T T_Folder "Všechno se uloží do jedné složky: program, modely i tvoje data. Vyber disk, kde je dost místa." "Everything is kept in one folder: the program, the models and your data. Choose a drive with enough space."
!insertmacro T T_Run "Spustit Golema" "Start Golem"
!insertmacro T T_Finish "Golem je nainstalovaný. Po zavření okna zůstává běžet, najdeš ho v ikonách u hodin.$\r$\n$\r$\nChybějící modely stáhneš v aplikaci: Nastavení, Lokální modely. Účet Claude nebo OpenAI připojíš v Nastavení, Cloud a poradce." "Golem is installed. It keeps running after you close its window; you will find it among the icons near the clock.$\r$\n$\r$\nDownload missing models in the app: Settings, Local models. Connect a Claude or OpenAI account in Settings, Cloud and advisor."
!insertmacro T T_Core "Golem (nutné)" "Golem (required)"
!insertmacro T D_Core "Aplikace a program llama.cpp, který spouští modely." "The app and llama.cpp, the program that runs the models."
!insertmacro T T_Models "Jazykové modely" "Language models"
!insertmacro T D_Models "Stačí jeden. Když jich vybereš víc, přepneš je v Nastavení." "One is enough. If you choose more, switch between them in Settings."
!insertmacro T T_Extras "Další schopnosti" "More abilities"
!insertmacro T D_Extras "Modely a programy pro paměť, obrázky, hlas a zvuk." "Models and programs for memory, images, voice and sound."
!insertmacro T T_Desk "Zástupce na ploše" "Desktop shortcut"
!insertmacro T D_Desk "Ikona Golema na ploše. V nabídce Start bude vždy." "A Golem icon on the desktop. There is always one in the Start menu."
!insertmacro T T_NoModel "Nevybral jsi žádný jazykový model. Golem pak odpoví, jen když v něm připojíš účet Claude nebo OpenAI, nebo model stáhneš později.$\r$\n$\r$\nPokračovat bez modelu?" "You haven't chosen a language model. Golem will answer only after you connect a Claude or OpenAI account in it, or download a model later.$\r$\n$\r$\nContinue without a model?"
!insertmacro T T_LowRam "Vybraný model je pro počítače s 32 GB RAM, tenhle má $Ram GB. Poběží velmi pomalu, nebo se nenačte.$\r$\n$\r$\nOpravdu ho chceš?" "The chosen model is meant for computers with 32 GB of RAM; this one has $Ram GB. It will be very slow or fail to load.$\r$\n$\r$\nDo you really want it?"
!insertmacro T T_NoGpu "Nenašel jsem ovladač grafické karty NVIDIA. Lokální modely poběží jen na procesoru, tedy pomalu, a obrázky ani hudba fungovat nebudou. Cloudové modely fungují vždy." "No NVIDIA graphics driver was found. Local models will run on the processor only, which is slow, and images and music won't work. Cloud models always work."
!insertmacro T T_Old "Golem potřebuje 64bitové Windows 10 nebo novější." "Golem needs 64-bit Windows 10 or later."
!insertmacro T T_ReadOnly "Do téhle složky nejde zapisovat. Vyber jinou, třeba $LOCALAPPDATA\Programs\Golem nebo složku na jiném disku." "This folder can't be written to. Choose another one, such as $LOCALAPPDATA\Programs\Golem or a folder on another drive."
!insertmacro T T_Closing "Zavírám běžícího Golema…" "Closing the running Golem…"
!insertmacro T T_Busy "Golem pořád běží. Ukonči ho (ikona u hodin, Ukončit Golema) a zkus to znovu." "Golem is still running. Quit it (the icon near the clock, Quit Golem) and try again."
!insertmacro T T_WebView "Instaluju WebView2 od Microsoftu, ve kterém běží okno aplikace…" "Installing Microsoft WebView2, which the app window needs…"
!insertmacro T T_WebViewBad "WebView2 se nepodařilo nainstalovat. Bez něj se okno Golema neotevře, stáhni ho z webu Microsoftu (WebView2 Runtime)." "WebView2 could not be installed. Golem's window won't open without it; get it from the Microsoft website (WebView2 Runtime)."
!insertmacro T T_Get "Stahování modelů" "Downloading models"
!insertmacro T T_GetSub "Soubory se ukládají do složky Golema a kontroluje se jejich otisk." "Files are saved in the Golem folder and their checksums are verified."
!insertmacro T T_Start "Připravuju stahování…" "Preparing the download…"
!insertmacro T T_Item "Stahuje se:" "Downloading:"
!insertmacro T T_Check "Kontroluje se:" "Verifying:"
!insertmacro T T_Unpack "Rozbaluje se:" "Unpacking:"
!insertmacro T T_Of "z" "of"
!insertmacro T T_Left "zbývá asi" "about"
!insertmacro T T_Min "min" "min left"
!insertmacro T T_Later "Dokončit později" "Finish later"
!insertmacro T T_Retry "Zkusit znovu" "Try again"
!insertmacro T T_Done "Hotovo, všechno je stažené." "Done, everything is downloaded."
!insertmacro T T_Bad "Stahování se zastavilo:" "The download stopped:"
!insertmacro T T_BadHint "Stažená část zůstává. Zkus to znovu, nebo to dokonči později v aplikaci." "The downloaded part is kept. Try again, or finish it later in the app."
!insertmacro T T_Hint "Počítač nech zapnutý. Když stahování přerušíš, příště se naváže tam, kde skončilo." "Keep the computer on. If you stop the download, it continues from the same place next time."
!insertmacro T T_UnModels "Stažené modely" "Downloaded models"
!insertmacro T D_UnModels "Složka model, obvykle desítky GB. Když ji necháš, příští instalace je použije." "The model folder, usually tens of GB. If you keep it, the next installation will use it."
!insertmacro T T_UnData "Chaty, paměť a nastavení" "Chats, memory and settings"
!insertmacro T D_UnData "Smaže natrvalo všechny chaty, paměť, vytvořené obrázky, zvuky i nastavení. Klíče k účtům zůstanou ve Správci přihlašovacích údajů Windows, odpojíš je v aplikaci." "Permanently deletes all chats, memory, created images, sounds and settings. Account keys stay in Windows Credential Manager; disconnect them in the app."

!include "${LISTS}"

; ---------------------------------------------------------------- instalace

Section "$(T_Core)" Sec_Core
  SectionIn RO
  AddSize ${LLAMA_KB}
  Call CloseGolem
  StrCpy $Fresh 1
  ${If} ${FileExists} "$INSTDIR\config\local.toml"
    StrCpy $Fresh 0
  ${EndIf}
  !insertmacro GolemFiles
  SetOutPath "$INSTDIR"
  ${If} $Fresh = 1
    ; jen ASCII, takže stejné v UTF-8
    FileOpen $0 "$INSTDIR\config\local.toml" w
    ${If} $LANGUAGE = ${LANG_ENGLISH}
      FileWrite $0 '[app]$\r$\nlanguage = "en"$\r$\n'
    ${Else}
      FileWrite $0 '[app]$\r$\nlanguage = "cs"$\r$\n'
    ${EndIf}
    FileClose $0
    nsExec::Exec '"$INSTDIR\golem.exe" models use $Model'
    Pop $0
  ${EndIf}

  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Golem.lnk" "$INSTDIR\golem-desktop.exe"
  WriteRegStr HKCU "Software\Golem" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Golem" "InstallerLanguage" "$LANGUAGE"
  WriteRegStr HKCU "${UNINST}" "DisplayName" "Golem"
  WriteRegStr HKCU "${UNINST}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST}" "Publisher" "MindForgeSynaptix"
  WriteRegStr HKCU "${UNINST}" "DisplayIcon" "$INSTDIR\golem-desktop.exe"
  WriteRegStr HKCU "${UNINST}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST}" "URLInfoAbout" "https://github.com/MindForgeSynaptix/Golem"
  WriteRegDWORD HKCU "${UNINST}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST}" "NoRepair" 1
  Call InstallWebView
SectionEnd

SectionGroup /e "$(T_Models)" Grp_Models
  !insertmacro GolemModels
SectionGroupEnd
SectionGroup /e "$(T_Extras)" Grp_Extras
  !insertmacro GolemExtras
SectionGroupEnd

Section "$(T_Desk)" Sec_Desk
  CreateShortcut "$DESKTOP\Golem.lnk" "$INSTDIR\golem-desktop.exe"
SectionEnd

; tichá instalace nemá stránku se stahováním
Section "-download"
  ${If} ${Silent}
  ${AndIf} $Groups != ""
    nsExec::Exec '"$INSTDIR\golem.exe" models install $Groups'
    Pop $0
    ${If} $0 != 0
      SetErrorLevel 3
    ${EndIf}
  ${EndIf}
  ${If} $Update = 1
    ; nová verze může chtít novější llama.cpp (0,4 GB); stáhne se, jen když chybí a místní modely se používají.
    ; Okno s průběhem je vidět schválně: Golem je zavřený a stahování může trvat minuty.
    ${If} ${FileExists} "$INSTDIR\model\bin\llamacpp\*.*"
      ExecWait '"$INSTDIR\golem.exe" models install llama' $0
    ${EndIf}
    SetOutPath "$INSTDIR"
    Exec '"$INSTDIR\golem-desktop.exe"'
  ${EndIf}
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${Sec_Core} "$(D_Core)"
  !insertmacro MUI_DESCRIPTION_TEXT ${Grp_Models} "$(D_Models)"
  !insertmacro MUI_DESCRIPTION_TEXT ${Grp_Extras} "$(D_Extras)"
  !insertmacro MUI_DESCRIPTION_TEXT ${Sec_Desk} "$(D_Desk)"
  !macro Describe VAR ID MODEL
    !insertmacro MUI_DESCRIPTION_TEXT ${Sec_${VAR}} "$(D_${VAR})"
  !macroend
  !insertmacro GolemGroups Describe
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; Vybrané skupiny do $Groups a hlavní model do $Model (doporučený, jinak první vybraný).
!macro Collect VAR ID MODEL
  ${If} ${SectionIsSelected} ${Sec_${VAR}}
    StrCpy $Groups "$Groups ${ID}"
    !if ${MODEL} = 1
      ${If} $Model == ""
      ${OrIf} $Best == "${ID}"
        StrCpy $Model "${ID}"
      ${EndIf}
    !endif
  ${EndIf}
!macroend

Function CollectGroups
  StrCpy $Groups ""
  StrCpy $Model ""
  !insertmacro GolemGroups Collect
FunctionEnd

!macro SelectNamed VAR ID MODEL
  !insertmacro UnselectSection ${Sec_${VAR}}
  ${WordFindWhole} "$1" "${ID}" $2
  ${If} $2 = 1
    !insertmacro SelectSection ${Sec_${VAR}}
  ${EndIf}
!macroend

; $R = 1, když je slovo NEEDLE v seznamu HAY odděleném mezerami
!macro _WordFindWhole HAY NEEDLE R
  Push $8
  Push $9
  StrCpy ${R} 0
  StrLen $9 " ${NEEDLE} "
  StrCpy $8 " ${HAY} "
  ${DoWhile} $8 != ""
    StrCpy $7 $8 $9
    ${If} $7 == " ${NEEDLE} "
      StrCpy ${R} 1
      ${ExitDo}
    ${EndIf}
    StrCpy $8 $8 "" 1
  ${Loop}
  Pop $9
  Pop $8
!macroend
!define WordFindWhole "!insertmacro _WordFindWhole"

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_ICONSTOP "$(T_Old)" /SD IDOK
    Abort
  ${EndIf}
  ${GetParameters} $0
  ${GetOptions} $0 "/LANG=" $1
  ${If} $1 == "cs"
    StrCpy $LANGUAGE ${LANG_CZECH}
  ${ElseIf} $1 == "en"
    StrCpy $LANGUAGE ${LANG_ENGLISH}
  ${Else}
    !insertmacro MUI_LANGDLL_DISPLAY
  ${EndIf}

  ; skutečně osazená paměť v kB (Windows část zabírá, 32GB počítač by hlásil 31)
  System::Call 'kernel32::GetPhysicallyInstalledSystemMemory(*l.r0) i.r1'
  ${If} $1 = 0
    StrCpy $0 16777216
  ${EndIf}
  System::Int64Op $0 / 1048576
  Pop $Ram
  ; s 32 GB píše Q4 dvakrát pomaleji než Q2 (eval/reports/F8-nova-llamacpp.md)
  ${If} $Ram >= 46
    StrCpy $Best "qwen4-q4"
    !insertmacro SelectSection ${Sec_qwen4_q4}
  ${Else}
    StrCpy $Best "qwen4-q2"
    !insertmacro SelectSection ${Sec_qwen4_q2}
  ${EndIf}

  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/GROUPS=" $1
  ${IfNot} ${Errors}
    !insertmacro GolemGroups SelectNamed
  ${EndIf}
  StrCpy $Update 0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  ${IfNot} ${Errors}
    StrCpy $Update 1
    !insertmacro UnselectSection ${Sec_Desk}
  ${EndIf}
  ${If} ${Silent}
    Call CollectGroups
    ${If} $Model == ""
      StrCpy $Model $Best
    ${EndIf}
    Call OwnFolder
  ${EndIf}
FunctionEnd

Function CheckModels
  Call CollectGroups
  ${If} $Model == ""
    MessageBox MB_YESNO|MB_ICONQUESTION "$(T_NoModel)" IDYES +2
    Abort
    StrCpy $Model $Best
  ${EndIf}
  ${If} $Ram < 30
    ${If} ${SectionIsSelected} ${Sec_qwen4_q4}
    ${OrIf} ${SectionIsSelected} ${Sec_nemotron}
      MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "$(T_LowRam)" IDYES +2
      Abort
    ${EndIf}
  ${EndIf}
  ${DisableX64FSRedirection}
  ${IfNot} ${FileExists} "$WINDIR\System32\nvcuda.dll"
    MessageBox MB_ICONINFORMATION "$(T_NoGpu)"
  ${EndIf}
  ${EnableX64FSRedirection}
FunctionEnd

; Do složky s cizími soubory se neinstaluje, založí se v ní vlastní.
Function OwnFolder
  ${IfNot} ${FileExists} "$INSTDIR\golem-desktop.exe"
  ${AndIfNot} ${FileExists} "$INSTDIR\model\*.*"
    ${DirState} "$INSTDIR" $0
    ${If} $0 = 1
      StrCpy $INSTDIR "$INSTDIR\Golem"
    ${EndIf}
  ${EndIf}
FunctionEnd

Function CheckFolder
  Call OwnFolder
  ClearErrors
  CreateDirectory "$INSTDIR"
  FileOpen $0 "$INSTDIR\zapis.tmp" w
  ${If} ${Errors}
    MessageBox MB_ICONEXCLAMATION "$(T_ReadOnly)"
    Abort
  ${EndIf}
  FileClose $0
  Delete "$INSTDIR\zapis.tmp"
FunctionEnd

; Běžící Golem drží své soubory: požádat ho o konec a počkat.
!macro CloseGolem UN
Function ${UN}CloseGolem
  ${IfNot} ${FileExists} "$INSTDIR\golem.exe"
    Return
  ${EndIf}
  DetailPrint "$(T_Closing)"
  again:
  ExecWait '"$INSTDIR\golem-desktop.exe" --quit'
  StrCpy $1 0
  ${Do}
    ClearErrors
    FileOpen $0 "$INSTDIR\golem-desktop.exe" a
    ${IfNot} ${Errors}
      FileClose $0
      FileOpen $0 "$INSTDIR\golem-daemon.exe" a
      ${IfNot} ${Errors}
        FileClose $0
        Return
      ${EndIf}
    ${EndIf}
    ${If} $1 = 8
      ; okno neběží, ale démon ano
      nsExec::Exec '"$INSTDIR\golem.exe" stop'
      Pop $0
    ${EndIf}
    IntOp $1 $1 + 1
    Sleep 500
  ${LoopUntil} $1 > 60
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(T_Busy)" /SD IDCANCEL IDRETRY again
  Abort
FunctionEnd
!macroend
!insertmacro CloseGolem ""
!insertmacro CloseGolem "un."

Function InstallWebView
  SetRegView 32
  ReadRegStr $0 HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\${WEBVIEW}" "pv"
  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\Microsoft\EdgeUpdate\Clients\${WEBVIEW}" "pv"
  ${EndIf}
  ${If} $0 != ""
  ${AndIf} $0 != "0.0.0.0"
    Return
  ${EndIf}
  DetailPrint "$(T_WebView)"
  InitPluginsDir
  nsExec::Exec '"$SYSDIR\curl.exe" -fsSL -o "$PLUGINSDIR\webview2.exe" "https://go.microsoft.com/fwlink/p/?LinkId=2124703"'
  Pop $0
  ${If} $0 == 0
    ExecWait '"$PLUGINSDIR\webview2.exe" /silent /install' $0
  ${EndIf}
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "$(T_WebViewBad)" /SD IDOK
  ${EndIf}
FunctionEnd

; ---------------------------------------------------------------- stahování

; Spustí `golem models install` bez okna; průběh čte časovač z INI.
Function StartDownload
  InitPluginsDir
  StrCpy $Ini "$PLUGINSDIR\progress.ini"
  Delete "$Ini"
  Delete "$Ini.cancel"
  StrCpy $State "running"
  StrCpy $Process 0
  System::Call '*(i 68, i 0, i 0, i 0, i 0, i 0, i 0, i 0, i 0, i 0, i 0, i 0, i 0, i 0, i 0, i 0, i 0) p.r1'
  System::Call '*(p 0, p 0, i 0, i 0) p.r2'
  System::Call `kernel32::CreateProcessW(p 0, w '"$INSTDIR\golem.exe" models install $Groups --progress "$Ini"', p 0, p 0, i 0, i 0x08000000, p 0, w "$INSTDIR", p r1, p r2) i.r0`
  ${If} $0 <> 0
    System::Call '*$2(p.r3, p.r4)'
    StrCpy $Process $3
    System::Call 'kernel32::CloseHandle(p r4)'
  ${EndIf}
  System::Free $1
  System::Free $2
FunctionEnd

; Zavření okna uprostřed stahování: říct mu, ať skončí (část zůstane na disku).
Function StopDownload
  ${If} $Process <> 0
    FileOpen $0 "$Ini.cancel" w
    FileClose $0
    System::Call 'kernel32::WaitForSingleObject(p $Process, i 15000)'
    System::Call 'kernel32::CloseHandle(p $Process)'
    StrCpy $Process 0
  ${EndIf}
FunctionEnd

Function DownloadPage
  ${If} $Groups == ""
    Abort
  ${EndIf}
  !insertmacro MUI_HEADER_TEXT "$(T_Get)" "$(T_GetSub)"
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateLabel} 0 10u 100% 20u "$(T_Start)"
  Pop $LabelItem
  ${NSD_CreateProgressBar} 0 34u 100% 12u ""
  Pop $Bar
  SendMessage $Bar ${PBM_SETRANGE32} 0 1000
  ${NSD_CreateLabel} 0 51u 100% 36u ""
  Pop $LabelSpeed
  ${NSD_CreateButton} 0 92u 90u 15u "$(T_Later)"
  Pop $Later
  ${NSD_OnClick} $Later OnLater
  ${NSD_CreateButton} 96u 92u 70u 15u "$(T_Retry)"
  Pop $Retry
  ${NSD_OnClick} $Retry OnRetry
  ShowWindow $Retry ${SW_HIDE}
  ${NSD_CreateLabel} 0 116u 100% 22u "$(T_Hint)"
  Pop $0
  Call StartDownload
  GetDlgItem $0 $HWNDPARENT 1
  EnableWindow $0 0
  GetDlgItem $0 $HWNDPARENT 3
  EnableWindow $0 0
  ${NSD_CreateTimer} OnTick 500
  nsDialogs::Show
  ${NSD_KillTimer} OnTick
FunctionEnd

Function OnTick
  ReadINIStr $0 "$Ini" "p" "state"
  ${If} $0 != ""
    StrCpy $State $0
  ${EndIf}
  ReadINIStr $Text "$Ini" "p" "error"
  ; program skončil, aniž by to zapsal
  ${If} $State == "running"
    StrCpy $1 0
    ${If} $Process <> 0
      System::Call 'kernel32::GetExitCodeProcess(p $Process, *i.r1)'
    ${EndIf}
    ${If} $1 <> 259
      StrCpy $State "error"
      StrCpy $Text "golem.exe ($1)"
    ${EndIf}
  ${EndIf}
  ReadINIStr $0 "$Ini" "p" "permille"
  ${If} $0 != ""
    SendMessage $Bar ${PBM_SETPOS} $0 0
  ${EndIf}
  ${If} $State == "done"
    ${NSD_KillTimer} OnTick
    SendMessage $Bar ${PBM_SETPOS} 1000 0
    ${NSD_SetText} $LabelItem "$(T_Done)"
    ${NSD_SetText} $LabelSpeed ""
    Call Finished
    SendMessage $HWNDPARENT 0x408 1 0
    Return
  ${EndIf}
  ${If} $State != "running"
    ${NSD_KillTimer} OnTick
    ${NSD_SetText} $LabelItem "$(T_Bad) $Text"
    ${NSD_SetText} $LabelSpeed "$(T_BadHint)"
    Call Finished
    ShowWindow $Retry ${SW_SHOW}
    Return
  ${EndIf}
  ReadINIStr $0 "$Ini" "p" "file"
  ${If} $0 == ""
    Return
  ${EndIf}
  ReadINIStr $1 "$Ini" "p" "step"
  ${If} $1 == "verify"
    StrCpy $1 "$(T_Check)"
  ${ElseIf} $1 == "unpack"
    StrCpy $1 "$(T_Unpack)"
  ${Else}
    StrCpy $1 "$(T_Item)"
  ${EndIf}
  ${NSD_SetText} $LabelItem "$1 $0"
  ReadINIStr $0 "$Ini" "p" "done"
  ReadINIStr $1 "$Ini" "p" "total"
  ReadINIStr $2 "$Ini" "p" "mbs"
  ReadINIStr $3 "$Ini" "p" "minutes"
  StrCpy $4 "$0 $(T_Of) $1"
  ${If} $2 > 0
    StrCpy $4 "$4, $2 MB/s, $(T_Left) $3 $(T_Min)"
  ${EndIf}
  ${NSD_SetText} $LabelSpeed "$4"
FunctionEnd

; Stahování neběží: povolit Další.
Function Finished
  ${If} $Process <> 0
    System::Call 'kernel32::CloseHandle(p $Process)'
    StrCpy $Process 0
  ${EndIf}
  ShowWindow $Later ${SW_HIDE}
  GetDlgItem $0 $HWNDPARENT 1
  EnableWindow $0 1
FunctionEnd

Function OnLater
  Pop $0
  ${NSD_KillTimer} OnTick
  Call StopDownload
  Call Finished
  SendMessage $HWNDPARENT 0x408 1 0
FunctionEnd

Function OnRetry
  Pop $0
  ShowWindow $Retry ${SW_HIDE}
  ShowWindow $Later ${SW_SHOW}
  ${NSD_SetText} $LabelItem "$(T_Start)"
  ${NSD_SetText} $LabelSpeed ""
  GetDlgItem $0 $HWNDPARENT 1
  EnableWindow $0 0
  Call StartDownload
  ${NSD_CreateTimer} OnTick 500
FunctionEnd

Function DownloadLeave
  Call StopDownload
FunctionEnd

; ---------------------------------------------------------------- odinstalace

Section "un.$(T_Core)" UnSec_Core
  SectionIn RO
  Call un.CloseGolem
  !insertmacro GolemRemove
  ; stažené programy modulů nejsou uživatelova data, jejich výsledky leží jinde
  RMDir /r "$INSTDIR\data\modules"
  Delete "$SMPROGRAMS\Golem.lnk"
  Delete "$DESKTOP\Golem.lnk"
  DeleteRegKey HKCU "${UNINST}"
  DeleteRegKey HKCU "Software\Golem"
SectionEnd

Section /o "un.$(T_UnModels)" UnSec_Models
  RMDir /r "$INSTDIR\model"
SectionEnd

Section /o "un.$(T_UnData)" UnSec_Data
  RMDir /r "$INSTDIR\data"
  Delete "$INSTDIR\config\local.toml"
  Delete "$INSTDIR\config\mcp.local.json"
  RMDir "$INSTDIR\config"
SectionEnd

Section "un.-end"
  Delete "$INSTDIR\uninstall.exe"
  SetOutPath "$TEMP"
  RMDir "$INSTDIR"
SectionEnd

Function un.onInit
  !insertmacro MUI_UNGETLANGUAGE
  ; odinstalátor zkopírovaný jinam nesmí mazat cizí složky model a data
  ${IfNot} ${FileExists} "$INSTDIR\golem-desktop.exe"
  ${AndIfNot} ${FileExists} "$INSTDIR\golem.exe"
    Abort
  ${EndIf}
FunctionEnd

!insertmacro MUI_UNFUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${UnSec_Core} "$(D_Core)"
  !insertmacro MUI_DESCRIPTION_TEXT ${UnSec_Models} "$(D_UnModels)"
  !insertmacro MUI_DESCRIPTION_TEXT ${UnSec_Data} "$(D_UnData)"
!insertmacro MUI_UNFUNCTION_DESCRIPTION_END
