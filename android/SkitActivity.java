package app.skitgram.demo;

import android.app.NativeActivity;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.net.Uri;
import java.io.*;

public final class SkitActivity extends NativeActivity {
    @Override protected void onCreate(android.os.Bundle state) {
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

    @Override public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (!focused) return;
        android.view.Display display = getWindowManager().getDefaultDisplay();
        android.view.Display.Mode current = display.getMode();
        android.view.Display.Mode best = current;
        for (android.view.Display.Mode mode : display.getSupportedModes()) {
            if (mode.getPhysicalWidth() == current.getPhysicalWidth()
                    && mode.getPhysicalHeight() == current.getPhysicalHeight()
                    && mode.getRefreshRate() > best.getRefreshRate())
                best = mode;
        }
        // Ask for the fastest mode by id as well as by rate: many phones keep
        // apps at 60 Hz unless the window names the 120 Hz mode itself.
        android.view.WindowManager.LayoutParams params = getWindow().getAttributes();
        if (params.preferredRefreshRate != best.getRefreshRate()
                || params.preferredDisplayModeId != best.getModeId()) {
            params.preferredRefreshRate = best.getRefreshRate();
            params.preferredDisplayModeId = best.getModeId();
            getWindow().setAttributes(params);
        }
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
            startActivity(Intent.createChooser(send,"Поделиться"));
            new android.os.Handler(getMainLooper()).postDelayed(()->{
                SharedPhoto.Grant grant=SharedPhoto.current;
                if(grant!=null&&u.equals(grant.uri))SharedPhoto.current=null;
            },300000);
        });
    }
    private volatile MediaHub hub;
    public int noteStatus(){return hub==null?-1:hub.noteStatus();}
    public byte[] noteFrame(){return hub==null?null:hub.frame.getAndSet(null);}
    @Override public void onRequestPermissionsResult(int code,String[] permissions,int[] grants){
        super.onRequestPermissionsResult(code,permissions,grants);
        if(code!=613)return;
        boolean granted=grants.length>0;
        for(int result:grants)granted &= result==0;
        android.widget.Toast.makeText(this,granted?"Доступ разрешён. Удерживайте кнопку для записи":"Для записи нужен доступ к микрофону и, для видео, камере",android.widget.Toast.LENGTH_SHORT).show();
    }
    public synchronized int media(int code,String path) {
        if(hub==null)hub=new MediaHub(this);
        return hub.call(code,path);
    }
    @Override protected void onPause(){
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
