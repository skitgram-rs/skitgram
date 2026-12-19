# Local Windows notifications (portable build)

On Windows 10/11, use **Settings → Notifications and sounds**. Enable system
notifications and choose **Connect in Windows**. Connecting creates one shortcut
in the current user's Start menu Programs folder, pointing to the portable EXE
you chose. It does not create a Startup entry, change the Registry, register
a service, or use the application's temporary runtime directory as its identity.
The normal app launch, including the first launch, creates no shortcut.

Alternatively, run one of these commands **on the portable EXE** (substitute
your filename). The separate in-app notification switch and Windows notification
preferences still apply.

    Start-Process -FilePath '.\SkitGram-Portable.exe' -ArgumentList '--register-windows-notifications' -Wait
    Start-Process -FilePath '.\SkitGram-Portable.exe' -ArgumentList '--unregister-windows-notifications' -Wait

The unregistration command clears this edition's own notification history
(where Windows allows it) and removes only its verified shortcut, not arbitrary
links. If the portable EXE is moved or renamed after registration, disconnect
and reconnect from the desired copy. If another shortcut conflicts, the app
will not replace it; remove the previous SkitGram shortcut yourself or use the
unregistration command if it belongs to this edition. The Windows notification
settings can still block delivery; Windows may take a moment to index a newly
added shortcut.

The application must be running and connected to Telegram. Windows notifications
contain generic text only: no message body, sender, chat title, or Telegram IDs.
Muted chats are handled by the shared Telegram notification policy and silent
messages use Windows' silent audio option. The toast cannot open or navigate
SkitGram and does not add background or killed-app push. There is no custom
protocol, installed activation server, or Windows App SDK runtime.

Implementation references:
[Microsoft's unpackaged Win32 shortcut/AUMID documentation](https://learn.microsoft.com/en-us/windows/win32/shell/enable-desktop-toast-with-appusermodelid),
[toast notifier API](https://learn.microsoft.com/en-us/uwp/api/windows.ui.notifications.toastnotificationmanager.createtoastnotifier),
and [Windows local versus push notification guidance](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/modernize-packaged-apps).