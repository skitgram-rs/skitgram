package app.skitgram.demo;

import android.Manifest;
import android.app.KeyguardManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.RemoteInput;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.LocaleList;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.Settings;
import android.service.notification.StatusBarNotification;
import java.util.ArrayList;
import java.util.LinkedHashMap;

/** Local shade only for a running TDLib session; no service, FCM or restart. */
final class NativeNotices {
    static final int PERMISSION_REQUEST = 614; // microphone permission is 613
    private static final String REGULAR_CHANNEL = "skitgram.messages.v1";
    private static final String QUIET_CHANNEL = "skitgram.messages.quiet.v1";
    private static final String TAG = "skitgram.chat";
    private static final String PREFS = "skitgram_notice_permission";
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static volatile Context application;
    private static final String DEFAULT_NOTICE_LOCALE = "ru";
    private static volatile String appLocaleTag = DEFAULT_NOTICE_LOCALE;

    private static final String ACTION = "app.skitgram.action.LOCAL_NOTICE";
    private static final String SCHEME = "skitgram-notice";
    private static final String REPLY_KEY = "skitgram-inline-reply";
    private static final NoticeTickets tickets = new NoticeTickets();
    private static final int LIMIT = 32;
    private static final long ERROR_LIFE_MS = 10000L;
    private static final LinkedHashMap<Integer, Card> cards = new LinkedHashMap<>();
    private static final LinkedHashMap<Integer, Card> byLeaf = new LinkedHashMap<>();
    private static volatile long requestedPreview;
    // The applied generation, card teardown and commits are owned by MAIN.
    private static long previewState;
    private static long notificationOwner;
    private static int highestLeaf;

    private static final class Row {
        final int id;
        final long until;
        final boolean canReply;
        final boolean canRead;
        boolean rich;
        boolean retired;
        String title;
        String[] lines;
        Row(int id, long until, boolean canReply, boolean canRead, boolean rich, String title, String[] lines) {
            this.id = id; this.until = until; this.canReply = canReply; this.canRead = canRead;
            this.rich = rich; this.title = title; this.lines = lines;
        }
        void redact() {
            retired = true; rich = false; title = ""; lines = new String[0];
        }
    }

    private static final class Card {
        final int id;
        final long epoch;
        final boolean silent;
        final LinkedHashMap<Integer, Row> rows = new LinkedHashMap<>();
        Row anchor;
        int pending;
        int ticketLeaf;
        PendingIntent reply;
        PendingIntent read;
        int statusLeaf;
        String status;
        long statusUntil;
        long expiryAt;
        Runnable expiry;
        boolean posted;
        boolean renderQueued;
        Card(int id, long epoch, boolean silent) {
            this.id = id; this.epoch = epoch; this.silent = silent;
        }
        void revokeActions() {
            if (ticketLeaf != 0) tickets.revoke(ticketLeaf);
            PendingIntent previousReply = reply, previousRead = read;
            ticketLeaf = 0; reply = null; read = null;
            if (previousReply != null) {
                try { previousReply.cancel(); } catch (RuntimeException ignored) {}
            }
            if (previousRead != null) {
                try { previousRead.cancel(); } catch (RuntimeException ignored) {}
            }
        }
        void clearStatus() {
            status = null; statusLeaf = 0; statusUntil = 0;
        }
    }

    static void setPreviews(long state) {
        synchronized (NativeNotices.class) {
            if (state <= requestedPreview) return;
            requestedPreview = state;
        }
        MAIN.post(() -> {
            Context context = application;
            if (context == null) return;
            try {
                reconcilePreviews(context.getSystemService(NotificationManager.class));
            } catch (RuntimeException ignored) {
                // App/channel permissions may be revoked while the shade updates.
            }
        });
    }

    private static void reconcilePreviews(NotificationManager manager) {
        long current = requestedPreview;
        if (current == previewState) return;
        previewState = current;
        // MAIN owns applied transitions, even rapid off -> on before its turn.
        for (Card card : new ArrayList<>(cards.values())) {
            if (card.epoch != current) discard(manager, card);
        }
    }

