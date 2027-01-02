; Markdown ファイルの「プログラムから開く」に Lectern を加える。
; 既定のアプリは変えない（tauri.conf.json の fileAssociations は、拡張子の既定値を書き換えるため使わない）
!define MARKDOWN_PROGID "Lectern.Markdown"

!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr SHCTX "Software\Classes\${MARKDOWN_PROGID}" "" "Markdown"
  WriteRegStr SHCTX "Software\Classes\${MARKDOWN_PROGID}" "FriendlyTypeName" "Markdown"
  WriteRegStr SHCTX "Software\Classes\${MARKDOWN_PROGID}\DefaultIcon" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0"
  WriteRegStr SHCTX "Software\Classes\${MARKDOWN_PROGID}\shell\open\command" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
  WriteRegStr SHCTX "Software\Classes\.md\OpenWithProgids" "${MARKDOWN_PROGID}" ""
  WriteRegStr SHCTX "Software\Classes\.markdown\OpenWithProgids" "${MARKDOWN_PROGID}" ""
  ; SHCNE_ASSOCCHANGED: エクスプローラーに変更を知らせる
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; 更新のための入れ替えでは残す
  ${If} $UpdateMode <> 1
    DeleteRegKey SHCTX "Software\Classes\${MARKDOWN_PROGID}"
    DeleteRegValue SHCTX "Software\Classes\.md\OpenWithProgids" "${MARKDOWN_PROGID}"
    DeleteRegValue SHCTX "Software\Classes\.markdown\OpenWithProgids" "${MARKDOWN_PROGID}"
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
  ${EndIf}
!macroend
