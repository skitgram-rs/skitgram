# SkitGram localization glossary (draft, not shipped)

Working vocabulary for human-style review, not a locale catalog. Terms can vary with grammar, screen width, and whether the string is a heading or an action. Compare with the terminology actually shown in Telegram for each language before locking it.

| Context | uk | be | de | es | en (source) | fr | pl |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Saved Messages (the personal chat) | Збережені повідомлення | Захаваныя паведамленні | Gespeicherte Nachrichten | Mensajes guardados | Saved Messages | Messages enregistrés | Zapisane wiadomości |
| Chat Folders | Папки чатів | Папкі чатаў | Chatordner | Carpetas de chats | Chat Folders | Dossiers de discussions | Foldery czatów |
| Unread count (noun plus count) | Кількість непрочитаних повідомлень | Колькасць непрачытаных паведамленняў | Anzahl ungelesener Nachrichten | Número de mensajes no leídos | Unread count | Nombre de messages non lus | Liczba nieprzeczytanych wiadomości |
| Active sessions | Активні сеанси | Актыўныя сеансы | Aktive Sitzungen | Sesiones activas | Active sessions | Sessions actives | Aktywne sesje |
| Close (dismiss a pane) | Закрити | Закрыць | Schließen | Cerrar | Close | Fermer | Zamknij |
| Apply (keep an editing form's changes) | Застосувати | Ужыць | Anwenden | Aplicar | Apply | Appliquer | Zastosuj |
| Try Again (retry a failure) | Спробувати ще раз | Паспрабаваць яшчэ раз | Erneut versuchen | Reintentar | Try Again | Réessayer | Spróbuj ponownie |
| Refresh (request fresh data) | Оновити | Абнавіць | Aktualisieren | Actualizar | Refresh | Actualiser | Odśwież |

Keep draft translations under docs/localization-drafts/ (or a staging-only folder outside i18n/). Do not put an incomplete locale in i18n/ or the release selector. Each locale needs an independent native-language pass, verified placeholders and plural forms, and review while mounted at 320 px on Android/Windows. Chat content, user-supplied names, device/app metadata and server messages are not candidates for static translation. The Russian seed stays available during the rollout.