    static void init(Context context) {
        application = context.getApplicationContext();
    }

    static void setAppLocale(String tag) {
        // Rust gates app languages. Notification resources currently ship
        // Russian plus the default English set; unexpected tags stay Russian.
        appLocaleTag = "en".equals(tag) ? tag : DEFAULT_NOTICE_LOCALE;
    }

    private static Context noticeCopyContext(Context context) {
        // Read one tag per render. Only copy lookups use this context; system
        // services, PendingIntents and notification channels use the original.
        String tag = appLocaleTag;
        Configuration copy = new Configuration(context.getResources().getConfiguration());
        copy.setLocales(LocaleList.forLanguageTags(tag));
        return context.createConfigurationContext(copy);
    }

    private static String text(Context context, String key, String fallback) {
        int resource = context.getResources().getIdentifier(key, "string", context.getPackageName());
        return resource == 0 ? fallback : context.getString(resource);
    }

    static String appText(Context context, String key) {
        String fallback = "SkitGram";
        try {
            return text(noticeCopyContext(context), key, fallback);
        } catch (RuntimeException unavailable) {
            // Missing copy must not stop the caller's original operation.
            return fallback;
        }
    }

    private static void channels(Context context, NotificationManager manager) {
        if (manager.getNotificationChannel(REGULAR_CHANNEL) == null) {
            NotificationChannel regular = new NotificationChannel(REGULAR_CHANNEL,
                    text(context, "notice_channel_messages", "Messages"), NotificationManager.IMPORTANCE_DEFAULT);
            manager.createNotificationChannel(regular);
        }
        if (manager.getNotificationChannel(QUIET_CHANNEL) == null) {
            NotificationChannel quiet = new NotificationChannel(QUIET_CHANNEL,
                    text(context, "notice_channel_quiet", "Silent messages"), NotificationManager.IMPORTANCE_LOW);
            quiet.setSound(null, null);
            quiet.enableVibration(false);
            manager.createNotificationChannel(quiet);
        }
    }

    private static boolean permissionGranted(Context context) {
        return Build.VERSION.SDK_INT < 33 || context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                == PackageManager.PERMISSION_GRANTED;
    }

    static int permissionStatus() {
        Context context = application;
        if (context == null) return 0;
        if (!permissionGranted(context)) {
            return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                    .getBoolean("answered", false) ? 2 : 0;
        }
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        if (manager == null || !manager.areNotificationsEnabled()) return 2;
        NotificationChannel normal = manager.getNotificationChannel(REGULAR_CHANNEL);
        NotificationChannel quiet = manager.getNotificationChannel(QUIET_CHANNEL);
        boolean normalBlocked = normal != null && normal.getImportance() == NotificationManager.IMPORTANCE_NONE;
        boolean quietBlocked = quiet != null && quiet.getImportance() == NotificationManager.IMPORTANCE_NONE;
        return normalBlocked && quietBlocked ? 2 : 1;
    }

