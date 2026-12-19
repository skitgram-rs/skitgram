package app.skitgram.demo;

import java.util.LinkedHashMap;
import java.util.UUID;

/** Process-local, single-use capabilities; contains no Telegram identifiers. Main looper only. */
final class NoticeTickets {
    static final int REPLY = 1;
    static final int READ = 2;
    private static final int MAX = 32;
    static final long LIFE_MS = 24 * 60 * 60 * 1000L;
    static final class Entry {
        final int nativeId;
        final String reply;
        final String read;
        final long until;
        Entry(int nativeId, boolean canReply, boolean canRead, long until) {
            this.nativeId = nativeId;
            this.reply = canReply ? UUID.randomUUID().toString() : null;
            this.read = canRead ? UUID.randomUUID().toString() : null;
            this.until = until;
        }
    }
    static final class Ticket {
        final Entry entry;
        final int operation;
        Ticket(Entry entry, int operation) { this.entry = entry; this.operation = operation; }
    }

    private final LinkedHashMap<Integer, Entry> entries = new LinkedHashMap<>();

    Entry issue(int nativeId, boolean canReply, boolean canRead, long now) {
        return issueUntil(nativeId, canReply, canRead, now, now + LIFE_MS);
    }
    Entry issueUntil(int nativeId, boolean canReply, boolean canRead, long now, long until) {
        revoke(nativeId);
        if (now >= until) return null;
        if (entries.size() == MAX) {
            entries.remove(entries.keySet().iterator().next());
        }
        Entry row = new Entry(nativeId, canReply, canRead, until);
        entries.put(nativeId, row);
        return row;
    }
    Ticket lookup(String value, long now) {
        if (value == null || value.length() != 36) return null;
        for (Entry entry : entries.values()) {
            if (now >= entry.until) continue;
            if (value.equals(entry.reply)) return new Ticket(entry, REPLY);
            if (value.equals(entry.read)) return new Ticket(entry, READ);
        }
        return null;
    }
    boolean consume(Ticket ticket, long now) {
        Entry current = entries.get(ticket.entry.nativeId);
        if (current != ticket.entry || now >= current.until) return false;
        // Choosing either action invalidates both capabilities on this notice.
        entries.remove(current.nativeId);
        return true;
    }
    void revoke(int nativeId) { entries.remove(nativeId); }
    void clear() { entries.clear(); }
}

