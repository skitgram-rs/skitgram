package app.skitgram.demo;

import android.app.NativeActivity;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.net.Uri;
import java.io.*;

public final class SkitActivity extends NativeActivity {
    // Only the Android main looper mutates this count; the JNI worker sees
    // the same foreground state through an atomic flag.
    private static int noticeResumedCount;
    // NativeActivity's loader need not register symbols for Java native calls.
    // Only the Rust bridge may opt us in after it registers the callbacks.
    private static boolean noticeCallbacksReady;
    private boolean noticeResumed;
    boolean noticePermissionPending;
    private static native void nativeNoticeForeground(boolean foreground);
    private static native void nativeNoticePermissionChanged(int status);
    private static native boolean nativeNoticeAction(int kind, int id, String answer);

    static boolean hasNoticeForeground(){return noticeResumedCount > 0;}
    boolean isNoticeResumed(){return noticeResumed;}
    private void setNoticeResumed(boolean resumed){
        if (noticeResumed == resumed) return;
        noticeResumed = resumed;
        noticeResumedCount += resumed ? 1 : -1;
        if (noticeCallbacksReady) nativeNoticeForeground(hasNoticeForeground());
    }
    private static void enableNoticeCallbacks(){
        new android.os.Handler(android.os.Looper.getMainLooper()).post(() -> {
            if (noticeCallbacksReady) return;
            noticeCallbacksReady = true;
            nativeNoticeForeground(hasNoticeForeground());
            nativeNoticePermissionChanged(NativeNotices.permissionStatus());
        });
    }
    public static void updateNotice(long owner, int operation, int id, int card, long previewState,
                                    boolean silent, boolean canReply, boolean canRead,
                                    boolean preview, int attachment, String title, String author, String body) {
        NativeNotices.enqueue(owner, operation, id, card, previewState, silent, canReply, canRead,
                preview, attachment, title, author, body);
    }
    public static void removeNotices(long owner, boolean privacy, int[] ids) {
        NativeNotices.removeBatch(owner, privacy, ids);
    }
    public static void setNoticePreviews(long state) { NativeNotices.setPreviews(state); }
    public static void setAppLocale(String tag) { NativeNotices.setAppLocale(tag); }
    public static String systemLocaleTags() {
        return android.content.res.Resources.getSystem().getConfiguration().getLocales().toLanguageTags();
    }
    static boolean dispatchNoticeAction(int kind, int id, String answer) {
        return noticeCallbacksReady && nativeNoticeAction(kind, id, answer);
    }
    public static int noticePermissionStatus(){return NativeNotices.permissionStatus();}
    void reportNoticePermission(){
        if (noticeCallbacksReady) nativeNoticePermissionChanged(NativeNotices.permissionStatus());
    }
    public void requestNoticePermission(){runOnUiThread(() -> NativeNotices.requestPermission(this));}
    public void openNoticeSettings(){runOnUiThread(() -> NativeNotices.openSettings(this));}

    @Override protected void onCreate(android.os.Bundle state) {
        NativeNotices.init(this);
        super.onCreate(state);
        // Keep the system icons. Slint reserves the reported insets for
        // controls while the list paints all the way to the screen edges.
        android.view.Window window = getWindow();
        if (android.os.Build.VERSION.SDK_INT >= 30) {
            window.setDecorFitsSystemWindows(false);
        } else {
            android.view.View decor = window.getDecorView();
            decor.setSystemUiVisibility(decor.getSystemUiVisibility()
                    | android.view.View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                    | android.view.View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN);
        }
    }

    @Override public boolean dispatchKeyEvent(android.view.KeyEvent event) {
        // Old key-based Back paths can deliver a cancelled final event.
        // Leave navigation to the platform or the paired app handler.
        if (event.getKeyCode() == android.view.KeyEvent.KEYCODE_BACK && event.isCanceled()) {
            return true;
        }
        return super.dispatchKeyEvent(event);
    }

    // A one-photo, read-only URI grant. No storage permission or persistent copy.
    public static final class SharedPhoto extends android.content.ContentProvider {
        static final class Grant {
            final Uri uri;
            final byte[] bytes;
            final java.io.File file;
            final String mime;
            Grant(Uri uri,byte[] bytes){this.uri=uri;this.bytes=bytes;file=null;mime="image/png";}
            Grant(Uri uri,java.io.File file,String mime){this.uri=uri;this.file=file;this.mime=mime;bytes=null;}
        }
        static volatile Grant current;
        public boolean onCreate(){return true;}
        public String getType(Uri uri){Grant g=current;return g!=null&&uri.equals(g.uri)?g.mime:null;}
        public Uri insert(Uri u,android.content.ContentValues v){throw new UnsupportedOperationException();}
        public int delete(Uri u,String s,String[] a){throw new UnsupportedOperationException();}
        public int update(Uri u,android.content.ContentValues v,String s,String[] a){throw new UnsupportedOperationException();}
        public android.database.Cursor query(Uri u,String[] p,String s,String[] a,String order){
            Grant grant=current;
            if(grant==null||!u.equals(grant.uri))return null;
            String[] keys=p==null?new String[]{"_display_name","_size"}:p;
            android.database.MatrixCursor c=new android.database.MatrixCursor(keys);
            android.database.MatrixCursor.RowBuilder row=c.newRow();
            for(String key:keys)row.add("_display_name".equals(key)?u.getLastPathSegment():"_size".equals(key)?(Object)(grant.file==null?grant.bytes.length:grant.file.length()):null);
            return c;
        }
        public android.os.ParcelFileDescriptor openFile(Uri uri,String mode)throws FileNotFoundException{
            Grant grant=current;
            if(!"r".equals(mode)||grant==null||!uri.equals(grant.uri))throw new FileNotFoundException();
            if(grant.file!=null)return android.os.ParcelFileDescriptor.open(grant.file,android.os.ParcelFileDescriptor.MODE_READ_ONLY);
            byte[] bytes=grant.bytes;
            return openPipeHelper(uri,"image/png",null,bytes,(out,u,m,opts,value)->{
                try(OutputStream stream=new android.os.ParcelFileDescriptor.AutoCloseOutputStream(out)){stream.write(value);}
                catch(IOException ignored){}
            });
        }
    }
    public void sharePhoto(byte[] png){
        runOnUiThread(()->{
            Uri u=Uri.parse("content://"+getPackageName()+".photo/"+java.util.UUID.randomUUID()+"/avatar.png");
            SharedPhoto.current=new SharedPhoto.Grant(u,png);
            Intent send=new Intent(Intent.ACTION_SEND).setType("image/png").putExtra(Intent.EXTRA_STREAM,u)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            startActivity(Intent.createChooser(send, NativeNotices.appText(this, "app_share_chooser_title")));
            new android.os.Handler(getMainLooper()).postDelayed(()->{
                SharedPhoto.Grant grant=SharedPhoto.current;
                if(grant!=null&&u.equals(grant.uri))SharedPhoto.current=null;
            },300000);
        });
    }
    private volatile MediaHub hub;
    public int noteStatus(){return hub==null?-1:hub.noteStatus();}
    public byte[] noteFrame(){return hub==null?null:hub.frame.getAndSet(null);}

