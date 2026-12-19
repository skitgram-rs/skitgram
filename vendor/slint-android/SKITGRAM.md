Based on i-slint-backend-android-activity 1.15.1 from crates.io. Upstream license files are in LICENSES.
The local Cargo patch changes java/SlintAndroidJavaHelper.java and preserves multi-tap counting for focused editors in androidwindowadapter.rs.
lib.rs and javahelper.rs use the active display rate for animation scheduling.
Keep selection-only updates on the current InputConnection, handle repeated IME DEL events in its editable, and retry a failed soft keyboard request once after focus. Check these changes before upgrading Slint.
lib.rs votes for a supported mode during motion only. The Activity bridge picks 120 Hz where possible (or the next supported nearby rate), avoids Power Save, and releases the surface vote after 500 ms idle. Android may decline the seamless vote; Choreographer still follows the actual display.