    static void requestPermission(SkitActivity activity) {
        if (activity.isFinishing() || activity.isDestroyed() || !activity.isNoticeResumed()) return;
        try {
            NotificationManager manager = activity.getSystemService(NotificationManager.class);
            if (manager != null) channels(activity, manager);
            if (Build.VERSION.SDK_INT >= 33 && !permissionGranted(activity)) {
                if (activity.noticePermissionPending) return;
                activity.noticePermissionPending = true;
                try {
                    activity.requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS}, PERMISSION_REQUEST);
                    return;
                } catch (RuntimeException failure) {
                    activity.noticePermissionPending = false;
                }
            }
        } catch (RuntimeException ignored) {
            // OEM/binder unavailability should not affect the rest of the app.
        }
        activity.reportNoticePermission();
    }

    static void rememberPermissionResult(Context context, int[] grants) {
        // Dismissing the dialog without an answer is not a permanent denial.
        if (grants.length != 0) {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean("answered", true).apply();
        }
    }

    static void openSettings(SkitActivity activity) {
        if (activity.isFinishing() || activity.isDestroyed() || !activity.isNoticeResumed()) return;
        try {
            NotificationManager manager = activity.getSystemService(NotificationManager.class);
            if (manager != null) channels(activity, manager);
            activity.startActivity(new Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                    .putExtra(Settings.EXTRA_APP_PACKAGE, activity.getPackageName()));
        } catch (RuntimeException ignored) {
            // Some OEMs do not expose this activity.
        }
    }

    static void enqueue(long owner, int operation, int id, int cardId, long epoch,
                        boolean silent, boolean canReply, boolean canRead, boolean showPreview,
                        int attachment, String title, String author, String body) {
        // Only opaque process-local owner/card/leaf values enter Java.
        MAIN.post(() -> {
            Context context = application;
            if (context == null || owner <= 0 || owner < notificationOwner) return;
            try {
                NotificationManager manager = context.getSystemService(NotificationManager.class);
                reconcilePreviews(manager);
                if (operation == 2) {
                    notificationOwner = owner;
                    discardAll(manager);
                } else if (owner == notificationOwner && manager != null) {
                    if (operation == 0) {
                        if (id > 0 && cardId > 0 && epoch == previewState) {
                            publish(context, manager, id, cardId, epoch, silent, canReply, canRead,
                                    showPreview && (epoch & 1) != 0, attachment, title, author, body);
                        }
                    } else if (operation == 3 || operation == 4) {
                        finishWithError(context, manager, id, operation == 4);
                    }
                }
            } catch (RuntimeException ignored) {
                // App/channel permissions may be revoked between checking and posting.
            }
        });
    }

    static void removeBatch(long owner, boolean privacy, int[] ids) {
        MAIN.post(() -> {
            Context context = application;
            if (context == null || owner != notificationOwner) return;
            try {
                NotificationManager manager = context.getSystemService(NotificationManager.class);
                reconcilePreviews(manager);
                if (ids == null || ids.length > LIMIT) {
                    discardAll(manager);
                    return;
                }
                ArrayList<Card> dirty = new ArrayList<>();
                for (int id : ids) {
                    if (id <= 0) { discardAll(manager); return; }
                    Card card = privacy ? cards.get(id) : byLeaf.get(id);
                    if (card == null) continue;
                    if (privacy) {
                        discard(manager, card);
                    } else {
                        removeLeaf(card, id);
                        if (!dirty.contains(card)) dirty.add(card);
                    }
                }
                // No MAIN paint or new tickets until every removal is applied.
                for (Card card : dirty) queueRender(context, manager, card);
            } catch (RuntimeException ignored) {
                // Do not republish stale content if Android rejects the mutation.
            }
        });
    }

    private static void discard(NotificationManager manager, Card card) {
        if (cards.get(card.id) != card) return;
        cards.remove(card.id);
        cancelExpiry(card);
        for (Row row : card.rows.values()) {
            tickets.revoke(row.id);
            byLeaf.remove(row.id);
        }
        card.rows.clear();
        card.revokeActions();
        card.clearStatus();
        if (manager != null && card.posted) {
            try { manager.cancel(TAG, card.id); } catch (RuntimeException ignored) {}
        }
    }

    private static void discardAll(NotificationManager manager) {
        for (Card card : new ArrayList<>(cards.values())) discard(manager, card);
        tickets.clear();
        if (manager != null) {
            for (StatusBarNotification notification : manager.getActiveNotifications()) {
                if (TAG.equals(notification.getTag())) manager.cancel(TAG, notification.getId());
            }
        }
    }

    private static void removeLeaf(Card card, int id) {
        if (card.rows.remove(id) == null) return;
        byLeaf.remove(id);
        tickets.revoke(id);
        if (card.ticketLeaf == id) card.revokeActions();
        if (card.pending == id) card.pending = 0;
        if (card.statusLeaf == id && (card.anchor == null || card.anchor.id <= id)) card.clearStatus();
        if (card.anchor != null && card.anchor.id == id) card.anchor = null;
    }

    private static boolean stillPosted(NotificationManager manager, Card card) {
        if (!card.posted) return true;
        try {
            for (StatusBarNotification n : manager.getActiveNotifications()) {
                if (TAG.equals(n.getTag()) && n.getId() == card.id) return true;
            }
        } catch (RuntimeException ignored) {
            // Unknown platform state must never resurrect content or authorize an action.
        }
        return false;
    }

    private static String orEmpty(String value) { return value == null ? "" : value; }

    private static String attachment(Context context, int kind) {
        switch (kind) {
            case 2: return text(context, "notice_photo", "Photo");
            case 3: return text(context, "notice_video", "Video");
            case 4: return text(context, "notice_voice", "Voice message");
            case 5: return text(context, "notice_video_note", "Video message");
            case 6: return text(context, "notice_sticker", "Sticker");
            case 7: return text(context, "notice_gif", "GIF");
            case 8: return text(context, "notice_file", "File");
            case 9: return text(context, "notice_audio", "Audio");
            case 10: return text(context, "notice_poll", "Poll");
            case 11: return text(context, "notice_location", "Location");
            case 12: return text(context, "notice_contact", "Contact");
            case 1: return text(context, "notice_attachment", "Attachment");
            default: return text(context, "notice_new_message", "New message");
        }
    }

    private static Notification.Builder base(Context context, String channelId, Context copy) {
        Intent launch = new Intent(Intent.ACTION_MAIN)
                .setClass(context, SkitActivity.class)
                .addCategory(Intent.CATEGORY_LAUNCHER)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        // No ID, account, chat or external data: a tap only opens our app.
        PendingIntent open = PendingIntent.getActivity(context, 0, launch, PendingIntent.FLAG_IMMUTABLE);
        int icon = context.getResources().getIdentifier("ic_notice", "drawable", context.getPackageName());
        if (icon == 0) icon = android.R.drawable.stat_notify_chat;
        return new Notification.Builder(context, channelId)
                .setSmallIcon(icon)
                .setContentTitle("SkitGram")
                .setContentText(text(copy, "notice_new_message", "New message"))
                .setCategory(Notification.CATEGORY_MESSAGE)
                .setVisibility(Notification.VISIBILITY_SECRET)
                .setContentIntent(open)
                .setAutoCancel(true)
                .setOnlyAlertOnce(true)
                .setTimeoutAfter(NoticeTickets.LIFE_MS);
    }

    private static String channel(boolean silent) { return silent ? QUIET_CHANNEL : REGULAR_CHANNEL; }
    private static PendingIntent actionIntent(Context context, String token, boolean reply) {
        if (token == null) return null;
        Uri capability = new Uri.Builder().scheme(SCHEME).authority(context.getPackageName())
                .appendPath(token).build();
        Intent intent = new Intent(ACTION).setClass(context, NoticeActionReceiver.class).setData(capability);
        // The signed broadcast is immutable except for the OS RemoteInput
        // fill-in. The explicit component, action and unique URI are already set.
        int flags = PendingIntent.FLAG_ONE_SHOT;
        if (reply) {
            if (Build.VERSION.SDK_INT >= 31) flags |= PendingIntent.FLAG_MUTABLE;
        } else {
            flags |= PendingIntent.FLAG_IMMUTABLE;
        }
        return PendingIntent.getBroadcast(context, 0, intent, flags);
    }

    private static Notification.Action actionButton(String caption, PendingIntent intent, boolean reply) {
        Notification.Action.Builder action = new Notification.Action.Builder((android.graphics.drawable.Icon)null, caption, intent)
                .setAllowGeneratedReplies(false);
        if (reply) {
            action.addRemoteInput(new RemoteInput.Builder(REPLY_KEY).setLabel(caption).build());
        }
        if (Build.VERSION.SDK_INT >= 28) {
            action.setSemanticAction(reply ? Notification.Action.SEMANTIC_ACTION_REPLY : Notification.Action.SEMANTIC_ACTION_MARK_AS_READ);
        }
        if (Build.VERSION.SDK_INT >= 31) action.setAuthenticationRequired(true);
        return action.build();
    }

    private static boolean postingAllowed(Context context, NotificationManager manager, String channelId) {
        if (manager == null || !permissionGranted(context) || !manager.areNotificationsEnabled()) return false;
        channels(context, manager);
        NotificationChannel selected = manager.getNotificationChannel(channelId);
        return selected != null && selected.getImportance() != NotificationManager.IMPORTANCE_NONE;
    }

    private static void publish(Context context, NotificationManager manager, int id, int cardId, long epoch,
                                boolean silent, boolean canReply, boolean canRead, boolean showPreview,
                                int attachment, String title, String author, String body) {
        if (id <= highestLeaf || cardId > id) return;
        // The worker allocates leaves monotonically. Duplicate or retired leaves never renew TTL.
        highestLeaf = id;
        Card card = cards.get(cardId);
        if (card != null && (card.epoch != epoch || !stillPosted(manager, card))) {
            discard(manager, card);
            card = null;
        }
        if (!postingAllowed(context, manager, channel(card == null ? silent : card.silent))) return;
        if (byLeaf.size() >= LIMIT) { discardAll(manager); return; }

        Context copy = noticeCopyContext(context);
        String[] lines = new String[0];
        if (showPreview) {
            String content = orEmpty(body);
            if (content.isEmpty()) content = attachment(copy, attachment);
            String[] split = content.split("\n", 4);
            lines = new String[Math.min(3, split.length)];
            System.arraycopy(split, 0, lines, 0, lines.length);
            if (lines.length > 0 && !orEmpty(author).isEmpty()) lines[0] = author + ": " + lines[0];
        }
        if (card == null) {
            // Keep the initial channel for this display lifetime; never promote a quiet card.
            card = new Card(cardId, epoch, silent);
            cards.put(cardId, card);
        }
        long until = SystemClock.elapsedRealtime() + NoticeTickets.LIFE_MS;
        Row row = new Row(id, until, canReply, canRead, showPreview, showPreview ? orEmpty(title) : "", lines);
        card.rows.put(id, row);
        byLeaf.put(id, card);
        card.anchor = row;
        queueRender(context, manager, card);
    }

    private static void queueRender(Context context, NotificationManager manager, Card card) {
        if (card.renderQueued) return;
        card.renderQueued = true;
        try {
            if (MAIN.post(() -> {
                card.renderQueued = false;
                renderSafely(context, manager, card);
            })) return;
        } catch (RuntimeException ignored) {
            // A dead MAIN cannot retain the previous projection.
        }
        card.renderQueued = false;
        discard(manager, card);
    }

    private static void cancelExpiry(Card card) {
        Runnable pending = card.expiry;
        card.expiry = null;
        card.expiryAt = 0;
        if (pending != null) {
            try { MAIN.removeCallbacks(pending); } catch (RuntimeException ignored) {}
        }
    }

    private static void scheduleExpiry(Context context, NotificationManager manager, Card card,
                                       long next, long now) {
        if (card.expiry != null && card.expiryAt == next) return;
        cancelExpiry(card);
        Runnable callback = new Runnable() {
            @Override public void run() {
                if (cards.get(card.id) != card || card.expiry != this) return;
                card.expiry = null;
                card.expiryAt = 0;
                renderSafely(context, manager, card);
            }
        };
        card.expiry = callback;
        card.expiryAt = next;
        if (!MAIN.postDelayed(callback, Math.max(1L, next - now))) {
            throw new IllegalStateException("Card projection cannot expire on MAIN");
        }
    }

    private static void renderSafely(Context context, NotificationManager manager, Card card) {
        try {
            render(context, manager, card);
        } catch (RuntimeException failure) {
            discard(manager, card);
        }
    }

    private static void render(Context context, NotificationManager manager, Card card) {
        reconcilePreviews(manager);
        if (cards.get(card.id) != card) return;
        if (manager == null || card.epoch != previewState || !stillPosted(manager, card)
                || !postingAllowed(context, manager, channel(card.silent))) {
            discard(manager, card);
            return;
        }
        long now = SystemClock.elapsedRealtime();
        if (card.status != null && now >= card.statusUntil) {
            int expiredStatus = card.statusLeaf;
            card.clearStatus();
            Row retired = card.rows.get(expiredStatus);
            if (retired != null && retired.retired) removeLeaf(card, expiredStatus);
        }
        for (Row row : new ArrayList<>(card.rows.values())) {
            if (now >= row.until) removeLeaf(card, row.id);
        }
        Row anchor = card.anchor;
        if (anchor == null && card.statusLeaf != 0 && !card.rows.containsKey(card.statusLeaf)) {
            card.clearStatus();
        }
        // Removing the current anchor never promotes old rich text or old buttons.
        if (anchor == null && card.status == null) {
            discard(manager, card);
            return;
        }
        Context copy = noticeCopyContext(context);
        String channelId = channel(card.silent);
        Notification.Builder builder = base(context, channelId, copy)
                .setPublicVersion(base(context, channelId, copy).build());
        long until = anchor != null ? anchor.until : card.statusUntil;
        boolean working = anchor != null && card.pending == anchor.id;
        boolean rich = anchor != null && anchor.rich && (card.epoch & 1) != 0 && !working;
        if (working) {
            builder.setContentText(text(copy, "notice_working", "Working…"));
        } else if (rich) {
            if (!anchor.title.isEmpty()) builder.setContentTitle(anchor.title);
            if (anchor.lines.length > 0 && !anchor.lines[0].isEmpty()) builder.setContentText(anchor.lines[0]);
        } else if (anchor == null && card.status != null) {
            builder.setContentText(card.status);
        }
        if (rich || (anchor != null && card.status != null)) {
            Notification.InboxStyle expanded = new Notification.InboxStyle();
            if (rich) {
                ArrayList<Row> rows = new ArrayList<>(card.rows.values());
                int live = 0;
                for (Row row : rows) if (!row.retired && now < row.until) live++;
                if (live == 1) {
                    for (String line : anchor.lines) expanded.addLine(line);
                } else {
                    ArrayList<Row> visible = new ArrayList<>(3);
                    for (int i = rows.size()-1; i >= 0 && visible.size() < 3; i--) {
                        Row row = rows.get(i);
                        if (row.rich && !row.retired && now < row.until && row.lines.length > 0) visible.add(0, row);
                    }
                    for (Row row : visible) expanded.addLine(row.lines[0]);
                }
            }
            if (card.status != null) expanded.setSummaryText(card.status);
            builder.setStyle(expanded);
        }
        if (anchor != null && card.status != null) builder.setSubText(card.status);
        if (anchor == null || card.pending != 0 || (!anchor.canReply && !anchor.canRead)) {
            card.revokeActions();
        } else if (card.ticketLeaf != anchor.id) {
            card.revokeActions();
            NoticeTickets.Entry ticket = tickets.issueUntil(anchor.id, anchor.canReply, anchor.canRead, now, anchor.until);
            if (ticket != null) {
                card.ticketLeaf = anchor.id;
                card.reply = actionIntent(context, ticket.reply, true);
                card.read = actionIntent(context, ticket.read, false);
            }
        }
        if (card.reply != null) builder.addAction(actionButton(text(copy, "notice_reply", "Reply"), card.reply, true));
        if (card.read != null) builder.addAction(actionButton(text(copy, "notice_read", "Mark as read"), card.read, false));
        // Keep the OS timeout at the current anchor's absolute deadline. An
        // earlier leaf is pruned separately on MAIN, not by dropping the card.
        long next = until;
        for (Row row : card.rows.values()) next = Math.min(next, row.until);
        if (card.status != null) next = Math.min(next, card.statusUntil);
        long preparedAt = SystemClock.elapsedRealtime();
        if (preparedAt >= next) {
            queueRender(context, manager, card);
            return;
        }
        builder.setTimeoutAfter(Math.max(1L, until - preparedAt));
        Notification ready = builder.build();
        scheduleExpiry(context, manager, card, next, SystemClock.elapsedRealtime());
        commit(context, manager, card, ready, next);
    }

    private static void commit(Context context, NotificationManager manager, Card card,
                               Notification ready, long expiresNext) {
        // MAIN serializes this commit with applied privacy. Neither builder nor
        // binder runs under a lock. Catch a request that crossed an in-flight
        // binder call before any subsequent MAIN mutation can reuse the card.
        reconcilePreviews(manager);
        if (cards.get(card.id) != card || card.epoch != previewState || requestedPreview != previewState) return;
        if (SystemClock.elapsedRealtime() >= expiresNext) {
            queueRender(context, manager, card);
            return;
        }
        card.posted = true; // Best-effort cancel if notify partially succeeds then throws.
        try {
            manager.notify(TAG, card.id, ready);
        } finally {
            reconcilePreviews(manager);
        }
    }

    static void action(Context context, Intent intent) {
        if (application == null || intent == null || !ACTION.equals(intent.getAction())) return;
        KeyguardManager keyguard = context.getSystemService(KeyguardManager.class);
        // Private even on API 26-30 and OEMs not honoring newer action flags.
        if (keyguard == null || keyguard.isDeviceLocked()) return;
        Uri data = intent.getData();
        if (data == null || !SCHEME.equals(data.getScheme()) || !context.getPackageName().equals(data.getAuthority())
                || data.getPathSegments().size() != 1) return;
        long now = SystemClock.elapsedRealtime();
        NoticeTickets.Ticket ticket = tickets.lookup(data.getLastPathSegment(), now);
        if (ticket == null) return;
        int id = ticket.entry.nativeId;
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        if (manager == null) return;
        reconcilePreviews(manager);
        Card card = byLeaf.get(id);
        if (card == null || card.epoch != previewState || requestedPreview != previewState) return;
        if (!stillPosted(manager, card)) { discard(manager, card); return; }
        Row row = card.rows.get(id);
        if (row == null || row.retired || now >= row.until || card.anchor != row
                || card.ticketLeaf != id || card.pending != 0
                || !postingAllowed(context, manager, channel(card.silent))) return;
        String answer = "";
        if (ticket.operation == NoticeTickets.REPLY) {
            try {
                Bundle results = RemoteInput.getResultsFromIntent(intent);
                CharSequence supplied = results == null ? null : results.getCharSequence(REPLY_KEY);
                if (supplied == null || supplied.length() > 4096) return;
                answer = supplied.toString();
                if (answer.trim().isEmpty()) return;
            } catch (RuntimeException invalid) {
                return;
            }
        }
        if (requestedPreview != previewState || !tickets.consume(ticket, now)) return;
        card.pending = id;
        card.clearStatus();
        card.revokeActions();
        if (!SkitActivity.dispatchNoticeAction(ticket.operation, id, answer)) {
            finishWithError(context, manager, id, false);
            return;
        }
        // Keep the attempted leaf while its network result is pending. A newer
        // incoming replaces only presentation, never this attempt's identity.
        renderSafely(context, manager, card);
    }

    private static void finishWithError(Context context, NotificationManager manager, int id, boolean uncertain) {
        Card card = byLeaf.get(id);
        if (card == null || card.pending != id || card.epoch != previewState) return;
        if (!stillPosted(manager, card)) { discard(manager, card); return; }
        Row row = card.rows.get(id);
        if (row == null) return;
        row.redact();
        if (card.anchor == row) card.anchor = null;
        card.pending = 0;
        card.revokeActions();
        Context copy = noticeCopyContext(context);
        card.status = uncertain ? text(copy, "notice_check_action", "Check the action in SkitGram")
                : text(copy, "notice_action_failed", "Could not complete the action. Open SkitGram.");
        card.statusLeaf = id;
        card.statusUntil = Math.min(row.until, SystemClock.elapsedRealtime() + ERROR_LIFE_MS);
        // Keep one inert leaf until the status expires or the worker retracts it.
        // Failure A accompanies, but never replaces, newer B or B's fresh actions.
        renderSafely(context, manager, card);
    }
}