    // Each muted preview has its own decoder and frame buffers. The tapped
    // message always starts on the main player, independently of these slots.
    private final MediaHub[] previews=new MediaHub[3];
    private final String[] previewPaths=new String[previews.length];
    private boolean resumed;
    public synchronized int previewMedia(int slot,String path){
        if(slot<0 || slot>=previews.length || path==null)return -1;
        previewPaths[slot]=path.isEmpty()?null:path;
        if(!resumed)return 0;
        if(path.isEmpty())return previews[slot]==null?0:previews[slot].call(31,"");
        if(previews[slot]==null)previews[slot]=new MediaHub(this);
        return previews[slot].call(39,path);
    }
    public synchronized byte[] previewFrame(int slot){
        if(!resumed || slot<0 || slot>=previews.length || previewPaths[slot]==null)return null;
        MediaHub player=previews[slot];
        // noteStatus rejects the old serial while a replacement is queued.
        return player==null || player.noteStatus()<0?null:player.frame.getAndSet(null);
    }
    @Override protected void onResume(){
        super.onResume();
        setNoticeResumed(true);
        reportNoticePermission();
        synchronized(this){
            resumed=true;
            for(int i=0;i<previews.length;i++){
                if(previewPaths[i]!=null)previewMedia(i,previewPaths[i]);
            }
        }
    }
    @Override public void onRequestPermissionsResult(int code,String[] permissions,int[] grants){
        super.onRequestPermissionsResult(code,permissions,grants);
        if(code==NativeNotices.PERMISSION_REQUEST){
            noticePermissionPending=false;
            NativeNotices.rememberPermissionResult(this,grants);
            reportNoticePermission();
            return;
        }
        if(code!=613)return;
        boolean granted=grants.length>0;
        for(int result:grants)granted &= result==0;
        String key = granted ? "app_record_permission_granted" : "app_record_permission_required";
        android.widget.Toast.makeText(this, NativeNotices.appText(this, key), android.widget.Toast.LENGTH_SHORT).show();
    }
    public synchronized int media(int code,String path) {
        if(hub==null)hub=new MediaHub(this);
        return hub.call(code,path);
    }
    @Override protected void onPause(){
        setNoticeResumed(false);
        synchronized(this){
            resumed=false;
            for(MediaHub player:previews)if(player!=null)player.background();
        }
        if(hub!=null)hub.background();
        super.onPause();
    }
    private static final int PHOTO = 145;
    private volatile int state;
    public int photoState() { return state; }
    public int pickPhoto() {
        state = 0;
        runOnUiThread(() -> {
            try {
                startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT)
                    .addCategory(Intent.CATEGORY_OPENABLE).setType("image/*"), PHOTO);
            } catch (RuntimeException e) { state = -1; }
        });
        return 0;
    }
    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request,result,data);
        if(request==MediaHub.SAVE && hub!=null){hub.save(result==RESULT_OK?data:null);return;}
        if (request != PHOTO) return;
        if (result != RESULT_OK || data == null || data.getData() == null) { state = 2; return; }
        Uri uri = data.getData();
        new Thread(() -> {
            try {
                BitmapFactory.Options opts = new BitmapFactory.Options();
                opts.inJustDecodeBounds = true;
                try (InputStream input = getContentResolver().openInputStream(uri)) {
                    BitmapFactory.decodeStream(input,null,opts);
                }
                opts.inJustDecodeBounds = false;
                opts.inSampleSize = 1;
                while (Math.max(opts.outWidth,opts.outHeight)/opts.inSampleSize > 2048) opts.inSampleSize *= 2;
                Bitmap src;
                try (InputStream input = getContentResolver().openInputStream(uri)) {
                    src = BitmapFactory.decodeStream(input,null,opts);
                }
                if (src == null) throw new IOException();
                int w = src.getWidth(), h = src.getHeight(), size = Math.min(w,h);
                Bitmap square = Bitmap.createBitmap(src,(w-size)/2,(h-size)/2,size,size);
                try (FileOutputStream stream = openFileOutput("profile-upload.jpg",MODE_PRIVATE)) {
                    if (!square.compress(Bitmap.CompressFormat.JPEG,92,stream)) throw new IOException();
                }
                state = 1;
            } catch (Exception e) { state = -1; }
        }).start();
    }
}
