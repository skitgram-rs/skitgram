package app.skitgram.demo;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** Receives only explicit, app-issued notification PendingIntents. */
public final class NoticeActionReceiver extends BroadcastReceiver {
    @Override public void onReceive(Context context, Intent intent) {
        try {
            NativeNotices.action(context, intent);
        } catch (RuntimeException ignored) {
            // Reject invalid parcels or an unavailable notification service.
        }
    }
}

